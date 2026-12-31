//! Tests for pop behavior.
//!
//! Split from pop.rs so the test bulk stays out of the main module.

use super::*;
use super::shop::{
    buffer_target, buy_from_offers, desire_ranked, durable_runs, luxury_save_days, pick_seller, sort_durable_first,
    take_for_firm, ShopCtx,
};

#[cfg(test)]
mod pay_out_should {
    use super::Pop;
    use crate::game::pop_property::PopPRow;

    #[test]
    fn pay_aged_units_before_fresh_ones() {
        // Two of five coins are fresh. Paying four leaves one, and it is fresh.
        let mut pop = Pop::new(1);
        let mut row = PopPRow::new(5.0);
        row.fresh = 2.0;
        pop.property.insert(7, row);
        pop.pay_out(7, 4.0);
        assert_eq!(pop.property[&7].quantity, 1.0);
        assert_eq!(pop.property[&7].fresh, 1.0);
    }
}

#[cfg(test)]
mod start_day_should {
    use super::Pop;
    use crate::game::scalingfactor::ScalingFactor;

    #[test]
    fn each_morning_adds_to_quantity_and_produced() {
        let mut pop = Pop::new(1);
        let added = pop.start_day(&[(0, ScalingFactor::Fixed(4.0))]);
        assert_eq!(added, vec![(0, 4.0)]);
        let row = pop.property[&0];
        assert_eq!(row.quantity, 4.0);
        assert_eq!(row.produced, 4.0);
        assert_eq!(row.fresh, 0.0);
        pop.start_day(&[(0, ScalingFactor::Fixed(4.0))]);
        let row = pop.property[&0];
        assert_eq!(row.quantity, 8.0);
        assert_eq!(row.produced, 8.0);
        assert_eq!(row.fresh, 0.0);
    }
}

#[cfg(test)]
mod run_subsistence_should {
    use crate::game::util::{HashMap, HashSet};

    use super::*;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::scalingfactor::ScalingFactor;

    /// Land use good.
    const LAND: usize = 5;
    /// A tool, used as optional capital.
    const TOOL: usize = 9;
    /// A skill.
    const SKILL: usize = 8;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn plain_good(id: usize, industrial: bool) -> Good {
        let mut tags = HashSet::default();
        if industrial {
            tags.insert(GoodTag::Industrial);
        }
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 1.0,
            volume: 1.0,
            tags,
            categories: vec![],
            storage: Default::default(),
        }
    }

    fn desire(amount: f64, targets: Vec<DesireTarget>) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: targets,
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn target(good: usize, efficiency: f64) -> DesireTarget {
        DesireTarget::new(good, DesireTargetType::Consume, efficiency)
    }

    /// A subsistence option: `days` household-days, `extra` other inputs,
    /// `amount` of `good` a run.
    fn option(id: usize, days: f64, extra: Vec<ProcessInput>, good: usize, amount: f64) -> Process {
        let mut process = Process::new(id, format!("option {id}"), 0)
            .with_input(ProcessInput::new(TIME, days, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(good, amount, false));
        for input in extra {
            process = process.with_input(input);
        }
        process.process_tags.push(ProcessTag::Subsistence);
        process
    }

    fn tool_optional() -> ProcessInput {
        ProcessInput::new(TOOL, 1.0, false, InputType::Capital, true).with_optional(InputEffect::Output(0.5))
    }

    fn land_input() -> ProcessInput {
        ProcessInput::new(LAND, 0.2, false, InputType::Destroyed, false)
    }

    /// One household-day is 10 time. Goods 1 and 2 are eaten, 3 is
    /// industrial, 4 is used, 5 is land use, 8 a skill and 9 a tool that
    /// wears 0.03 a run. Option 101 makes 5 of good 1 in a quarter day and
    /// takes a tool for half again. Option 102 makes 5 of good 1 in 0.15 of
    /// a day on 0.2 land use. Option 103 makes 5 of good 2 in a quarter day.
    fn world() -> Factuals {
        let mut factuals = Factuals::new();
        for id in [TIME, 1, 2, 4] {
            factuals.goods.insert(id, plain_good(id, false));
        }
        factuals.goods.insert(3, plain_good(3, true));
        let mut land = plain_good(LAND, false);
        land.tags.insert(GoodTag::LandUse);
        factuals.goods.insert(LAND, land);
        let mut skill = plain_good(SKILL, false);
        skill.tags.insert(GoodTag::Skill);
        factuals.goods.insert(SKILL, skill);
        let mut tool = plain_good(TOOL, false);
        tool.wear_rate = 0.03;
        factuals.goods.insert(TOOL, tool);
        factuals.config.labor.time_per_labor = 10.0 / Household::new().total_labor();
        factuals.processes.insert(101, option(101, 0.25, vec![tool_optional()], 1, 5.0));
        factuals.processes.insert(102, option(102, 0.15, vec![land_input()], 1, 5.0));
        factuals.processes.insert(103, option(103, 0.25, vec![], 2, 5.0));
        factuals
    }

    /// One household, a whole day of time and a rate of 1. It eats 100 of
    /// good 1 and 100 of good 2 a day, so a day's runs never fill a need.
    fn hungry() -> Pop {
        let mut pop = Pop::new(7);
        pop.subsistence_rate = 1.0;
        pop.property.insert(TIME, PopPRow::new(10.0));
        pop.desires[0].push(desire(100.0, vec![target(1, 1.0)]));
        pop.desires[0].push(desire(100.0, vec![target(2, 1.0)]));
        pop
    }

    fn quantity(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    #[test]
    fn count_option_time_in_household_days() {
        let factuals = world();
        let pop = hungry();
        near(pop.household_day(&factuals), 10.0);
        near(factuals.household_day(), 10.0);
        near(factuals.processes[&101].time_scale(&factuals), 10.0);
        near(pop.subsistence_days(), 1.0);
    }

    #[test]
    fn run_each_option_once_per_household_with_no_optional() {
        // No tool and no land: options 101 and 103 run once each, a quarter
        // day apiece. Half the day is left idle.
        let mut pop = hungry();
        pop.run_subsistence(&world(), None);
        near(quantity(&pop, 1), 5.0);
        near(quantity(&pop, 2), 5.0);
        near(pop.property[&1].subsisted, 5.0);
        near(pop.property[&1].fresh, 5.0);
        near(pop.property[&TIME].spent, 5.0);
        near(quantity(&pop, TIME), 5.0);
    }

    #[test]
    fn start_the_land_option_only_when_land_use_is_held() {
        let factuals = world();
        let pop = hungry();
        let plan = pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held);
        assert!(plan.iter().all(|run| run.process != 102), "{plan:?}");
        // Held land use opens option 102. It pays 4.8 over 1.5 time against
        // 5 over 2.5, so it goes first, and the land is spent.
        let mut landed = hungry();
        landed.property.insert(LAND, PopPRow::new(0.2));
        let plan = landed.plan_subsistence(&factuals, None, 1.0, InputSource::Held);
        assert_eq!(plan[0].process, 102, "{plan:?}");
        landed.run_subsistence(&factuals, None);
        near(quantity(&landed, LAND), 0.0);
        near(quantity(&landed, 1), 10.0);
        near(landed.property[&TIME].spent, 1.5 + 2.5 + 2.5);
        // A plan from the market may count land it can still buy.
        let mut market = Market::new(1);
        market.goods.insert(LAND, crate::game::market::MarketGood::new());
        let plan = pop.plan_subsistence(&factuals, Some(&market), 1.0, InputSource::Market);
        assert!(plan.iter().any(|run| run.process == 102), "{plan:?}");
    }

    #[test]
    fn need_a_second_unit_of_the_optional_for_a_second_run() {
        let factuals = world();
        // One tool: the first run takes it for half again, and there is no
        // second unit for a second run.
        let mut one = hungry();
        one.property.insert(TOOL, PopPRow::new(1.0));
        one.run_subsistence(&factuals, None);
        near(quantity(&one, 1), 7.5);
        // Three tools: the first run takes one, and the two left allow two
        // more runs, each with its own tool.
        let mut three = hungry();
        three.property.insert(TOOL, PopPRow::new(3.0));
        three.run_subsistence(&factuals, None);
        near(quantity(&three, 1), 22.5);
        // Option 103 draws no optional, so it stays at one run.
        near(quantity(&three, 2), 5.0);
    }

    #[test]
    fn spend_a_destroyed_optional_on_each_run_it_covers() {
        // Option 103 bakes a held unit of good 1 into 2.5 more of good 2.
        // Two units allow a second run, and both are spent.
        let mut factuals = world();
        let unlock = ProcessInput::new(1, 1.0, false, InputType::Destroyed, true)
            .with_optional(InputEffect::ExtraOutput(2, 2.5));
        factuals.processes.insert(103, option(103, 0.25, vec![unlock], 2, 5.0));
        factuals.processes.remove(&101);
        factuals.processes.remove(&102);
        let mut pop = hungry();
        pop.desires[0].remove(0);
        pop.property.insert(1, PopPRow::new(2.0));
        pop.run_subsistence(&factuals, None);
        near(quantity(&pop, 1), 0.0);
        near(quantity(&pop, 2), 15.0);
        near(pop.property[&1].spent, 2.0);
    }

    #[test]
    fn leave_skills_out_of_the_repeat_rule() {
        let mut factuals = world();
        let skill = ProcessInput::new(SKILL, 1.0, false, InputType::Destroyed, true)
            .with_optional(InputEffect::Output(0.5));
        factuals.processes.insert(103, option(103, 0.25, vec![skill], 2, 5.0));
        let mut pop = hungry();
        pop.property.insert(SKILL, PopPRow::new(5.0));
        let plan = pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held);
        let runs = plan.iter().find(|run| run.process == 103).expect("option 103");
        near(runs.iterations, 1.0);
    }

    #[test]
    fn wear_the_tools_a_run_used_at_night() {
        let factuals = world();
        let mut pop = hungry();
        pop.property.insert(TOOL, PopPRow::new(3.0));
        pop.run_subsistence(&factuals, None);
        near(quantity(&pop, TOOL), 0.0);
        near(pop.property[&TOOL].used, 3.0);
        pop.decay_goods(&factuals);
        near(quantity(&pop, TOOL), 3.0 - 3.0 * 0.03);
    }

    #[test]
    fn plan_only_on_the_tools_on_hand() {
        // Three tools, two of them in use from the day's job and one saved
        // aside: only the one on hand serves a run, so the plan and the run
        // both take option 101 once, with that tool.
        let factuals = world();
        let mut pop = hungry();
        let mut row = PopPRow::new(1.0);
        row.used = 2.0;
        pop.property.insert(TOOL, row);
        pop.savings.insert(TOOL, 1.0);
        let plan = pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held);
        let runs = plan.iter().find(|run| run.process == 101).expect("option 101");
        near(runs.iterations, 1.0);
        pop.run_subsistence(&factuals, None);
        near(quantity(&pop, 1), 7.5);
        near(pop.property[&TOOL].used, 3.0);
    }

    #[test]
    fn hold_off_when_every_need_is_stocked() {
        // Five days of each need is the stock rule's full mark.
        let mut pop = hungry();
        pop.property.insert(1, PopPRow::new(500.0));
        pop.property.insert(2, PopPRow::new(500.0));
        pop.run_subsistence(&world(), None);
        near(quantity(&pop, TIME), 10.0);
        near(pop.property[&TIME].spent, 0.0);
        near(pop.best_option_next_hour(&world(), None), 0.0);
    }

    #[test]
    fn stop_making_a_used_good_once_the_desire_is_covered() {
        let mut factuals = world();
        factuals.processes.insert(104, option(104, 0.25, vec![], 4, 0.15));
        let mut pop = Pop::new(1);
        pop.subsistence_rate = 1.0;
        pop.property.insert(TIME, PopPRow::new(10.0));
        pop.desires[1].push(desire(2.0, vec![DesireTarget::new(4, DesireTargetType::Use, 1.0)]));
        let mut covered = pop.clone();
        pop.run_subsistence(&factuals, None);
        near(quantity(&pop, 4), 0.15);
        covered.property.insert(4, PopPRow::new(2.0));
        covered.run_subsistence(&factuals, None);
        near(quantity(&covered, 4), 2.0);
    }

    #[test]
    fn a_non_positive_rate_changes_nothing() {
        let mut pop = hungry();
        pop.subsistence_rate = 0.0;
        pop.run_subsistence(&world(), None);
        near(quantity(&pop, TIME), 10.0);
        assert!(pop.property.get(&1).is_none());
    }

    #[test]
    fn value_an_untraded_good_at_the_lower_of_its_price_and_its_cost() {
        // Option 101 makes 5 of good 1 from a quarter day, 2.5 time at a
        // time price of 1, so 0.5 a unit. Option 102 pays 0.2 land use at
        // its price of 1 beside 1.5 time, 0.34 a unit, the cheaper.
        let factuals = world();
        let mut market = Market::new(1);
        market.time_price = 1.0;
        market.set_amv(1, 10.0);
        market.set_amv(LAND, 1.0);
        market.goods.insert(1, crate::game::market::MarketGood::new());
        near(subsistence_cost_price(&factuals, &market, 1).unwrap(), 1.7 / 5.0);
        near(good_value(&factuals, Some(&market), 1), 1.7 / 5.0);
        // A price under the cost is the value.
        market.set_amv(1, 0.1);
        near(good_value(&factuals, Some(&market), 1), 0.1);
        // Five days of trade make the market price the value.
        market.set_amv(1, 10.0);
        market.goods.get_mut(&1).unwrap().trade_days = 5;
        near(good_value(&factuals, Some(&market), 1), 10.0);
        // A good no option makes is worth its price.
        market.set_amv(4, 3.0);
        assert!(subsistence_cost_price(&factuals, &market, 4).is_none());
        near(good_value(&factuals, Some(&market), 4), 3.0);
    }

    #[test]
    fn value_every_good_the_same_through_the_subsistence_cache() {
        // The cache gives the value and the plan the uncached calls give, at
        // each price and with no market.
        let factuals = world();
        let pop = hungry();
        let mut market = Market::new(1);
        market.time_price = 1.0;
        market.set_amv(LAND, 1.0);
        market.set_amv(TOOL, 0.5);
        market.goods.insert(1, crate::game::market::MarketGood::new());
        for price in [0.05, 0.34, 1.0, 10.0] {
            market.set_amv(1, price);
            let cache = SubsistenceCache::new(&factuals, Some(&market));
            for good in 0..12 {
                assert_eq!(
                    super::subsistence::good_value_in(&cache, &factuals, Some(&market), good),
                    good_value(&factuals, Some(&market), good)
                );
            }
            let cached = pop.plan_subsistence_in(&cache, &factuals, Some(&market), 1.0, InputSource::Held);
            let plain = pop.plan_subsistence(&factuals, Some(&market), 1.0, InputSource::Held);
            assert_eq!(format!("{cached:?}"), format!("{plain:?}"));
        }
        let cache = SubsistenceCache::new(&factuals, None);
        for good in 0..12 {
            assert_eq!(super::subsistence::good_value_in(&cache, &factuals, None, good), good_value(&factuals, None, good));
        }
    }

    #[test]
    fn price_time_at_the_next_hour_of_the_best_option_the_same_day() {
        let factuals = world();
        let pop = hungry();
        // No market prices every good at 1: 5 over 2.5 time.
        near(pop.best_option_next_hour(&factuals, None), 2.0);
        let mut market = Market::new(1);
        for good in [1, 2] {
            market.set_amv(good, 1.0);
            let mut row = crate::game::market::MarketGood::new();
            row.trade_days = 5;
            market.goods.insert(good, row);
        }
        let before = pop.best_option_next_hour(&factuals, Some(&market));
        near(before, 2.0);
        near(pop.time_price(None, &factuals, Some(&market)), before);
        // A price that doubles today doubles the next hour today.
        market.set_amv(2, 2.0);
        near(pop.best_option_next_hour(&factuals, Some(&market)), 4.0);
        near(pop.time_price(None, &factuals, Some(&market)), 4.0);
    }

    #[test]
    fn sell_the_surplus_only_of_a_good_that_trades() {
        // Stocked to the full mark, the pop's own need is met. Good 2 has
        // traded five days, so its runs still pay at the market price.
        let factuals = world();
        let mut pop = hungry();
        pop.property.insert(1, PopPRow::new(500.0));
        pop.property.insert(2, PopPRow::new(500.0));
        let mut market = Market::new(1);
        market.set_amv(1, 1.0);
        market.set_amv(2, 1.0);
        market.goods.insert(1, crate::game::market::MarketGood::new());
        let mut row = crate::game::market::MarketGood::new();
        row.trade_days = 5;
        market.goods.insert(2, row);
        let plan = pop.plan_subsistence(&factuals, Some(&market), 1.0, InputSource::Held);
        assert_eq!(plan.len(), 1, "{plan:?}");
        assert_eq!(plan[0].process, 103);
        near(plan[0].iterations, 1.0);
    }

    #[test]
    fn buy_land_use_and_tools_the_plan_wants() {
        let factuals = world();
        let pop = hungry();
        let mut market = Market::new(1);
        for good in [1, 2] {
            market.set_amv(good, 1.0);
        }
        market.set_amv(LAND, 1.0);
        market.set_amv(TOOL, 1.0);
        for good in [LAND, TOOL] {
            market.goods.insert(good, crate::game::market::MarketGood::new());
        }
        let (required, optional) = pop.subsistence_buys(&factuals, &market);
        assert_eq!(required.len(), 1, "{required:?}");
        assert_eq!(required[0].0, LAND);
        near(required[0].1, 0.2);
        assert_eq!(optional.len(), 1, "{optional:?}");
        assert_eq!(optional[0].0, TOOL);
        near(optional[0].1, 1.0);
        // Held units are not bought again.
        let mut stocked = pop.clone();
        stocked.property.insert(TOOL, PopPRow::new(1.0));
        let (_, optional) = stocked.subsistence_buys(&factuals, &market);
        assert!(optional.is_empty(), "{optional:?}");
    }

    #[test]
    fn consume_leaves_land_use_for_subsistence_to_spend() {
        let factuals = world();
        let mut pop = hungry();
        pop.property.insert(LAND, PopPRow::new(3.0));
        pop.consume(&factuals);
        near(quantity(&pop, LAND), 3.0);
        near(pop.property[&LAND].consumed, 0.0);
    }

    #[test]
    fn plan_nothing_without_households_or_options() {
        let mut factuals = world();
        let mut pop = hungry();
        pop.demographics.household.count = 0.0;
        assert!(pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held).is_empty());
        let pop = hungry();
        factuals.processes.clear();
        assert!(pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held).is_empty());
        near(pop.best_option_next_hour(&factuals, None), 0.0);
        let _ = HashMap::<usize, f64>::default();
    }

    #[test]
    fn count_any_held_tool_of_a_bucket_and_ask_only_for_the_current_one() {
        // Option 101 takes a tool slot of the tool or an alternate. With
        // neither held, the pop asks for one of the current good only.
        // One alternate held covers the slot, and the plan draws it.
        const ALT: usize = 11;
        let mut factuals = world();
        let mut alt = plain_good(ALT, false);
        alt.wear_rate = 0.03;
        factuals.goods.insert(ALT, alt);
        let bucket = ProcessInput::new(TOOL, 1.0, false, InputType::Capital, true)
            .with_bucket(vec![TOOL, ALT])
            .with_optional(InputEffect::Output(0.5));
        factuals.processes.insert(101, option(101, 0.25, vec![bucket], 1, 5.0));
        let pop = hungry();
        let mut market = Market::new(1);
        for good in [1, 2, LAND, TOOL, ALT] {
            market.set_amv(good, 1.0);
        }
        for good in [LAND, TOOL, ALT] {
            market.goods.insert(good, crate::game::market::MarketGood::new());
        }
        let (_, optional) = pop.subsistence_buys(&factuals, &market);
        assert_eq!(optional.len(), 1, "{optional:?}");
        assert_eq!(optional[0].0, TOOL);
        near(optional[0].1, 1.0);
        let mut stocked = pop.clone();
        stocked.property.insert(ALT, PopPRow::new(1.0));
        let (_, optional) = stocked.subsistence_buys(&factuals, &market);
        assert!(optional.is_empty(), "{optional:?}");
        let plan = stocked.plan_subsistence(&factuals, Some(&market), 1.0, InputSource::Held);
        let run = plan.iter().find(|run| run.process == 101).expect("tool option runs");
        assert!(run.optionals.contains(&ALT), "{run:?}");
    }

    #[test]
    fn rank_a_used_good_by_its_wear_when_set() {
        // Hut 4 costs 1 and wears half a day; hut 3 costs 2 and wears 0.01.
        // Neither has a wear rate, so each wears at its decay rate. By
        // price hut 4 is cheaper; by wear a day hut 3 is.
        let mut factuals = world();
        factuals.goods.get_mut(&4).unwrap().decay_rate = 0.5;
        factuals.goods.get_mut(&3).unwrap().decay_rate = 0.01;
        let mut market = Market::new(1);
        market.set_amv(4, 1.0);
        market.set_amv(3, 2.0);
        let huts = desire(
            1.0,
            vec![DesireTarget::new(4, DesireTargetType::Use, 1.0), DesireTarget::new(3, DesireTargetType::Use, 1.0)],
        );
        // Ranking by wear is on by default.
        assert!(factuals.config.pop.desire_use_wear);
        factuals.config.pop.desire_use_wear = false;
        let ranked = super::desire_ranked(&huts, &factuals, Some(&market), &[]);
        assert_eq!(ranked[0].1, 4);
        factuals.config.pop.desire_use_wear = true;
        let ranked = super::desire_ranked(&huts, &factuals, Some(&market), &[]);
        assert_eq!(ranked[0].1, 3);
        near(ranked[0].3, 2.0 * 0.01_f64.max(factuals.config.deal.min_wear));
    }

    #[test]
    fn ask_one_tool_per_household_for_options_that_share_it() {
        // Options 101 and 104 both take the tool, one run each for the one
        // household. A tool serves one run at a time, so the ask is one
        // tool, not two. Above the price where its gain no longer covers
        // its wear, the pop asks for none.
        let mut factuals = world();
        factuals.processes.insert(104, option(104, 0.25, vec![tool_optional()], 2, 5.0));
        factuals.processes.remove(&103);
        let pop = hungry();
        let mut market = Market::new(1);
        for good in [1, 2, LAND, TOOL] {
            market.set_amv(good, 1.0);
        }
        for good in [LAND, TOOL] {
            market.goods.insert(good, crate::game::market::MarketGood::new());
        }
        let plan = pop.plan_subsistence(&factuals, Some(&market), pop.subsistence_days(), InputSource::Market);
        for id in [101, 104] {
            assert!(plan.iter().any(|run| run.process == id && run.iterations > 0.0), "{plan:?}");
        }
        let (_, optional) = pop.subsistence_buys(&factuals, &market);
        assert_eq!(optional.len(), 1, "{optional:?}");
        assert_eq!(optional[0].0, TOOL);
        near(optional[0].1, 1.0);
        market.set_amv(TOOL, 1.0e6);
        let (_, optional) = pop.subsistence_buys(&factuals, &market);
        assert!(optional.is_empty(), "{optional:?}");
    }

    #[test]
    fn value_goods_above_basic_less_when_short_of_coin() {
        // Good 1 is basic and good 2 is common. With no coin toward its
        // savings, the pop keeps half the own-use value of good 2, so
        // option 103 is worth half as much. Option 101 makes a basic good
        // and is never scaled. A pop at its savings, or a hunger weight of
        // 0, keeps it all.
        const COIN: usize = 10;
        let mut factuals = world();
        factuals.goods.insert(COIN, plain_good(COIN, false));
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        for good in [1, 2, COIN] {
            market.set_amv(good, 1.0);
        }
        let mut poor = Pop::new(7);
        poor.subsistence_rate = 1.0;
        poor.property.insert(TIME, PopPRow::new(10.0));
        poor.desires[0].push(desire(100.0, vec![target(1, 1.0)]));
        poor.desires[1].push(desire(100.0, vec![target(2, 1.0)]));
        let mut rich = poor.clone();
        let savings = crate::game::personality::pop_savings_days(&rich.personality) * rich.day_savings(&market);
        assert!(savings > 0.0);
        rich.property.insert(COIN, PopPRow::new(savings));
        near(poor.coin_hunger(&market), 1.0);
        near(rich.coin_hunger(&market), 0.0);
        let extra = HashMap::default();
        let value = |pop: &Pop, factuals: &Factuals, id: usize| {
            pop.run_value(&factuals.processes[&id], factuals, Some(&market), &extra, &[])
        };
        let common = value(&rich, &factuals, 103);
        assert!(common > 0.0);
        near(value(&poor, &factuals, 103), 0.5 * common);
        near(value(&poor, &factuals, 101), value(&rich, &factuals, 101));
        factuals.config.pop.coin_hunger = 0.0;
        near(value(&poor, &factuals, 103), common);
    }

    /// Option 101 alone, with its tool slot a bucket of the tool and a
    /// second tool at efficiency 1.5.
    const TOOL2: usize = 10;

    fn bucket_world() -> Factuals {
        let mut factuals = world();
        let mut tool2 = plain_good(TOOL2, false);
        tool2.wear_rate = 0.03;
        factuals.goods.insert(TOOL2, tool2);
        let tools = ProcessInput::new(TOOL, 1.0, false, InputType::Capital, true)
            .with_bucket(vec![TOOL, TOOL2])
            .with_efficiency(vec![1.0, 1.5])
            .with_optional(InputEffect::Output(0.5));
        factuals.processes.insert(101, option(101, 0.25, vec![tools], 1, 5.0));
        factuals.processes.remove(&102);
        factuals.processes.remove(&103);
        factuals
    }

    #[test]
    fn value_a_subsistence_run_at_the_efficiency_of_the_member_serving_it() {
        // The run makes 5, 7.5 with the tool and 8.75 with the better tool.
        // The two tools wear the same, so the better one is worth a quarter
        // of the untooled run more.
        let factuals = bucket_world();
        let process = &factuals.processes[&101];
        let slot = process.get_input(TOOL).unwrap();
        let pop = hungry();
        let extra = HashMap::default();
        let value = |optionals: &[(&ProcessInput, usize)]| pop.run_value(process, &factuals, None, &extra, optionals);
        let bare = value(&[]);
        assert!(bare > 0.0);
        near(value(&[(slot, TOOL2)]) - value(&[(slot, TOOL)]), 0.25 * bare);
    }

    #[test]
    fn plan_a_subsistence_run_with_the_member_the_pop_holds() {
        // The next hour is valued with the member a run takes first, and the
        // run itself makes what that value counts.
        let factuals = bucket_world();
        let process = &factuals.processes[&101];
        let slot = process.get_input(TOOL).unwrap();
        let extra = HashMap::default();
        let time = process.required_time() * hungry().household_day(&factuals);
        let by = |member: usize| hungry().run_value(process, &factuals, None, &extra, &[(slot, member)]) / time;
        let mut steel = hungry();
        steel.property.insert(TOOL, PopPRow::new(1.0));
        let mut machine = hungry();
        machine.property.insert(TOOL2, PopPRow::new(1.0));
        near(steel.best_option_next_hour(&factuals, None), by(TOOL));
        near(machine.best_option_next_hour(&factuals, None), by(TOOL2));
        assert!(by(TOOL2) > by(TOOL));
        steel.run_subsistence(&factuals, None);
        machine.run_subsistence(&factuals, None);
        near(quantity(&steel, 1), 7.5);
        near(quantity(&machine, 1), 8.75);
    }
}

#[cfg(test)]
mod split_goods_sale_reserve_should {
    use super::*;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::job::{Job, JobLine};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn desire(amount: f64, targets: Vec<DesireTarget>) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 1,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: targets,
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn target(good: usize, efficiency: f64) -> DesireTarget {
        DesireTarget::new(good, DesireTargetType::Consume, efficiency)
    }

    fn stock(pop: &mut Pop, good: usize, quantity: f64) {
        pop.property.insert(good, PopPRow::new(quantity));
    }

    fn reserved(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.reserved).unwrap_or(0.0)
    }

    fn quantity(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    fn saved(pop: &Pop, good: usize) -> f64 {
        pop.savings.get(&good).copied().unwrap_or(0.0)
    }

    fn offered(offers: &[SellOffer], good: usize) -> f64 {
        offers
            .iter()
            .find(|offer| offer.good == good)
            .map(|offer| offer.amount)
            .unwrap_or(0.0)
    }

    fn world(processes: Vec<Process>) -> Factuals {
        let mut factuals = Factuals::new();
        for process in processes {
            factuals.processes.insert(process.id, process);
        }
        factuals
    }

    fn line(process: usize, target: Option<f64>, inputs: Vec<usize>) -> JobLine {
        JobLine::new(process, target, inputs)
    }

    fn input(good: usize, amount: f64, kind: InputType, optional: bool) -> ProcessInput {
        ProcessInput::new(good, amount, false, kind, optional)
    }

    fn work(id: usize, inputs: Vec<ProcessInput>) -> Process {
        let mut process = Process::new(id, "work", 0);
        for input in inputs {
            process = process.with_input(input);
        }
        process
    }

    /// Good 1 is the plan's input. Good 5 is only held.
    #[test]
    fn a_fixed_plan_reserves_its_inputs_and_offers_the_rest() {
        let mut pop = Pop::new(4);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property
            .insert(1, PopPRow::new(10.0).with_reserve(7.0));
        stock(&mut pop, 5, 4.0);
        let factuals = world(vec![work(
            1,
            vec![input(1, 2.0, InputType::Destroyed, false)],
        )]);
        let offers = pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 6.0);
        near(offered(&offers, 1), 4.0);
        near(offered(&offers, 5), 4.0);
        assert_eq!(offers.iter().map(|offer| offer.good).collect::<Vec<_>>(), vec![1, 5]);
        assert!(offers.iter().all(|offer| offer.seller == crate::game::actor::Actor::Pop(4)));
    }

    #[test]
    fn an_open_plan_stops_at_the_scarcer_required_input() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, None, Vec::new()), line(0, Some(0.0), Vec::new())]);
        stock(&mut pop, 1, 10.0);
        stock(&mut pop, 2, 10.0);
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(2, 4.0, InputType::Destroyed, false),
            ],
        )]);
        let offers = pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 2.5);
        near(reserved(&pop, 2), 10.0);
        near(offered(&offers, 1), 7.5);
        near(offered(&offers, 2), 0.0);
    }

    #[test]
    fn a_zero_plan_reserves_nothing() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(0.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        stock(&mut pop, 1, 5.0);
        let factuals = world(vec![work(
            1,
            vec![input(1, 1.0, InputType::Destroyed, false)],
        )]);
        let offers = pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 0.0);
        near(offered(&offers, 1), 5.0);
    }

    #[test]
    fn an_optional_is_reserved_only_when_listed_and_it_keeps_the_margin() {
        // A destroyed optional with no output effect lowers the margin, listed or not.
        let costly = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(2, 3.0, InputType::Destroyed, true),
            ],
        )]);
        let mut quiet = Pop::new(1);
        quiet.job = Job::new([line(1, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        stock(&mut quiet, 1, 10.0);
        stock(&mut quiet, 2, 10.0);
        quiet.split_goods_sale_reserve(&costly);
        near(reserved(&quiet, 1), 2.0);
        near(reserved(&quiet, 2), 0.0);

        let mut listed = Pop::new(1);
        listed.job = Job::new([line(1, Some(2.0), vec![2]), line(0, Some(0.0), Vec::new())]);
        stock(&mut listed, 1, 10.0);
        stock(&mut listed, 2, 10.0);
        listed.split_goods_sale_reserve(&costly);
        near(reserved(&listed, 1), 2.0);
        near(reserved(&listed, 2), 0.0);

        // Extra output of 20 covers the optional's cost of 3, so the listed good is reserved.
        let worth = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(2, 3.0, InputType::Destroyed, true)
                    .with_optional(InputEffect::ExtraOutput(5, 20.0)),
            ],
        )
        .with_output(ProcessOutput::new(5, 1.0, false))]);
        let mut kept = Pop::new(1);
        kept.job = Job::new([line(1, Some(2.0), vec![2]), line(0, Some(0.0), Vec::new())]);
        stock(&mut kept, 1, 10.0);
        stock(&mut kept, 2, 10.0);
        kept.split_goods_sale_reserve(&worth);
        near(reserved(&kept, 1), 2.0);
        near(reserved(&kept, 2), 6.0);
    }

    #[test]
    fn an_open_plan_does_not_let_an_optional_input_limit_the_run() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, None, vec![2]), line(0, Some(0.0), Vec::new())]);
        stock(&mut pop, 1, 4.0);
        stock(&mut pop, 2, 1.0);
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(2, 1.0, InputType::Destroyed, true),
            ],
        )]);
        pop.split_goods_sale_reserve(&factuals);
        // The optional does not limit the run, and a pure cost is not reserved.
        near(reserved(&pop, 1), 4.0);
        near(reserved(&pop, 2), 0.0);
    }

    #[test]
    fn a_factor_is_reserved_once() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(4.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        stock(&mut pop, 1, 20.0);
        stock(&mut pop, 3, 20.0);
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(3, 2.0, InputType::Factor, false),
            ],
        )]);
        pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 4.0);
        near(reserved(&pop, 3), 2.0);
    }

    #[test]
    fn a_later_line_reserves_what_the_first_line_left() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(2, Some(3.0), Vec::new())]);
        stock(&mut pop, 1, 5.0);
        let factuals = world(vec![
            work(1, vec![input(1, 1.0, InputType::Destroyed, false)]),
            work(2, vec![input(1, 1.0, InputType::Destroyed, false)]),
        ]);
        pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 5.0);
    }

    #[test]
    fn the_most_efficient_good_is_reserved_first() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 100.0);
        stock(&mut pop, 2, 2.0);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0), target(2, 2.0)]));
        pop.split_goods_sale_reserve(&world(vec![]));
        // Good 2 covers 4 satisfaction. Good 1 covers the other 6.
        near(reserved(&pop, 2), 2.0);
        near(reserved(&pop, 1), 6.0);
    }

    #[test]
    fn a_cap_sends_the_rest_of_the_level_to_the_next_good() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 100.0);
        stock(&mut pop, 2, 100.0);
        pop.desires[0].push(desire(
            10.0,
            vec![target(1, 1.0), target(2, 2.0).with_cap(0.5)],
        ));
        pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 2), 2.5);
        near(reserved(&pop, 1), 5.0);
    }

    #[test]
    fn an_efficiency_tie_splits_the_level_and_a_miss_goes_to_the_other_good() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 5, 10.0);
        stock(&mut pop, 2, 10.0);
        pop.desires[0].push(desire(4.0, vec![target(5, 1.0), target(2, 1.0)]));
        pop.split_goods_sale_reserve(&world(vec![]));
        // Equal goods take half each.
        near(reserved(&pop, 2), 2.0);
        near(reserved(&pop, 5), 2.0);
        // The lower id walks first, so a short stock of it passes its miss to the other good.
        let mut pop = Pop::new(1);
        stock(&mut pop, 5, 10.0);
        stock(&mut pop, 2, 1.0);
        pop.desires[0].push(desire(4.0, vec![target(5, 1.0), target(2, 1.0)]));
        pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 2), 1.0);
        near(reserved(&pop, 5), 3.0);
    }

    #[test]
    fn an_unfinished_basic_tier_still_reserves_common_but_not_luxury() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 4.0);
        stock(&mut pop, 4, 10.0);
        stock(&mut pop, 9, 5.0);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(3.0, vec![target(4, 1.0)]));
        pop.desires[2].push(desire(4.0, vec![target(6, 1.0)]));
        stock(&mut pop, 6, 8.0);
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        // Basic and common both reserve. The luxury good is offered.
        near(reserved(&pop, 1), 4.0);
        near(reserved(&pop, 4), 3.0);
        near(reserved(&pop, 6), 0.0);
        near(offered(&offers, 6), 8.0);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 5.0);
        near(offered(&offers, 4), 7.0);
        near(offered(&offers, 9), 5.0);
        near(offered(&offers, 1), 0.0);
    }

    #[test]
    fn reserve_does_not_park_coins() {
        let mut pop = Pop::new(1);
        pop.savings.insert(9, 7.0);
        stock(&mut pop, 1, 4.0);
        stock(&mut pop, 4, 10.0);
        stock(&mut pop, 9, 5.4);
        stock(&mut pop, 8, 0.5);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(3.0, vec![target(4, 1.0)]));
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 1), 4.0);
        near(reserved(&pop, 4), 3.0);
        // Coins already saved stay saved. Loose coins stay in quantity and on the offer.
        near(saved(&pop, 9), 7.0);
        near(quantity(&pop, 9), 5.4);
        near(quantity(&pop, 8), 0.5);
        near(offered(&offers, 9), 5.4);
        near(offered(&offers, 8), 0.5);
        near(offered(&offers, 4), 7.0);
    }

    #[test]
    fn a_short_coin_stack_stays_offered_and_common_is_reserved() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 4.0);
        stock(&mut pop, 4, 3.0);
        stock(&mut pop, 9, 0.5);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(3.0, vec![target(4, 1.0)]));
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 0.5);
        near(offered(&offers, 9), 0.5);
        near(reserved(&pop, 4), 3.0);
        near(offered(&offers, 4), 0.0);
    }

    #[test]
    fn satisfaction_already_covering_basic_reserves_nothing() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 10.0);
        stock(&mut pop, 4, 3.0);
        stock(&mut pop, 9, 5.0);
        let mut basic = desire(4.0, vec![target(1, 1.0)]);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);
        pop.desires[1].push(desire(3.0, vec![target(4, 1.0)]));
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 1), 0.0);
        near(reserved(&pop, 4), 3.0);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 5.0);
        near(offered(&offers, 9), 5.0);
    }

    #[test]
    fn luxury_reserves_every_level_the_stock_can_finish() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 1.0);
        stock(&mut pop, 4, 1.0);
        stock(&mut pop, 6, 100.0);
        stock(&mut pop, 9, 6.0);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(1.0, vec![target(4, 1.0)]));
        pop.desires[2].push(desire(4.0, vec![target(6, 1.0)]));
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        // One good fills its whole level. One hundred units is twenty-five levels.
        near(reserved(&pop, 6), 100.0);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 6.0);
        near(offered(&offers, 6), 0.0);
        near(offered(&offers, 9), 6.0);
    }

    #[test]
    fn luxury_stops_when_the_next_level_cannot_be_finished() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 1.0);
        stock(&mut pop, 4, 1.0);
        stock(&mut pop, 6, 4.0);
        stock(&mut pop, 9, 100.0);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(1.0, vec![target(4, 1.0)]));
        pop.desires[2].push(desire(4.0, vec![target(6, 1.0)]));
        pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 6), 4.0);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 100.0);
    }

    #[test]
    fn a_finished_luxury_level_opens_the_next_levels_caps() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 1.0);
        stock(&mut pop, 4, 1.0);
        stock(&mut pop, 2, 3.0);
        stock(&mut pop, 3, 100.0);
        stock(&mut pop, 9, 5.0);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(1.0, vec![target(4, 1.0)]));
        pop.desires[2].push(desire(
            10.0,
            vec![target(3, 1.0), target(2, 2.0)],
        ));
        pop.split_goods_sale_reserve(&world(vec![]));
        // Level 1 takes all of good 2 and 4 of good 3. Level 2 cannot finish, so good 3 stops at its cap.
        near(reserved(&pop, 2), 3.0);
        near(reserved(&pop, 3), 11.5);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 5.0);
    }
}

#[cfg(test)]
mod produce_should {
    use super::*;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::effects::ProcessEffect;
    use crate::game::factuals::Factuals;
    use crate::game::job::{Job, JobLine};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn line(process: usize, target: Option<f64>, inputs: Vec<usize>) -> JobLine {
        JobLine::new(process, target, inputs)
    }

    fn input(good: usize, amount: f64, kind: InputType, optional: bool) -> ProcessInput {
        ProcessInput::new(good, amount, false, kind, optional)
    }

    fn work(id: usize, inputs: Vec<ProcessInput>, output: Option<(usize, f64)>) -> Process {
        let mut process = Process::new(id, "work", 0);
        for input in inputs {
            process = process.with_input(input);
        }
        if let Some((good, amount)) = output {
            process = process.with_output(ProcessOutput::new(good, amount, false));
        }
        process
    }

    fn world(processes: Vec<Process>) -> Factuals {
        let mut factuals = Factuals::new();
        for process in processes {
            factuals.processes.insert(process.id, process);
        }
        factuals
    }

    fn row(pop: &Pop, good: usize) -> PopPRow {
        pop.property.get(&good).copied().unwrap_or_default()
    }

    #[test]
    fn skip_a_line_its_market_has_not_unlocked() {
        // Process 1 is locked behind tech 7. A pop holds no tech, so it
        // runs only once its market knows tech 7.
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(1, PopPRow::new(10.0));
        let mut factuals = world(vec![work(1, vec![input(1, 2.0, InputType::Destroyed, false)], Some((2, 5.0)))]);
        crate::game::techtree::lock_behind(&mut factuals, 7, &[1], &[]);
        let mut market_tech = crate::game::techtree::TechState::default();
        pop.produce_in(&factuals, Some(&market_tech));
        near(pop.job.lines[0].completed, 0.0);
        near(row(&pop, 1).quantity, 10.0);
        market_tech.unlocked.insert(7);
        pop.produce_in(&factuals, Some(&market_tech));
        near(pop.job.lines[0].completed, 3.0);
        near(row(&pop, 2).quantity, 15.0);
    }

    #[test]
    fn a_plan_spends_its_input_and_records_the_output() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property
            .insert(1, PopPRow::new(10.0).with_reserve(8.0).with_fresh(8.0));
        let factuals = world(vec![work(
            1,
            vec![input(1, 2.0, InputType::Destroyed, false)],
            Some((2, 5.0)),
        )]);
        pop.produce(&factuals);
        let spent = row(&pop, 1);
        // Two aged units go first, so four of the eight fresh units remain.
        near(spent.quantity, 4.0);
        near(spent.spent, 6.0);
        near(spent.fresh, 4.0);
        near(spent.reserved, 2.0);
        let made = row(&pop, 2);
        near(made.quantity, 15.0);
        near(made.produced, 15.0);
        near(made.fresh, 15.0);
    }

    #[test]
    fn an_idle_line_does_not_run_subsistence() {
        let mut pop = Pop::new(1);
        pop.subsistence_rate = 0.6;
        pop.property.insert(TIME, PopPRow::new(10.0));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.desires[0].push(Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(4, DesireTargetType::Consume, 1.0)],
            amount: 12.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        });
        pop.job = Job::new([line(1, Some(0.0), Vec::new()), line(9, None, Vec::new())]);
        let factuals = world(vec![work(
            1,
            vec![input(1, 1.0, InputType::Destroyed, false)],
            Some((2, 1.0)),
        )]);
        pop.produce(&factuals);
        near(row(&pop, TIME).quantity, 10.0);
        near(row(&pop, 1).quantity, 10.0);
        assert!(pop.property.get(&2).is_none());
        assert!(pop.property.get(&4).is_none());
    }

    #[test]
    fn the_second_line_uses_what_the_first_line_left() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(2.0), Vec::new()), line(2, None, Vec::new())]);
        pop.property.insert(1, PopPRow::new(10.0));
        let factuals = world(vec![
            work(
                1,
                vec![input(1, 2.0, InputType::Destroyed, false)],
                Some((3, 1.0)),
            ),
            work(
                2,
                vec![input(3, 1.0, InputType::Destroyed, false)],
                Some((4, 1.0)),
            ),
        ]);
        pop.produce(&factuals);
        near(row(&pop, 1).quantity, 6.0);
        near(row(&pop, 3).quantity, 0.0);
        near(row(&pop, 3).spent, 2.0);
        near(row(&pop, 4).quantity, 2.0);
        near(row(&pop, 4).produced, 2.0);
    }

    #[test]
    fn an_unlisted_optional_does_not_limit_the_run() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, None, Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(1, PopPRow::new(4.0));
        pop.property.insert(5, PopPRow::new(1.0));
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(5, 1.0, InputType::Destroyed, true),
            ],
            Some((2, 1.0)),
        )]);
        pop.produce(&factuals);
        near(row(&pop, 1).quantity, 0.0);
        near(row(&pop, 5).quantity, 1.0);
        near(row(&pop, 2).quantity, 4.0);
    }

    #[test]
    fn a_listed_optional_is_drawn() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, None, vec![5]), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(1, PopPRow::new(4.0));
        pop.property.insert(5, PopPRow::new(1.0));
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(5, 1.0, InputType::Destroyed, true),
            ],
            Some((2, 1.0)),
        )]);
        pop.produce(&factuals);
        // The optional is spent while it lasts. It does not stop the rest of the run.
        near(row(&pop, 1).quantity, 0.0);
        near(row(&pop, 5).quantity, 0.0);
        near(row(&pop, 5).spent, 1.0);
        near(row(&pop, 2).quantity, 4.0);
        // The line records the units its runs made.
        near(pop.line_made[0], 4.0);
    }

    #[test]
    fn capital_is_set_aside_as_used() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property
            .insert(7, PopPRow::new(10.0).with_reserve(6.0).with_fresh(10.0));
        let factuals = world(vec![work(
            1,
            vec![input(7, 2.0, InputType::Capital, false)],
            None,
        )]);
        pop.produce(&factuals);
        let tool = row(&pop, 7);
        near(tool.quantity, 4.0);
        near(tool.used, 6.0);
        near(tool.spent, 0.0);
        near(tool.reserved, 0.0);
        near(tool.fresh, 4.0);
    }

    #[test]
    fn a_missing_required_factor_runs_nothing() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(TIME, PopPRow::new(5.0));
        let factuals = world(vec![work(
            1,
            vec![
                input(8, 1.0, InputType::Factor, false),
                input(TIME, 1.0, InputType::Destroyed, false),
            ],
            Some((9, 1.0)),
        )]);
        pop.produce(&factuals);
        near(row(&pop, TIME).quantity, 5.0);
        near(row(&pop, TIME).spent, 0.0);
        assert!(pop.property.get(&9).is_none());
    }

    #[test]
    fn a_good_that_is_spent_and_made_records_the_output() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(1, PopPRow::new(10.0));
        let factuals = world(vec![work(
            1,
            vec![input(1, 1.0, InputType::Destroyed, false)],
            Some((1, 3.0)),
        )]);
        pop.produce(&factuals);
        let good = row(&pop, 1);
        near(good.quantity, 14.0);
        near(good.spent, 2.0);
        near(good.produced, 6.0);
        near(good.fresh, 6.0);
    }

    #[test]
    fn a_craft_consuming_a_labor_good_runs_from_the_pops_time() {
        const LABOR_GOOD: usize = 50;
        const GRAIN: usize = 51;
        const BREAD: usize = 52;
        let mut make_labor = work(
            10,
            vec![input(TIME, 2.0, InputType::Destroyed, false)],
            Some((LABOR_GOOD, 1.0)),
        );
        make_labor.process_tags.push(crate::game::process::ProcessTag::Labor);
        let bake = work(
            11,
            vec![
                input(LABOR_GOOD, 1.5, InputType::Destroyed, false),
                input(GRAIN, 1.0, InputType::Destroyed, false),
            ],
            Some((BREAD, 4.0)),
        );
        let factuals = world(vec![make_labor, bake]);
        let craft = factuals.get_process(11).unwrap();
        assert!(craft.is_craft_in(&factuals));
        near(craft.work_time(&factuals), 3.0);
        let val = crate::game::pop::line_value(craft, None, &factuals);
        near(val.output, 4.0);
        near(val.cost, 1.0);
        near(val.per_time, 1.0);

        let mut pop = Pop::new(1);
        pop.job = Job::new([line(11, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(TIME, PopPRow::new(10.0));
        pop.property.insert(GRAIN, PopPRow::new(2.0));
        pop.produce(&factuals);

        near(pop.job.lines[0].completed, 2.0);
        near(row(&pop, BREAD).produced, 8.0);
        near(row(&pop, GRAIN).spent, 2.0);
        near(row(&pop, TIME).spent, 6.0);
        near(row(&pop, TIME).quantity, 4.0);
        assert!(pop.property.get(&LABOR_GOOD).is_none());
    }

    #[test]
    fn a_craft_consuming_a_labor_good_uses_held_labor_before_time() {
        const LABOR_GOOD: usize = 50;
        const GRAIN: usize = 51;
        const BREAD: usize = 52;
        let mut make_labor = work(
            10,
            vec![input(TIME, 2.0, InputType::Destroyed, false)],
            Some((LABOR_GOOD, 1.0)),
        );
        make_labor.process_tags.push(crate::game::process::ProcessTag::Labor);
        let bake = work(
            11,
            vec![
                input(LABOR_GOOD, 1.5, InputType::Destroyed, false),
                input(GRAIN, 1.0, InputType::Destroyed, false),
            ],
            Some((BREAD, 4.0)),
        );
        let factuals = world(vec![make_labor, bake]);

        let mut pop = Pop::new(1);
        pop.job = Job::new([line(11, None, Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(LABOR_GOOD, PopPRow::new(2.0));
        pop.property.insert(TIME, PopPRow::new(2.0));
        pop.property.insert(GRAIN, PopPRow::new(5.0));
        pop.produce(&factuals);

        near(pop.job.lines[0].completed, 2.0);
        near(row(&pop, BREAD).produced, 8.0);
        near(row(&pop, LABOR_GOOD).spent, 2.0);
        near(row(&pop, LABOR_GOOD).quantity, 0.0);
        near(row(&pop, TIME).spent, 2.0);
        near(row(&pop, TIME).quantity, 0.0);
    }

    #[test]
    fn a_process_effect_is_stored() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        let process = work(1, vec![], Some((2, 1.0))).with_effect(ProcessEffect::Development(4.0));
        pop.produce(&world(vec![process]));
        // Two iterations scale the yield of 4.
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(8.0)]);
        near(row(&pop, 2).quantity, 2.0);
    }
}

#[cfg(test)]
mod consume_should {
    use crate::game::util::{HashMap, HashSet};

    use super::*;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::effects::DesireEffect;
    use crate::game::factuals::Factuals;
    use crate::game::good::Good;
    use crate::game::market::Market;
    use crate::game::pop_property::PopPRow;
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn desire(amount: f64, targets: Vec<DesireTarget>) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 1,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: targets,
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn target(good: usize, efficiency: f64) -> DesireTarget {
        DesireTarget::new(good, DesireTargetType::Consume, efficiency)
    }

    fn plain(id: usize) -> Good {
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 1.0,
            tags: HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        }
    }

    fn world(goods: Vec<Good>) -> Factuals {
        let mut factuals = Factuals::new();
        for good in goods {
            factuals.goods.insert(good.id, good);
        }
        factuals
    }

    fn row(pop: &Pop, good: usize) -> PopPRow {
        pop.property.get(&good).copied().unwrap_or_default()
    }

    #[test]
    fn each_good_takes_its_share_by_price() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0), target(2, 2.0)]));
        pop.property
            .insert(1, PopPRow::new(10.0).with_reserve(8.0).with_fresh(8.0));
        pop.property.insert(2, PopPRow::new(10.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        // At equal prices the shares follow efficiency, one third and two thirds.
        // Each good gives 10/3 units. Good 1 spends two aged units and 4/3 of a fresh unit.
        near(row(&pop, 1).quantity, 20.0 / 3.0);
        near(row(&pop, 1).consumed, 10.0 / 3.0);
        near(row(&pop, 1).fresh, 20.0 / 3.0);
        near(row(&pop, 1).reserved, 14.0 / 3.0);
        near(row(&pop, 2).quantity, 20.0 / 3.0);
        near(row(&pop, 2).consumed, 10.0 / 3.0);
        near(pop.desires[0][0].satisfaction, 10.0);
    }

    #[test]
    fn an_unfinished_basic_tier_does_not_consume_common() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(5.0, vec![target(2, 1.0)]));
        pop.property
            .insert(1, PopPRow::new(6.0).with_reserve(4.0).with_fresh(2.0));
        pop.property.insert(2, PopPRow::new(5.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        let basic = row(&pop, 1);
        // Four aged units go first, so the two fresh units go as well.
        near(basic.quantity, 0.0);
        near(basic.consumed, 6.0);
        near(basic.fresh, 0.0);
        near(basic.reserved, 0.0);
        near(pop.desires[0][0].satisfaction, 6.0);
        near(row(&pop, 2).quantity, 5.0);
        near(row(&pop, 2).consumed, 0.0);
        near(pop.desires[1][0].satisfaction, 0.0);
    }

    #[test]
    fn one_unmet_basic_desire_blocks_the_next_tier() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(2.0, vec![target(1, 1.0)]));
        pop.desires[0].push(desire(2.0, vec![target(2, 1.0)]));
        pop.desires[1].push(desire(5.0, vec![target(3, 1.0)]));
        pop.property.insert(1, PopPRow::new(2.0));
        pop.property.insert(3, PopPRow::new(5.0));
        pop.consume(&world(vec![]));
        near(pop.desires[0][0].satisfaction, 2.0);
        near(pop.desires[0][1].satisfaction, 0.0);
        near(row(&pop, 3).quantity, 5.0);
    }

    #[test]
    fn an_empty_basic_tier_lets_common_fill_from_stock() {
        let mut pop = Pop::new(1);
        pop.desires[1].push(desire(4.0, vec![target(2, 1.0)]));
        pop.property.insert(2, PopPRow::new(4.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 2).quantity, 0.0);
        near(pop.desires[1][0].satisfaction, 4.0);
    }

    #[test]
    fn satisfaction_already_held_opens_the_next_tier() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0)]));
        pop.desires[0][0].satisfaction = 10.0;
        pop.desires[1].push(desire(4.0, vec![target(2, 1.0)]));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.property.insert(2, PopPRow::new(4.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).quantity, 10.0);
        near(row(&pop, 2).quantity, 0.0);
        near(pop.desires[1][0].satisfaction, 4.0);
    }

    #[test]
    fn the_least_efficient_good_still_receives_its_minimum() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            12.0,
            vec![target(1, 10.0), target(2, 5.0), target(3, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(100.0));
        pop.property.insert(2, PopPRow::new(100.0));
        pop.property.insert(3, PopPRow::new(100.0));
        pop.consume(&world(vec![]));
        // Three goods: minimum 2, cap 8. Good 3 sits under its minimum, so it takes 2.
        // The other 10 follows efficiency, 20/3 and 10/3 satisfaction.
        near(row(&pop, 1).consumed, 2.0 / 3.0);
        near(row(&pop, 2).consumed, 2.0 / 3.0);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[0][0].satisfaction, 12.0);
    }

    #[test]
    fn a_zero_minimum_takes_its_share_like_any_other_good() {
        // Three goods, equal efficiency and price. Good 1 names no floor, which only
        // lets it fall under one sixth. Each good takes a third of the level.
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            6.0,
            vec![target(1, 1.0).with_min(0.0), target(2, 1.0), target(3, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.property.insert(2, PopPRow::new(10.0));
        pop.property.insert(3, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).consumed, 2.0);
        near(row(&pop, 2).consumed, 2.0);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[0][0].satisfaction, 6.0);
    }

    #[test]
    fn a_more_efficient_zero_minimum_is_taken_first() {
        // Good 1 names no floor and satisfies ten times the others, so it takes its cap.
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            6.0,
            vec![target(1, 10.0).with_min(0.0), target(2, 1.0), target(3, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.property.insert(2, PopPRow::new(10.0));
        pop.property.insert(3, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).consumed, 0.4);
        near(row(&pop, 2).consumed, 1.0);
        near(row(&pop, 3).consumed, 1.0);
        near(pop.desires[0][0].satisfaction, 6.0);
    }

    #[test]
    fn a_zero_minimum_is_taken_when_it_is_the_only_stock() {
        // The other two goods are missing, so the no-floor good fills the whole level.
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            6.0,
            vec![target(1, 1.0).with_min(0.0), target(2, 1.0), target(3, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).consumed, 6.0);
        near(pop.desires[0][0].satisfaction, 6.0);
    }

    /// A market that prices goods 1 to 3 at `prices`, in the order given.
    fn priced(prices: [f64; 3]) -> Market {
        let mut market = Market::new(1);
        for (at, price) in prices.into_iter().enumerate() {
            market.set_amv(at + 1, price);
        }
        market
    }

    /// Basic food is grain (good 1, efficiency 1) and bread (good 2, efficiency 2).
    /// Common food is bread and beer (good 3, efficiency 1.5). Both are 12 satisfaction.
    fn bread_and_beer_pop(grain: f64, bread: f64, beer: f64) -> Pop {
        let mut pop = Pop::new(1);
        let mut basic = desire(12.0, vec![target(1, 1.0), target(2, 2.0)]);
        basic.tier = 0;
        pop.desires[0].push(basic);
        pop.desires[1].push(desire(12.0, vec![target(2, 1.0), target(3, 1.5)]));
        for (good, amount) in [(1, grain), (2, bread), (3, beer)] {
            if amount > 0.0 {
                pop.property.insert(good, PopPRow::new(amount));
            }
        }
        pop
    }

    #[test]
    fn eat_what_shopping_bought_for_each_desire() {
        // Grain costs 3 a unit and bread 2, so basic costs 3 and 1 a satisfaction and
        // shopping aims at 25% grain and 75% bread. Beer costs 9 a unit, so common
        // costs 2 and 6 a satisfaction and shopping aims at 75% bread and 25% beer.
        // That buys 3 grain and 4.5 bread for basic, 9 bread and 2 beer for common.
        let market = priced([3.0, 2.0, 9.0]);
        let mut pop = bread_and_beer_pop(3.0, 13.5, 2.0);
        pop.consume_at(&world(vec![plain(1), plain(2), plain(3)]), Some(&market));
        // Basic eats its own 4.5 bread. The common bread is left for the common desire.
        near(row(&pop, 1).consumed, 3.0);
        near(row(&pop, 2).consumed, 13.5);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[0][0].satisfaction, 12.0);
        near(pop.desires[1][0].satisfaction, 12.0);
    }

    #[test]
    fn eat_the_goods_set_aside_for_each_desire_before_any_share() {
        // The shop set aside 12 grain for basic and the bread and beer for common.
        // Shares alone would send basic to the bread, but the cover says grain.
        let market = priced([3.0, 2.0, 9.0]);
        let mut pop = bread_and_beer_pop(12.0, 9.0, 2.0);
        pop.add_cover(0, 0, 1.0, 0, 12.0);
        pop.add_cover(1, 0, 1.0, 0, 9.0);
        pop.add_cover(1, 0, 1.0, 1, 3.0);
        pop.consume_at(&world(vec![plain(1), plain(2), plain(3)]), Some(&market));
        near(row(&pop, 1).consumed, 12.0);
        near(row(&pop, 2).consumed, 9.0);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[0][0].satisfaction, 12.0);
        near(pop.desires[1][0].satisfaction, 12.0);
    }

    #[test]
    fn the_cover_survives_release_holds_until_the_pop_has_eaten() {
        // The day runs reserve, shop, release holds, then eating. The cover the shop stored
        // must still be there at night, so basic does not eat the bread common was bought.
        let market = priced([3.0, 2.0, 9.0]);
        let factuals = world(vec![plain(1), plain(2), plain(3)]);
        let mut pop = bread_and_beer_pop(12.0, 9.0, 2.0);
        pop.add_cover(0, 0, 1.0, 0, 12.0);
        pop.add_cover(1, 0, 1.0, 0, 9.0);
        pop.add_cover(1, 0, 1.0, 1, 3.0);
        pop.release_holds();
        near(pop.cover_slot(0, 0, 1.0, 0), 12.0);
        near(pop.cover_slot(1, 0, 1.0, 0), 9.0);
        pop.consume_at(&factuals, Some(&market));
        near(row(&pop, 1).consumed, 12.0);
        near(row(&pop, 2).consumed, 9.0);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[1][0].satisfaction, 12.0);
        // Eating clears the cover, so the next morning starts without it.
        near(pop.cover_slot(0, 0, 1.0, 0), 0.0);
        near(pop.cover_slot(1, 0, 1.0, 0), 0.0);
        near(pop.desire_hold_at(1, 0, 1.0), 0.0);
    }

    #[test]
    fn a_level_short_by_rounding_dust_lets_the_next_tier_be_eaten() {
        // Basic sits 1e-14 under its amount, which is met within the tolerance the reserve
        // uses. Common is eaten instead of being gated out.
        let mut pop = Pop::new(1);
        let mut basic = desire(3.0, vec![target(1, 1.0)]);
        basic.tier = 0;
        basic.satisfaction = 3.0 - 1e-14;
        pop.desires[0].push(basic);
        pop.desires[1].push(desire(5.0, vec![target(2, 1.0)]));
        pop.property.insert(2, PopPRow::new(5.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        near(pop.desires[1][0].satisfaction, 5.0);
        near(row(&pop, 2).consumed, 5.0);
    }

    #[test]
    fn a_reserve_stores_the_cover_each_good_was_held_for() {
        let market = priced([3.0, 2.0, 9.0]);
        let factuals = world(vec![plain(1), plain(2), plain(3)]);
        let mut pop = bread_and_beer_pop(3.0, 13.5, 2.0);
        pop.split_priced_goods(&factuals, Some(&market));
        // Basic holds 3 grain and 9 bread satisfaction. Common holds 9 bread and 3 beer.
        near(pop.cover_slot(0, 0, 1.0, 0), 3.0);
        near(pop.cover_slot(0, 0, 1.0, 1), 9.0);
        near(pop.cover_slot(1, 0, 1.0, 0), 9.0);
        near(pop.cover_slot(1, 0, 1.0, 1), 3.0);
    }

    #[test]
    fn eat_each_desire_by_the_same_shares_as_the_morning_reserve() {
        let market = priced([3.0, 2.0, 9.0]);
        let factuals = world(vec![plain(1), plain(2), plain(3)]);
        let mut pop = bread_and_beer_pop(3.0, 13.5, 2.0);
        pop.split_priced_goods(&factuals, Some(&market));
        // Everything held is spoken for, and nothing is left to sell.
        near(row(&pop, 1).reserved, 3.0);
        near(row(&pop, 2).reserved, 13.5);
        near(row(&pop, 3).reserved, 2.0);
        near(pop.desire_hold_at(0, 0, 1.0), 12.0);
        near(pop.desire_hold_at(1, 0, 1.0), 12.0);
    }

    #[test]
    fn a_basic_desire_with_no_grain_eats_the_bread_it_has() {
        // No grain is held, so basic takes all of its 12 from the bread, 6 units.
        // Common is left 7.5 bread and beer, and the bread is under its 9 aim.
        let market = priced([3.0, 2.0, 9.0]);
        let mut pop = bread_and_beer_pop(0.0, 13.5, 2.0);
        pop.consume_at(&world(vec![plain(1), plain(2), plain(3)]), Some(&market));
        near(row(&pop, 2).consumed, 13.5);
        near(pop.desires[0][0].satisfaction, 12.0);
        near(pop.desires[1][0].satisfaction, 7.5 + 3.0);
    }

    #[test]
    fn a_short_basic_desire_eats_before_common_runs() {
        let market = priced([3.0, 2.0, 9.0]);
        let mut pop = bread_and_beer_pop(0.0, 3.0, 2.0);
        pop.consume_at(&world(vec![plain(1), plain(2), plain(3)]), Some(&market));
        near(row(&pop, 2).consumed, 3.0);
        near(pop.desires[0][0].satisfaction, 6.0);
        // Basic is not covered, so common eats nothing.
        near(row(&pop, 3).quantity, 2.0);
        near(pop.desires[1][0].satisfaction, 0.0);
    }

    #[test]
    fn every_desire_takes_its_share_before_any_takes_more() {
        // Both want bread. The first also wants beer, which is missing. Its share
        // of the bread is half, not the whole cap, so the second still gets its half.
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(8.0, vec![target(1, 1.0), target(2, 1.0)]));
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.property.insert(1, PopPRow::new(8.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        near(pop.desires[0][0].satisfaction, 4.0);
        near(pop.desires[0][1].satisfaction, 4.0);
        near(row(&pop, 1).quantity, 0.0);
    }

    #[test]
    fn a_later_level_still_stops_at_the_cap() {
        let mut pop = Pop::new(1);
        let mut luxury = desire(10.0, vec![target(1, 1.0), target(2, 1.0)]);
        luxury.tier = 2;
        pop.desires[0].clear();
        pop.desires.resize(3, Vec::new());
        pop.desires[2].push(luxury);
        pop.property.insert(1, PopPRow::new(100.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        // One good fills the first level alone, then the second level up to its cap of 7.5.
        near(row(&pop, 1).consumed, 10.0 + 7.5);
    }

    #[test]
    fn one_good_fills_the_first_level_alone_and_the_next_tier_follows() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(8.0, vec![target(1, 1.0), target(2, 1.0)]));
        pop.desires[1].push(desire(4.0, vec![target(3, 1.0)]));
        pop.property.insert(1, PopPRow::new(100.0));
        pop.property.insert(3, PopPRow::new(4.0));
        pop.consume(&world(vec![]));
        // The missing good leaves its share to the one held, past its cap of 6.
        near(row(&pop, 1).consumed, 8.0);
        near(pop.desires[0][0].satisfaction, 8.0);
        near(row(&pop, 3).quantity, 0.0);
        near(pop.desires[1][0].satisfaction, 4.0);
    }

    #[test]
    fn one_good_covers_a_basic_desire_alone() {
        let mut pop = Pop::new(1);
        let mut basic = desire(8.0, vec![target(1, 1.0), target(2, 1.0)]);
        basic.tier = 0;
        pop.desires[0].push(basic);
        pop.property.insert(1, PopPRow::new(100.0));
        pop.consume(&world(vec![]));
        // A basic desire has no cap below the whole desire, so the held good meets all of it.
        near(row(&pop, 1).consumed, 8.0);
        near(pop.desires[0][0].satisfaction, 8.0);
    }

    #[test]
    fn an_efficiency_tie_consumes_the_lower_good_id() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(2, 1.0), target(1, 1.0)]));
        pop.property.insert(1, PopPRow::new(2.0));
        pop.property.insert(2, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).quantity, 0.0);
        near(row(&pop, 2).quantity, 8.0);
        near(pop.desires[0][0].satisfaction, 4.0);
    }

    #[test]
    fn a_consumed_good_adds_its_decay_results() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.property.insert(1, PopPRow::new(4.0));
        let mut good = plain(1);
        good.decay_result.insert(7, 0.5);
        pop.consume(&world(vec![good]));
        near(row(&pop, 1).quantity, 0.0);
        near(row(&pop, 1).consumed, 4.0);
        near(row(&pop, 7).quantity, 2.0);
        near(row(&pop, 7).produced, 0.0);
    }

    #[test]
    fn a_use_target_is_set_aside() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            4.0,
            vec![DesireTarget::new(1, DesireTargetType::Use, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(10.0).with_fresh(10.0));
        let mut good = plain(1);
        good.decay_result.insert(7, 1.0);
        pop.consume(&world(vec![good]));
        let tool = row(&pop, 1);
        near(tool.quantity, 6.0);
        near(tool.used, 4.0);
        near(tool.consumed, 0.0);
        near(tool.fresh, 6.0);
        assert!(pop.property.get(&7).is_none());
        near(pop.desires[0][0].satisfaction, 4.0);
    }

    #[test]
    fn luxury_repeats_until_a_level_cannot_be_finished() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[0][0].satisfaction = 1.0;
        pop.desires[1].push(desire(1.0, vec![target(2, 1.0)]));
        pop.desires[1][0].satisfaction = 1.0;
        pop.desires[2].push(desire(4.0, vec![target(3, 1.0).with_cap(1.0)]));
        pop.property.insert(1, PopPRow::new(5.0));
        pop.property.insert(3, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        // Two full levels take eight. The third level takes the two that remain.
        near(row(&pop, 1).quantity, 5.0);
        near(row(&pop, 3).quantity, 0.0);
        near(row(&pop, 3).consumed, 10.0);
        near(pop.desires[2][0].satisfaction, 10.0);
    }

    #[test]
    fn an_unmet_common_tier_holds_luxury() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(4.0, vec![target(2, 1.0)]));
        pop.desires[2].push(desire(4.0, vec![target(3, 1.0)]));
        pop.property.insert(1, PopPRow::new(1.0));
        pop.property.insert(2, PopPRow::new(1.0));
        pop.property.insert(3, PopPRow::new(4.0));
        pop.consume(&world(vec![]));
        near(pop.desires[0][0].satisfaction, 1.0);
        // Common eats the one unit it holds and is still short.
        near(pop.desires[1][0].satisfaction, 1.0);
        near(row(&pop, 2).quantity, 0.0);
        near(row(&pop, 3).quantity, 4.0);
        near(pop.desires[2][0].satisfaction, 0.0);
    }

    #[test]
    fn a_met_desire_records_its_bonus() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[0][0].effect.push(DesireEffect::Development(5.0, true));
        pop.desires[0][0]
            .effect
            .push(DesireEffect::Satisfaction(2.0, true));
        pop.property.insert(1, PopPRow::new(4.0));
        pop.consume(&world(vec![plain(1)]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(5.0)]);
    }

    #[test]
    fn an_unmet_desire_records_its_malus() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[0][0].effect.push(DesireEffect::Birthrate(0.2, false));
        pop.consume(&world(vec![]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Birthrate(-0.2)]);
    }

    #[test]
    fn a_half_met_bonus_keeps_half_its_rate() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[0][0].effect.push(DesireEffect::Development(8.0, true));
        pop.property.insert(1, PopPRow::new(2.0));
        pop.consume(&world(vec![plain(1)]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(4.0)]);
    }

    #[test]
    fn an_unsatisfied_bonus_is_left_out() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[0][0].effect.push(DesireEffect::Development(5.0, true));
        pop.consume(&world(vec![]));
        assert!(pop.stored_effects.is_empty());
    }

    #[test]
    fn luxury_development_keeps_levels_past_the_first() {
        let mut pop = Pop::new(1);
        pop.desires[2].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[2][0].satisfaction = 8.0;
        pop.desires[2][0].effect.push(DesireEffect::Development(3.0, true));
        pop.consume(&world(vec![]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(6.0)]);
    }

    #[test]
    fn common_development_stops_at_one_level() {
        let mut pop = Pop::new(1);
        pop.desires[1].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[1][0].satisfaction = 8.0;
        pop.desires[1][0].effect.push(DesireEffect::Development(3.0, true));
        pop.consume(&world(vec![]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(3.0)]);
    }
}

#[cfg(test)]
mod growth_phase_should {
    use super::{Pop, PopEffect};
    use crate::game::factuals::Factuals;
    use crate::game::household::{DemographicRates, Household, HouseholdTarget};
    use crate::game::sentiment::Sentiment;
    use crate::game::species::Species;

    fn tick(household: Household, rates: &DemographicRates, factuals: &Factuals) -> Household {
        let mut household = household;
        household.update(rates, factuals.config.pop.turn_length, &factuals.config.pop);
        household
    }

    fn pop_at(count: f64) -> Pop {
        let mut pop = Pop::new(1);
        pop.demographics.household = Household::with_count(count);
        pop
    }

    #[test]
    fn a_content_pop_follows_the_baseline_for_one_year() {
        let factuals = Factuals::new();
        let mut pop = pop_at(10.0);
        let expected = tick(pop.demographics.household, &DemographicRates::baseline(), &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
    }

    #[test]
    fn a_zero_species_bundle_keeps_the_baseline_partnership() {
        let factuals = Factuals::new().with_species(Species::new(0, "human"));
        let mut pop = pop_at(10.0);
        pop.demographics.species = 0;
        let expected = tick(pop.demographics.household, &DemographicRates::baseline(), &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
    }

    #[test]
    fn hope_scales_births_per_woman() {
        let factuals = Factuals::new().with_species(Species::new(0, "human"));
        let mut pop = pop_at(10.0);
        pop.demographics.species = 0;
        pop.sentiment = Sentiment::from_parts(0.0, 0.0, 0.0, 0.0, 1.0);
        let mut rates = DemographicRates::baseline();
        rates.birth_per_woman *= 1.25;
        let expected = tick(pop.demographics.household, &rates, &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
    }

    #[test]
    fn stored_birth_and_mortality_are_applied_and_removed() {
        let factuals = Factuals::new();
        let mut pop = pop_at(10.0);
        pop.stored_effects = vec![
            PopEffect::Birthrate(0.1),
            PopEffect::Mortality(HouseholdTarget::INFANTS, 0.2),
            PopEffect::Development(2.0),
        ];
        let mut rates = DemographicRates::baseline();
        rates.birth_per_woman += 0.1;
        rates.apply_mortality(HouseholdTarget::INFANTS, 0.2);
        let expected = tick(pop.demographics.household, &rates, &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(2.0)]);
    }

    #[test]
    fn a_pop_under_one_household_skips_the_tick() {
        let factuals = Factuals::new();
        let mut pop = pop_at(0.5);
        pop.stored_effects = vec![PopEffect::Birthrate(0.1)];
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household.count, 0.5);
        assert_eq!(pop.stored_effects, vec![PopEffect::Birthrate(0.1)]);
    }

    #[test]
    fn turn_length_comes_from_config() {
        let mut factuals = Factuals::new();
        factuals.config.pop.turn_length = 4.0;
        let mut pop = pop_at(10.0);
        let expected = tick(pop.demographics.household, &DemographicRates::baseline(), &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
    }

    #[test]
    fn growth_records_the_population_before_the_tick() {
        let factuals = Factuals::new();
        let mut pop = pop_at(10.0);
        let before = pop.demographics.total_population();
        pop.growth_phase(&factuals);
        assert_eq!(pop.pre_growth_population, before);
    }

    #[test]
    fn growth_records_the_change_in_households_and_survives_the_rescale() {
        let factuals = Factuals::new();
        let mut pop = pop_at(10.0);
        pop.growth_phase(&factuals);
        let change = pop.demographics.household.count - 10.0;
        assert_eq!(pop.records.growth_households, change);
        pop.rescale();
        assert_eq!(pop.records.growth_households, change);
    }

    #[test]
    fn a_pop_under_one_household_records_no_growth() {
        let factuals = Factuals::new();
        let mut pop = pop_at(0.5);
        pop.records.growth_households = 3.0;
        pop.growth_phase(&factuals);
        assert_eq!(pop.records.growth_households, 0.0);
    }
}

#[cfg(test)]
mod apply_demographic_changes_should {
    use super::Pop;
    use crate::game::culture::Culture;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{DemoDesire, Desire, DesireEffect, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::household::Household;
    use crate::game::scalingfactor::ScalingFactor;
    use crate::game::species::Species;

    fn target(good: usize, efficiency: f64) -> DesireTarget {
        DesireTarget::new(good, DesireTargetType::Consume, efficiency)
    }

    fn pop_desire(source: DemographicSource, goods: Vec<DesireTarget>, amount: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source,
            demo_desire_id: 1,
            priority: 3,
            target: goods,
            amount,
            satisfaction: 4.0,
            category: None,
            effect: vec![DesireEffect::Satisfaction(2.0, true)],
            scalar: ScalingFactor::Household(1.0),
            decay: 0.0,
        }
    }

    #[test]
    fn a_changed_amount_is_scaled_and_satisfaction_stays() {
        let demo = DemoDesire::new(1)
            .with_tier(0)
            .with_scalar(ScalingFactor::Household(1.0))
            .with_good(target(1, 1.0))
            .with_amount(2.0);
        let factuals = Factuals::new().with_species(Species::new(0, "human").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.demographics.species = 0;
        pop.demographics.household = Household::with_count(10.0);
        pop.desires[0].push(pop_desire(
            DemographicSource::Species(0),
            vec![target(1, 1.0)],
            10.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[0][0].amount, 20.0);
        assert_eq!(pop.desires[0][0].satisfaction, 4.0);
        assert_eq!(
            pop.desires[0][0].effect,
            vec![DesireEffect::Satisfaction(2.0, true)]
        );
        assert_eq!(pop.desires[0][0].priority, 3);
    }

    #[test]
    fn a_changed_bucket_replaces_the_goods() {
        let demo = DemoDesire::new(1)
            .with_tier(0)
            .with_good(target(1, 1.0))
            .with_good(target(3, 4.0));
        let factuals = Factuals::new().with_species(Species::new(0, "human").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.desires[0].push(pop_desire(
            DemographicSource::Species(0),
            vec![target(1, 9.0), target(2, 9.0)],
            1.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[0][0].target[0].good, 1);
        assert_eq!(pop.desires[0][0].target[0].efficiency, 1.0);
        assert_eq!(pop.desires[0][0].target[1].good, 3);
        assert_eq!(pop.desires[0][0].target[1].efficiency, 4.0);
        assert_eq!(pop.desires[0][0].satisfaction, 4.0);
    }

    #[test]
    fn a_reordered_bucket_is_replaced() {
        let demo = DemoDesire::new(1)
            .with_tier(0)
            .with_good(target(2, 1.0))
            .with_good(target(1, 6.0));
        let factuals = Factuals::new().with_species(Species::new(0, "human").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.desires[0].push(pop_desire(
            DemographicSource::Species(0),
            vec![target(1, 9.0), target(2, 9.0)],
            1.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[0][0].target[0].good, 2);
        assert_eq!(pop.desires[0][0].target[1].good, 1);
        assert_eq!(pop.desires[0][0].target[1].efficiency, 6.0);
    }

    #[test]
    fn the_same_goods_keep_the_pop_bucket() {
        let demo = DemoDesire::new(1)
            .with_tier(0)
            .with_good(target(1, 1.0))
            .with_good(target(2, 1.0));
        let factuals = Factuals::new().with_species(Species::new(0, "human").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.desires[0].push(pop_desire(
            DemographicSource::Species(0),
            vec![target(1, 9.0), target(2, 8.0)],
            1.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[0][0].target[0].efficiency, 9.0);
        assert_eq!(pop.desires[0][0].target[1].efficiency, 8.0);
        assert_eq!(pop.desires[0][0].amount, 1.0);
    }

    #[test]
    fn a_missing_demographic_desire_is_left_as_it_is() {
        let factuals = Factuals::new();
        let mut pop = Pop::new(1);
        pop.desires[1].push(pop_desire(
            DemographicSource::Culture(4),
            vec![target(1, 3.0)],
            6.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[1][0].amount, 6.0);
        assert_eq!(pop.desires[1][0].target[0].efficiency, 3.0);
    }

    #[test]
    fn a_culture_desire_scales_with_the_pop() {
        let demo = DemoDesire::new(1)
            .with_tier(1)
            .with_scalar(ScalingFactor::Household(1.0))
            .with_good(target(5, 1.0))
            .with_amount(3.0);
        let factuals = Factuals::new().with_culture(Culture::new(2, "river").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.demographics.household = Household::with_count(4.0);
        pop.desires[1].push(pop_desire(
            DemographicSource::Culture(2),
            vec![target(5, 1.0)],
            4.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[1][0].amount, 12.0);
    }
}

#[cfg(test)]
mod decay_should {
    use crate::game::util::{HashMap, HashSet};

    use super::Pop;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::Desire;
    use crate::game::effects::PopEffect;
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::pop_property::PopPRow;
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn good(id: usize, decay_rate: f64) -> Good {
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 1.0,
            tags: HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        }
    }

    fn desire(amount: f64, satisfaction: f64, decay: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 1,
            target: vec![],
            amount,
            satisfaction,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay,
        }
    }

    #[test]
    fn wear_each_used_member_of_a_bucket_by_its_own_wear() {
        // Wood wears 0.10 and iron 0.04. A used unit is left out of the
        // night's rot, so only the idle wood rots, 2% of 1.
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.02).with_wear_rate(0.10));
        factuals.goods.insert(2, good(2, 0.02).with_wear_rate(0.04));
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(1.0).with_used(1.0));
        pop.property.insert(2, PopPRow::new(0.0).with_used(1.0));
        pop.decay_goods(&factuals);
        near(pop.property[&1].quantity, 1.88);
        near(pop.property[&1].lost, 0.12);
        near(pop.property[&2].quantity, 0.96);
        near(pop.property[&2].lost, 0.04);
    }

    #[test]
    fn a_used_exposure_good_with_no_wear_does_not_wear_or_rot() {
        let mut factuals = Factuals::new();
        let mut kind = good(1, 0.5);
        kind.tags.insert(GoodTag::Exposure);
        factuals.goods.insert(1, kind);
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(1.0).with_used(1.0));
        pop.decay_goods(&factuals);
        near(pop.property[&1].quantity, 2.0);
        near(pop.property[&1].lost, 0.0);
    }

    #[test]
    fn aging_stock_rots_and_fresh_stays() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.25));
        let mut pop = Pop::new(1);
        pop.property.insert(
            1,
            PopPRow::new(10.0)
                .with_fresh(6.0)
                .with_consumed(3.0)
                .with_reserve(2.0),
        );
        pop.decay_goods(&factuals);
        let row = pop.property.get(&1).unwrap();
        near(row.quantity, 9.0);
        near(row.fresh, 6.0);
        near(row.lost, 1.0);
        near(row.consumed, 3.0);
        near(row.reserved, 2.0);
    }

    #[test]
    fn a_zero_rate_keeps_the_stock() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.0));
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(10.0));
        pop.decay_goods(&factuals);
        let row = pop.property.get(&1).unwrap();
        near(row.quantity, 10.0);
        near(row.lost, 0.0);
    }

    #[test]
    fn excess_time_is_lost() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(TIME, good(TIME, 1.0));
        let mut pop = Pop::new(1);
        pop.property.insert(TIME, PopPRow::new(12.0));
        pop.decay_goods(&factuals);
        let row = pop.property.get(&TIME).unwrap();
        near(row.quantity, 0.0);
        near(row.lost, 12.0);
    }

    #[test]
    fn an_owned_exposure_good_stays_whole() {
        let mut kind = good(1, 1.0);
        kind.tags.insert(GoodTag::Exposure);
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, kind);
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(10.0));
        pop.decay_goods(&factuals);
        let row = pop.property.get(&1).unwrap();
        near(row.quantity, 10.0);
        near(row.lost, 0.0);
    }

    #[test]
    fn rot_credits_the_decay_result() {
        let mut kind = good(1, 1.0);
        kind.decay_result.insert(2, 0.5);
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, kind);
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(4.0));
        pop.decay_goods(&factuals);
        near(pop.property.get(&1).unwrap().quantity, 0.0);
        near(pop.property.get(&1).unwrap().lost, 4.0);
        near(pop.property.get(&2).unwrap().quantity, 2.0);
    }

    #[test]
    fn used_returns_and_then_rots() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.5));
        let mut pop = Pop::new(1);
        pop.property
            .insert(1, PopPRow::new(4.0).with_fresh(2.0).with_used(6.0));
        pop.decay_goods(&factuals);
        let row = pop.property.get(&1).unwrap();
        near(row.quantity, 6.0);
        near(row.used, 0.0);
        near(row.fresh, 2.0);
        near(row.lost, 4.0);
    }

    #[test]
    fn a_bonus_good_is_added_after_the_rot() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(4, good(4, 1.0));
        let mut pop = Pop::new(1);
        pop.property.insert(4, PopPRow::new(10.0));
        pop.stored_effects = vec![
            PopEffect::BonusGood { good: 4, amount: 1.5 },
            PopEffect::Development(2.0),
        ];
        pop.decay_goods(&factuals);
        let row = pop.property.get(&4).unwrap();
        near(row.quantity, 1.5);
        near(row.lost, 10.0);
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(2.0)]);
    }

    #[test]
    fn satisfaction_is_kept_by_one_minus_decay() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(10.0, 10.0, 0.2));
        pop.desires[1].push(desire(8.0, 4.0, 1.0));
        pop.desires[2].push(desire(6.0, 3.0, 0.0));
        pop.decay_desires();
        near(pop.desires[0][0].satisfaction, 8.0);
        near(pop.desires[1][0].satisfaction, 0.0);
        near(pop.desires[2][0].satisfaction, 3.0);
        assert_eq!(pop.desires[0][0].amount, 10.0);
        assert_eq!(pop.desires[1][0].amount, 8.0);
        assert_eq!(pop.desires[2][0].amount, 6.0);
    }
}

#[cfg(test)]
mod rescale_should {
    use super::Pop;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::household::Household;
    use crate::game::job::JobLine;
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn desire(amount: f64, satisfaction: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 1,
            target: vec![DesireTarget::new(1, DesireTargetType::Consume, 9.0)],
            amount,
            satisfaction,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay: 0.0,
        }
    }

    fn pop_of(count: f64, recorded: f64) -> Pop {
        let mut pop = Pop::new(1);
        pop.demographics.household = Household::with_count(count);
        pop.pre_growth_population = recorded;
        pop
    }

    #[test]
    fn a_larger_pop_raises_plans_and_desire_amounts() {
        let mut pop = pop_of(3.0, 10.0);
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, None, vec![]);
        pop.desires[0].push(desire(20.0, 8.0));
        pop.desires[1].push(desire(10.0, 4.0));
        pop.rescale();
        near(pop.job.lines[0].target.unwrap(), 6.0);
        assert!(pop.job.lines[1].target.is_none());
        near(pop.desires[0][0].amount, 30.0);
        near(pop.desires[0][0].satisfaction, 8.0);
        near(pop.desires[0][0].target[0].efficiency, 9.0);
        near(pop.desires[1][0].amount, 15.0);
        near(pop.pre_growth_population, 15.0);
        pop.rescale();
        near(pop.job.lines[0].target.unwrap(), 6.0);
        near(pop.desires[0][0].amount, 30.0);
    }

    #[test]
    fn a_smaller_pop_lowers_them() {
        let mut pop = pop_of(1.0, 10.0);
        pop.job.lines[0] = JobLine::new(1, Some(2.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(0.0), vec![]);
        pop.desires[0].push(desire(8.0, 3.0));
        pop.rescale();
        near(pop.job.lines[0].target.unwrap(), 1.0);
        near(pop.job.lines[1].target.unwrap(), 0.0);
        near(pop.desires[0][0].amount, 4.0);
        near(pop.desires[0][0].satisfaction, 3.0);
    }

    #[test]
    fn the_same_population_keeps_the_values() {
        let mut pop = pop_of(2.0, 10.0);
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.desires[0].push(desire(20.0, 8.0));
        pop.rescale();
        near(pop.job.lines[0].target.unwrap(), 4.0);
        near(pop.desires[0][0].amount, 20.0);
        near(pop.desires[0][0].satisfaction, 8.0);
    }
}

#[cfg(test)]
mod record_keeping_should {
    use super::Pop;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::Desire;
    use crate::game::pop_property::PopPRow;
    use crate::game::scalingfactor::ScalingFactor;

    fn desire(satisfaction: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 1,
            target: vec![],
            amount: 10.0,
            satisfaction,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay: 0.0,
        }
    }

    #[test]
    fn satisfaction_is_summed_and_the_day_flows_clear() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0));
        pop.desires[2].push(desire(6.0));
        pop.property.insert(
            1,
            PopPRow::new(7.0)
                .with_produced(4.0)
                .with_consumed(1.0)
                .with_spent(2.0)
                .with_lost(0.5)
                .with_fresh(3.0)
                .with_reserve(2.0)
                .with_used(1.0),
        );
        pop.record_keeping();
        assert_eq!(pop.records.satisfaction, 10.0);
        let row = pop.property[&1];
        assert_eq!(row.quantity, 7.0);
        assert_eq!(row.produced, 0.0);
        assert_eq!(row.consumed, 0.0);
        assert_eq!(row.spent, 0.0);
        assert_eq!(row.lost, 0.0);
        assert_eq!(row.fresh, 0.0);
        assert_eq!(row.reserved, 0.0);
        assert_eq!(row.used, 1.0);
    }

    #[test]
    fn sold_survives_until_the_next_market_day() {
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(4.0).with_sold(3.0).with_consumed(1.0));
        pop.record_keeping();
        assert_eq!(pop.property[&1].sold, 3.0);
        assert_eq!(pop.property[&1].consumed, 0.0);
        pop.clear_sold();
        assert_eq!(pop.property[&1].sold, 0.0);
    }

    #[test]
    fn a_pop_with_no_desires_is_fully_satisfied() {
        let mut pop = Pop::new(1);
        pop.record_keeping();
        assert!(pop.records.satisfaction.is_infinite());
    }
}

#[cfg(test)]
mod plan_votes_should {

    use super::{line_value, plan_votes, Pop, PopPRow};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::effects::DesireEffect;
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::job::JobLine;
    use crate::game::market::{Market, MarketGood};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::scalingfactor::ScalingFactor;

    /// # Craft
    ///
    /// One iteration takes 1 time and, when `input` is above 0, destroys that
    /// much of good 2. It makes `output` of good 1. At a price of 1 the profit
    /// per unit of time is `output - input`.
    fn craft(output: f64, input: f64) -> Process {
        let mut process = Process::new(1, "craft", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false));
        if input > 0.0 {
            process = process.with_input(ProcessInput::new(2, input, false, InputType::Destroyed, false));
        }
        process.with_output(ProcessOutput::new(1, output, false))
    }

    /// # Line
    ///
    /// A job line that finished `completed` iterations of process 1.
    ///
    /// The target is one iteration, so this line already has time.
    fn line(completed: f64) -> JobLine {
        let mut line = JobLine::new(1, Some(1.0), vec![]);
        line.completed = completed;
        line
    }

    /// # Held
    ///
    /// A pop whose good 1 row has this stock, use, and rot.
    ///
    /// `living` is the previous standard of living and the latest one. The
    /// change is the latest minus the previous. `None` leaves no samples.
    fn held(stock: f64, consumed: f64, lost: f64, living: Option<(f64, f64)>) -> Pop {
        let mut pop = Pop::new(1);
        if stock != 0.0 || consumed != 0.0 || lost != 0.0 {
            pop.property.insert(1, PopPRow::new(stock).with_consumed(consumed).with_lost(lost));
        }
        if let Some((earlier, later)) = living {
            pop.sol_samples.push_back(earlier);
            pop.sol_samples.push_back(later);
        }
        pop
    }

    /// # Market For
    ///
    /// A market where good 1 has this salability.
    fn market_for(salability: f64) -> Market {
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood::new().with_salability(salability));
        market
    }

    /// # Book
    ///
    /// A market where good 1 has this salability, sought, and volume.
    fn book(salability: f64, sought: f64, volume: f64) -> Market {
        let mut market = market_for(salability);
        let row = market.goods.get_mut(&1).unwrap();
        row.sought = sought;
        row.volume = volume;
        market
    }

    /// # Ask
    ///
    /// The planning direction for this pop, recipe, and finished iterations.
    ///
    /// `market` prices the goods and supplies salability. `None` uses the
    /// default salability. `bar` is the subsistence value an expansion has to
    /// beat. Returns +1, 0, or -1.
    fn ask(
        pop: &Pop, process: &Process, completed: f64, market: Option<&Market>, bar: f64,
    ) -> i32 {
        plan_votes(pop, process, &line(completed), market, &Factuals::new(), bar, None).direction
    }

    #[test]
    fn one_vote_holds() {
        let quiet = Pop::new(1);
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        // Nothing has been made, so luck, rot, and price stay quiet. Paper profit is the only yay.
        assert_eq!(ask(&quiet, &craft(4.0, 0.0), 0.0, Some(&band), 0.0), 0);
        // A paper loss is the only nay.
        assert_eq!(ask(&quiet, &craft(1.0, 2.0), 0.0, Some(&band), 0.0), 0);
        // A rise under one point stays quiet, so paper profit is still the only vote.
        let small = held(0.0, 0.0, 0.0, Some((5.0, 5.9)));
        assert_eq!(ask(&small, &craft(4.0, 0.0), 0.0, Some(&band), 0.0), 0);
        // A whole point either way is one vote on a break-even recipe, and one vote holds.
        let rose = held(0.0, 0.0, 0.0, Some((5.0, 6.0)));
        assert_eq!(ask(&rose, &craft(1.0, 1.0), 0.0, Some(&band), 0.0), 0);
        let fell = held(0.0, 0.0, 0.0, Some((6.0, 5.0)));
        assert_eq!(ask(&fell, &craft(1.0, 1.0), 0.0, Some(&band), 0.0), 0);
    }

    #[test]
    fn two_votes_move() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        // Profit and a whole point of living are two yays, and the recipe beats the bar.
        let rose = held(0.0, 0.0, 0.0, Some((5.0, 6.0)));
        assert_eq!(ask(&rose, &craft(4.0, 0.0), 0.0, Some(&band), 0.0), 1);
        // A paper loss and a whole point drop are two nays.
        let fell = held(0.0, 0.0, 0.0, Some((6.0, 5.0)));
        assert_eq!(ask(&fell, &craft(1.0, 2.0), 0.0, Some(&band), 0.0), -1);
        // The market is taking the good. Nothing has been made, so rot stays quiet.
        let hot = market_for(0.81);
        assert_eq!(ask(&Pop::new(1), &craft(4.0, 0.0), 0.0, Some(&hot), 0.0), 1);
        // A cold market joins a paper loss.
        let cold = market_for(0.39);
        assert_eq!(ask(&Pop::new(1), &craft(1.0, 2.0), 0.0, Some(&cold), 0.0), -1);
    }

    #[test]
    fn living_follows_the_earlier_mean() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        let even = craft(1.0, 1.0);
        // Each step is under a point. Today is still a point under the earlier mean.
        let mut slow = Pop::new(1);
        for sample in [6.0, 6.0, 5.5, 5.5, 4.6] {
            slow.sol_samples.push_back(sample);
        }
        let grind = plan_votes(&slow, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(grind.living, -1);
        // Two full points under the mean contracts a break-even line.
        let mut drop = Pop::new(1);
        for sample in [8.0, 8.0, 6.0] {
            drop.sol_samples.push_back(sample);
        }
        let deep = plan_votes(&drop, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(deep.living, -2);
        assert_eq!(deep.direction, -1);
        // A deeper drop does not vote past two.
        let mut crash = Pop::new(1);
        for sample in [8.0, 8.0, 4.0] {
            crash.sol_samples.push_back(sample);
        }
        let capped = plan_votes(&crash, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(capped.living, -2);
        // Two points above the mean is still one yay, so the line holds.
        let mut rise = Pop::new(1);
        for sample in [2.0, 2.0, 4.0] {
            rise.sol_samples.push_back(sample);
        }
        let up = plan_votes(&rise, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(up.living, 1);
        assert_eq!(up.direction, 0);
    }

    /// # Level Desire
    ///
    /// A desire of amount 5 with no satisfaction effects.
    fn level_desire(id: usize) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: id,
            priority: 0,
            target: vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)],
            amount: 5.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    #[test]
    fn living_under_basic_needs_adds_one_nay() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        let even = craft(1.0, 1.0);
        // Two basic desires and one common. Full basic needs record 2.
        let mut low = Pop::new(1);
        low.desires[0].push(level_desire(1));
        low.desires[0].push(level_desire(2));
        low.desires[1].push(level_desire(3));
        assert_eq!(low.basic_living_potential(), 2.0);
        // Flat, and this is the first short day. The trend is quiet, so living is the one nay.
        for sample in [1.0, 1.0, 1.0] {
            low.sol_samples.push_back(sample);
        }
        low.days_below_basic = 1;
        let flat = plan_votes(&low, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(flat.living, -1);
        assert_eq!(flat.direction, 0);
        // The same flat reading, three days short. The count is the nay.
        low.days_below_basic = 3;
        let longer = plan_votes(&low, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(longer.living, -3);
        assert_eq!(longer.direction, -1);
        // A rise that is still under full basic needs does not expand.
        let mut climbing = Pop::new(1);
        climbing.desires[0].push(level_desire(1));
        climbing.desires[0].push(level_desire(2));
        for sample in [0.5, 0.5, 1.5] {
            climbing.sol_samples.push_back(sample);
        }
        climbing.days_below_basic = 1;
        let rising = plan_votes(&climbing, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(rising.living, -1);
        assert_eq!(rising.direction, 0);
        // Today at full basic needs leaves the trend in charge. A stale count does not vote.
        let mut steady = Pop::new(1);
        steady.desires[0].push(level_desire(1));
        steady.desires[0].push(level_desire(2));
        for sample in [2.0, 2.0, 2.0] {
            steady.sol_samples.push_back(sample);
        }
        steady.days_below_basic = 4;
        let quiet = plan_votes(&steady, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(quiet.living, 0);
        // The drop is past the trend cap, and this is the first short day.
        let mut deep = Pop::new(1);
        deep.desires[0].push(level_desire(1));
        deep.desires[0].push(level_desire(2));
        for sample in [4.0, 4.0, 1.0] {
            deep.sol_samples.push_back(sample);
        }
        deep.days_below_basic = 1;
        let stacked = plan_votes(&deep, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(stacked.living, -3);
        assert_eq!(stacked.direction, -1);
        // A satisfaction bonus raises the basic line. The common desire does not.
        let mut bonus = level_desire(1);
        bonus.effect.push(DesireEffect::Satisfaction(2.0, true));
        let mut raised = Pop::new(1);
        raised.desires[0].push(bonus);
        raised.desires[1].push(level_desire(2));
        assert_eq!(raised.basic_living_potential(), 3.0);
        for sample in [2.0, 2.0, 2.0] {
            raised.sol_samples.push_back(sample);
        }
        raised.days_below_basic = 1;
        let short = plan_votes(&raised, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(short.living, -1);
    }

    #[test]
    fn basic_shortfall_grows_each_day_and_clears_when_met() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(level_desire(1));
        pop.desires[0].push(level_desire(2));
        // Nothing is satisfied, so today is under full basic needs.
        pop.record_sol();
        assert_eq!(pop.days_below_basic, 1);
        pop.record_sol();
        assert_eq!(pop.days_below_basic, 2);
        pop.record_sol();
        assert_eq!(pop.days_below_basic, 3);
        // Both basic desires are met. The count clears.
        pop.desires[0][0].satisfaction = 5.0;
        pop.desires[0][1].satisfaction = 5.0;
        pop.record_sol();
        assert_eq!(pop.days_below_basic, 0);
    }

    #[test]
    fn salability_outside_the_band_votes() {
        let pop = Pop::new(1);
        let even = craft(1.0, 1.0);
        // The edges of the band are silent. A break-even line with no run holds.
        let high_edge = market_for(0.8);
        assert_eq!(ask(&pop, &even, 0.0, Some(&high_edge), 0.0), 0);
        let low_edge = market_for(0.4);
        assert_eq!(ask(&pop, &even, 0.0, Some(&low_edge), 0.0), 0);
        // One step outside the band is a single vote, which still holds.
        let hot = market_for(0.81);
        assert_eq!(ask(&pop, &even, 0.0, Some(&hot), 0.0), 0);
        let cold = market_for(0.39);
        assert_eq!(ask(&pop, &even, 0.0, Some(&cold), 0.0), 0);
        // No market record uses the default. That default is a full share, so it joins profit.
        assert_eq!(ask(&pop, &craft(4.0, 0.0), 0.0, None, 0.0), 1);
    }

    #[test]
    fn unsatisfied_demand_votes() {
        let pop = Pop::new(1);
        let even = craft(1.0, 1.0);
        // Buyers wanted more than traded. On a break-even line that is the only vote, so it holds.
        let short = book(0.5, 5.0, 3.0);
        let votes = plan_votes(&pop, &even, &line(0.0), Some(&short), &Factuals::new(), 0.0, None);
        assert_eq!(votes.demand, 1);
        assert_eq!(votes.direction, 0);
        // The bids were filled, so demand nays. One nay still holds.
        let filled = book(0.5, 5.0, 5.0);
        let filled_votes = plan_votes(&pop, &even, &line(0.0), Some(&filled), &Factuals::new(), 0.0, None);
        assert_eq!(filled_votes.demand, -1);
        assert_eq!(filled_votes.direction, 0);
        // No bids stay quiet. Profit alone still holds.
        let quiet = book(0.5, 0.0, 0.0);
        let quiet_votes = plan_votes(
            &pop, &craft(4.0, 0.0), &line(0.0), Some(&quiet), &Factuals::new(), 0.0, None,
        );
        assert_eq!(quiet_votes.demand, 0);
        assert_eq!(quiet_votes.direction, 0);
        // Unsatisfied demand beside profit expands.
        assert_eq!(ask(&pop, &craft(4.0, 0.0), 0.0, Some(&short), 0.0), 1);
        // A filled book beside a paper loss contracts.
        assert_eq!(ask(&pop, &craft(1.0, 2.0), 0.0, Some(&filled), 0.0), -1);
    }

    #[test]
    fn a_glut_nays_even_when_bids_are_open() {
        let pop = Pop::new(1);
        let even = craft(1.0, 1.0);
        // Buyers still want more than traded, and the offer is many times the sale.
        let mut glut = book(0.5, 84.0, 11.0);
        glut.goods.get_mut(&1).unwrap().offered = 762.0;
        let votes = plan_votes(&pop, &even, &line(0.0), Some(&glut), &Factuals::new(), 0.0, None);
        assert_eq!(votes.demand, -1);
        // The offer sold through. The open bid is the only vote, so the line holds.
        let mut short = book(0.5, 15.0, 10.0);
        short.goods.get_mut(&1).unwrap().offered = 10.0;
        let open = plan_votes(&pop, &even, &line(0.0), Some(&short), &Factuals::new(), 0.0, None);
        assert_eq!(open.demand, 1);
        assert_eq!(open.direction, 0);
    }

    #[test]
    fn luck_follows_the_sellers_own_book() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        let process = craft(10.0, 0.0);
        // Sold the whole run, and the stock is within a few of those sales.
        let mut cleared = held(10.0, 0.0, 0.0, None);
        cleared.property.get_mut(&1).unwrap().sold = 10.0;
        let yay = plan_votes(&cleared, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(yay.luck, 1);
        // The same sales against a warehouse.
        let mut piled = held(100.0, 0.0, 0.0, None);
        piled.property.get_mut(&1).unwrap().sold = 10.0;
        let heavy = plan_votes(&piled, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(heavy.luck, -1);
        // Sold a small slice of the run.
        let mut slow = held(10.0, 0.0, 0.0, None);
        slow.property.get_mut(&1).unwrap().sold = 1.0;
        let thin = plan_votes(&slow, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(thin.luck, -1);
        // Half the run sold, and the stock is not a warehouse. The band stays quiet.
        let mut mid = held(5.0, 0.0, 0.0, None);
        mid.property.get_mut(&1).unwrap().sold = 5.0;
        let band_vote = plan_votes(&mid, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(band_vote.luck, 0);
        // Nothing sold, and the stock is only this run.
        let fresh = held(10.0, 0.0, 0.0, None);
        let quiet = plan_votes(&fresh, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(quiet.luck, 0);
        // Nothing sold, and the stock is older than this run.
        let older = held(30.0, 0.0, 0.0, None);
        let old = plan_votes(&older, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(old.luck, -1);
    }

    #[test]
    fn a_short_finish_nays_even_when_the_run_sold() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        let process = craft(10.0, 0.0);
        // Sold the one finished iteration. The ask was ten, so the line missed it.
        let mut pop = held(10.0, 0.0, 0.0, None);
        pop.property.get_mut(&1).unwrap().sold = 10.0;
        let mut short = line(1.0);
        short.attempted = 10.0;
        let missed = plan_votes(&pop, &process, &short, Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(missed.luck, -1);
        // The same sale, and the line finished the one iteration it was asked for.
        let mut met = line(1.0);
        met.attempted = 1.0;
        let yay = plan_votes(&pop, &process, &met, Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(yay.luck, 1);
        // Four fifths of the ask still leaves the sales check in charge.
        let mut near_ask = held(80.0, 0.0, 0.0, None);
        near_ask.property.get_mut(&1).unwrap().sold = 64.0;
        let mut almost = line(8.0);
        almost.attempted = 10.0;
        let stood = plan_votes(&near_ask, &process, &almost, Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(stood.luck, 1);
        // One iteration under that share nays, even though those units sold.
        let mut under = held(70.0, 0.0, 0.0, None);
        under.property.get_mut(&1).unwrap().sold = 70.0;
        let mut shy = line(7.0);
        shy.attempted = 10.0;
        let nays = plan_votes(&under, &process, &shy, Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(nays.luck, -1);
        // The other yays would expand. A short finish keeps the target.
        let mut rising = held(10.0, 0.0, 0.0, Some((5.0, 6.0)));
        rising.property.get_mut(&1).unwrap().sold = 10.0;
        let mut missed_run = line(1.0);
        missed_run.attempted = 10.0;
        let held_back = plan_votes(
            &rising, &process, &missed_run, Some(&market_for(0.81)), &Factuals::new(), 0.0, None,
        );
        assert_eq!(held_back.luck, -1);
        assert!(held_back.tally > 1);
        assert_eq!(held_back.direction, 0);
        // The same miss on a losing line still contracts.
        let mut losing = held(1.0, 0.0, 0.0, Some((6.0, 5.0)));
        losing.property.get_mut(&1).unwrap().sold = 1.0;
        let mut lost = line(1.0);
        lost.attempted = 10.0;
        let down = plan_votes(
            &losing, &craft(1.0, 2.0), &lost, Some(&market_for(0.39)), &Factuals::new(), 0.0, None,
        );
        assert_eq!(down.luck, -1);
        assert_eq!(down.direction, -1);
    }

    #[test]
    fn a_short_run_does_not_vote_on_luck() {
        let idle = Pop::new(1);
        // Salability of one half is the share these runs are measured against.
        let band = market_for(0.5);
        // Nothing sold, and the stock is empty, so luck stays quiet. The output is still worth
        // its price, so durability yays beside profit and the line expands.
        assert_eq!(ask(&idle, &craft(10.0, 0.0), 1.0, Some(&band), 0.0), 1);
        // The whole run was used and then rotted. Durability and decay stay quiet, so profit
        // alone holds.
        let lucky = held(0.0, 10.0, 10.0, None);
        assert_eq!(ask(&lucky, &craft(10.0, 0.0), 1.0, Some(&band), 0.0), 0);
        // No iterations finished. A pile is not a sale, and profit alone holds.
        let piled = held(100.0, 0.0, 0.0, None);
        assert_eq!(ask(&piled, &craft(10.0, 0.0), 0.0, Some(&band), 0.0), 0);
    }

    #[test]
    fn decay_and_price_vote_on_sign() {
        // Salability of one half keeps that vote quiet.
        let band = market_for(0.5);
        // The output good was used and nothing rotted. No iterations finished, so durability
        // stays quiet. That use yays beside profit, and the line expands.
        let used = held(0.0, 5.0, 0.0, None);
        assert_eq!(ask(&used, &craft(4.0, 0.0), 0.0, Some(&band), 0.0), 1);
        // Break-even, and rot equal to the run. Durability is even. The input plus the rot
        // still exceed that use, so decay is the only nay and the line holds.
        let short = held(0.0, 5.0, 10.0, None);
        assert_eq!(ask(&short, &craft(10.0, 10.0), 1.0, Some(&band), 0.0), 0);
        // The same run, with use covering the input and the rot. Decay is the only yay and holds.
        let covered = held(0.0, 21.0, 10.0, None);
        assert_eq!(ask(&covered, &craft(10.0, 10.0), 1.0, Some(&band), 0.0), 0);
        // The pile lost more than the run made. Decay and durability nay, and profit holds
        // them to a tally of one, so the line holds.
        let rotted = held(0.0, 0.0, 15.0, None);
        assert_eq!(ask(&rotted, &craft(10.0, 0.0), 1.0, Some(&band), 0.0), 0);
        // No earlier price is stored, so a price move is 0. A pile with no run and no rot,
        // on a break-even recipe, does not vote.
        let stock = held(100.0, 0.0, 0.0, None);
        assert_eq!(ask(&stock, &craft(1.0, 1.0), 0.0, Some(&band), 0.0), 0);
    }

    #[test]
    fn expansion_must_beat_subsistence() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        // Two yays would expand, but the recipe does not beat subsistence per unit of time.
        let rose = held(0.0, 0.0, 0.0, Some((5.0, 6.0)));
        assert_eq!(ask(&rose, &craft(4.0, 0.0), 0.0, Some(&band), 1000.0), 0);
        // A contraction does not have to beat that bar.
        let fell = held(0.0, 0.0, 0.0, Some((6.0, 5.0)));
        assert_eq!(ask(&fell, &craft(1.0, 2.0), 0.0, Some(&band), 1000.0), -1);
    }

    #[test]
    fn an_idle_share_adds_expand_weight() {
        let loss = craft(1.0, 2.0);
        let idle = JobLine::new(1, Some(0.0), vec![]);
        let hot = market_for(1.0);
        // Both shares are 0. The idle votes add three, and a full salability share joins
        // them, so a paper loss still expands. Subsistence does not take that expansion back.
        assert_eq!(
            plan_votes(&Pop::new(1), &loss, &idle, Some(&hot), &Factuals::new(), 1000.0, None).direction,
            1,
        );
        // Salability inside the band is silent. The loss is one nay and both idle shares
        // add three, so the line expands.
        let band = market_for(0.5);
        assert_eq!(
            plan_votes(&Pop::new(1), &loss, &idle, Some(&band), &Factuals::new(), 0.0, None).direction,
            1,
        );
        // Labor already has time, so the idle craft adds one vote. With a full share that holds.
        let mut labor = Process::new(2, "labor", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(5, 1.0, false));
        labor.process_tags.push(ProcessTag::Labor);
        let mut factuals = Factuals::new();
        factuals.processes.insert(2, labor);
        let mut pop = Pop::new(1);
        pop.job.lines[1] = JobLine::new(2, Some(1.0), vec![]);
        assert_eq!(plan_votes(&pop, &loss, &idle, Some(&hot), &factuals, 0.0, None).direction, 0);
    }

    #[test]
    fn the_votes_name_each_check() {
        let loss = craft(1.0, 2.0);
        let idle = JobLine::new(1, Some(0.0), vec![]);
        let hot = market_for(1.0);
        // A paper loss, a full share, and both shares idle. Luck, rot, price, and living stay quiet.
        let votes = plan_votes(&Pop::new(1), &loss, &idle, Some(&hot), &Factuals::new(), 1000.0, None);
        assert_eq!(votes.profit, -1);
        assert_eq!(votes.salability, 1);
        assert_eq!(votes.demand, 0);
        assert_eq!(votes.luck, 0);
        assert_eq!(votes.decay, 0);
        assert_eq!(votes.durability, 0);
        assert_eq!(votes.living, 0);
        assert_eq!(votes.idle, 3);
        assert_eq!(votes.tally, 3);
        assert_eq!(votes.direction, 1);
        assert!(!votes.barred);
        // Two yays would expand, and the recipe does not beat the bar.
        let rose = held(0.0, 0.0, 0.0, Some((5.0, 6.0)));
        let blocked = plan_votes(
            &rose, &craft(4.0, 0.0), &line(0.0), Some(&market_for(0.5)), &Factuals::new(), 1000.0, None,
        );
        assert_eq!(blocked.profit, 1);
        assert_eq!(blocked.living, 1);
        assert_eq!(blocked.idle, 0);
        assert_eq!(blocked.tally, 2);
        assert_eq!(blocked.direction, 0);
        assert!(blocked.barred);
        // The pay the line can expect, not the recipe, meets the bar.
        let paid = plan_votes(
            &rose, &craft(4.0, 0.0), &line(0.0), Some(&market_for(0.5)), &Factuals::new(), 1000.0, Some(1500.0),
        );
        assert_eq!(paid.direction, 1);
        assert!(!paid.barred);
        let unpaid = plan_votes(
            &rose, &craft(4.0, 0.0), &line(0.0), Some(&market_for(0.5)), &Factuals::new(), 0.0, Some(0.0),
        );
        assert_eq!(unpaid.direction, 0);
        assert!(unpaid.barred);
    }

    #[test]
    fn a_step_makes_what_the_line_has_been_making() {
        // A run of 4 hours makes 3 units. A 2-hour step makes 1.5 by the recipe.
        assert_eq!(super::step_units(2.0, 4.0, 3.0, None), 1.5);
        // A line making 2.25 units an hour with its skill makes 4.5 a step.
        assert_eq!(super::step_units(2.0, 4.0, 3.0, Some(2.25)), 4.5);
        assert_eq!(super::step_units(2.0, 4.0, 3.0, Some(0.0)), 1.5);
        assert_eq!(super::step_units(2.0, 0.0, 3.0, Some(2.25)), 0.0);
    }

    #[test]
    fn the_largest_output_is_measured() {
        // Good 3 is listed first and time is largest, but good 1 is the largest non-time output.
        // Both outputs sit inside the band. The use sits on good 1, so decay yays beside profit.
        // Measuring either other good would leave decay quiet and the line would hold.
        let process = Process::new(1, "craft", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(3, 4.0, false))
            .with_output(ProcessOutput::new(TIME, 99.0, false))
            .with_output(ProcessOutput::new(1, 10.0, false));
        let used = held(0.0, 5.0, 0.0, None);
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood::new().with_salability(0.5));
        market.goods.insert(3, MarketGood::new().with_salability(0.5));
        assert_eq!(ask(&used, &process, 0.0, Some(&market), 0.0), 1);
    }

    #[test]
    fn line_value_is_the_profit_the_vote_uses() {
        let pop = Pop::new(1);
        // Prices are 1, and one iteration takes 1 time.
        let gain_process = craft(4.0, 1.0);
        let gain = line_value(&gain_process, None, &Factuals::new());
        assert_eq!(gain.output, 4.0);
        assert_eq!(gain.cost, 1.0);
        assert_eq!(gain.per_time, 3.0);
        assert_eq!(gain.margin_percent(), Some(300.0));
        let gain_votes = plan_votes(&pop, &gain_process, &line(0.0), None, &Factuals::new(), 0.0, None);
        assert_eq!(gain_votes.profit, 1);
        // A paper loss is a negative percentage, and the profit vote follows it.
        let loss_process = craft(1.0, 2.0);
        let loss = line_value(&loss_process, None, &Factuals::new());
        assert_eq!(loss.per_time, -1.0);
        assert_eq!(loss.margin_percent(), Some(-50.0));
        let loss_votes = plan_votes(&pop, &loss_process, &line(0.0), None, &Factuals::new(), 0.0, None);
        assert_eq!(loss_votes.profit, -1);
        // Time is the only input, so the percentage has no cost to stand on.
        let free = line_value(&craft(4.0, 0.0), None, &Factuals::new());
        assert_eq!(free.per_time, 4.0);
        assert_eq!(free.margin_percent(), None);
        // Labor is its output per unit of time. A destroyed input is not a cost.
        let mut labor = Process::new(2, "labor", 0)
            .with_input(ProcessInput::new(TIME, 2.0, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(2, 5.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(5, 4.0, false));
        labor.process_tags.push(ProcessTag::Labor);
        let wage = line_value(&labor, None, &Factuals::new());
        assert_eq!(wage.cost, 0.0);
        assert_eq!(wage.per_time, 2.0);
        assert_eq!(wage.margin_percent(), None);
    }

    #[test]
    fn leave_an_output_nobody_can_buy_out_of_line_value() {
        // Labor makes 4 labor and 1 skill in 2 time. The skill is
        // untradeable, so only the labor counts, though both price at 1.
        let mut labor = Process::new(2, "labor", 0)
            .with_input(ProcessInput::new(TIME, 2.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(5, 4.0, false))
            .with_output(ProcessOutput::new(6, 1.0, false));
        labor.process_tags.push(ProcessTag::Labor);
        assert_eq!(line_value(&labor, None, &Factuals::new()).per_time, 2.5);
        let mut factuals = Factuals::new();
        let skill = Good {
            id: 6,
            name: "skill".to_string(),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 0.0,
            volume: 0.0,
            tags: [GoodTag::Untradeable].into_iter().collect::<crate::game::util::HashSet<_>>(),
            categories: vec![],
            storage: Default::default(),
        };
        factuals.goods.insert(6, skill);
        let value = line_value(&labor, None, &factuals);
        assert_eq!(value.output, 4.0);
        assert_eq!(value.per_time, 2.0);
    }
}

#[cfg(test)]
mod planning_should {
    use crate::game::util::{HashMap, HashSet};

    use super::{Pop, PopPRow};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::job::JobLine;
    use crate::game::market::{Market, MarketGood};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn good(id: usize, decay: f64) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: decay,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 0.0,
            tags: Default::default(),
            categories: vec![],
            storage: Default::default(),
        }
    }

    /// Steps of 2.5% of the grant, so one step of a grant of 10 is 0.25.
    fn world(goods: &[(usize, f64)]) -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.labor.time_per_labor = 10.0;
        factuals.config.pop.plan_step_share = 0.025;
        for &(id, decay) in goods {
            factuals.goods.insert(id, good(id, decay));
        }
        factuals
    }

    fn worker() -> Pop {
        let mut pop = Pop::new(1);
        let home = &mut pop.demographics.household;
        home.count = 1.0;
        home.adult = 1.0;
        home.elder = 0.0;
        home.child = 0.0;
        home.adult_labor = 1.0;
        pop
    }

    fn desire(amount: f64, good_id: usize) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(good_id, DesireTargetType::Consume, 1.0)],
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn input(good_id: usize, amount: f64) -> ProcessInput {
        ProcessInput::new(good_id, amount, false, InputType::Destroyed, false)
    }

    fn process(id: usize, inputs: Vec<ProcessInput>, output: usize, amount: f64) -> Process {
        let mut process = Process::new(id, format!("p{id}"), 0);
        for row in inputs {
            process = process.with_input(row);
        }
        process.with_output(ProcessOutput::new(output, amount, false))
    }

    /// # Band
    ///
    /// A market where each listed good has salability inside the quiet band.
    fn band(goods: &[usize]) -> Market {
        let mut market = Market::new(1);
        for &good in goods {
            market.goods.insert(good, MarketGood::new().with_salability(0.5));
        }
        market
    }

    /// A worker on two time-only lines: process 10 makes one of good 2 a
    /// unit of time and process 11 one of good 3. Good 3 sells for more.
    fn two_lines() -> (Pop, Factuals, Market) {
        let mut factuals = world(&[(TIME, 1.0), (2, 1.0), (3, 1.0)]);
        for (id, output) in [(10, 2), (11, 3)] {
            factuals.processes.insert(id, process(id, vec![ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false)], output, 1.0));
        }
        let mut market = band(&[2, 3]);
        market.set_amv(2, 0.2);
        market.set_amv(3, 0.5);
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(10, Some(1.0), vec![]);
        pop.job.lines[1] = JobLine::new(11, Some(1.0), vec![]);
        (pop, factuals, market)
    }

    #[test]
    fn price_time_at_the_best_other_use_leaving_out_the_priced_line() {
        let (pop, factuals, market) = two_lines();
        let first = pop.line_per_time(0, factuals.get_process(10).unwrap(), &factuals, Some(&market));
        let second = pop.line_per_time(1, factuals.get_process(11).unwrap(), &factuals, Some(&market));
        assert!(second > first && first > 0.0, "{first} {second}");
        let floor = pop.best_option_next_hour(&factuals, Some(&market)).max(0.0);
        // Pricing line 0 reads line 1, and pricing line 1 reads line 0.
        near(pop.time_price(Some(0), &factuals, Some(&market)), second.max(floor));
        near(pop.time_price(Some(1), &factuals, Some(&market)), first.max(floor));
        // With no line left out the best line sets it.
        near(pop.time_price(None, &factuals, Some(&market)), second.max(floor));
    }

    #[test]
    fn value_the_next_leisure_step_lower_the_more_leisure_there_is() {
        let factuals = world(&[]);
        let mut pop = worker();
        // No passive revenue: leisure is worth nothing.
        assert_eq!(pop.leisure_step_value(&factuals), 0.0);
        // 0.05 an hour of a grant of 10 is 0.5 a day of revenue.
        pop.records.leisure_rate = 0.05;
        pop.subsistence_rate = 0.5;
        near(pop.leisure_time(&factuals), 5.0);
        near(pop.leisure_step_value(&factuals), 0.5 / 5.0);
        let busy = pop.leisure_step_value(&factuals);
        pop.subsistence_rate = 0.2;
        near(pop.leisure_step_value(&factuals), 0.5 / 8.0);
        assert!(pop.leisure_step_value(&factuals) < busy);
        // No leisure left prices the next step against one plan step, 0.25.
        pop.subsistence_rate = 1.0;
        near(pop.leisure_time(&factuals), 0.25);
        near(pop.leisure_step_value(&factuals), 0.5 / 0.25);
        // The leisure value is a floor on the time price.
        assert!(pop.time_price(None, &factuals, None) >= 0.5 / 0.25 - 1e-9);
    }

    #[test]
    fn idle_time_goes_to_subsistence() {
        let mut pop = worker();
        pop.planning(&world(&[]), None);
        // Each hold rises to the cushion. The other 9.5 of the grant is subsistence.
        near(pop.held_desire_time, 0.25);
        near(pop.held_transport_time, 0.25);
        near(pop.subsistence_rate, 0.95);
        assert_eq!(pop.job.lines[0].target, Some(0.0));
        assert_eq!(pop.job.lines[1].target, Some(0.0));
    }

    #[test]
    fn consumed_time_is_held_after_record_keeping() {
        let mut empty = worker();
        empty.record_keeping();
        assert_eq!(empty.time_consumed, 0.0);

        let mut pop = worker();
        pop.property.insert(TIME, PopPRow::new(10.0).with_consumed(4.0));
        pop.record_keeping();
        assert_eq!(pop.time_consumed, 4.0);
        assert_eq!(pop.property[&TIME].consumed, 0.0);
        pop.planning(&world(&[]), None);
        near(pop.held_desire_time, 4.25);
        near(pop.held_transport_time, 0.25);
        near(pop.subsistence_rate, 0.55);
    }

    #[test]
    fn haul_steps_down_when_less_time_was_spent() {
        let mut pop = worker();
        pop.transport_spent = 3.5;
        pop.planning(&world(&[]), None);
        near(pop.held_transport_time, 3.75);
        near(pop.held_desire_time, 0.25);
        near(pop.subsistence_rate, 0.6);

        pop.transport_spent = 0.0;
        pop.planning(&world(&[]), None);
        near(pop.held_transport_time, 3.5);
        near(pop.subsistence_rate, 0.625);
    }

    #[test]
    fn purchased_transport_replaces_time_spent() {
        let mut pop = worker();
        pop.transport_spent = 2.0;
        pop.transport_purchased = 2.0;
        pop.planning(&world(&[]), None);
        near(pop.held_transport_time, 0.25);
        near(pop.subsistence_rate, 0.95);
    }

    #[test]
    fn a_held_line_stays_on_the_step() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        // 0.26 sits just past one step. A hold returns it to the step.
        pop.job.lines[0] = JobLine::new(1, Some(0.26), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let market = band(&[1]);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 0.25);
        near(pop.subsistence_rate, 0.925);
    }

    #[test]
    fn a_profitable_craft_holds_on_one_vote() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![9]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let market = band(&[1]);
        pop.planning(&factuals, Some(&market));
        assert_eq!(pop.job.lines[0].target, Some(1.0));
        assert_eq!(pop.job.lines[0].inputs, vec![9]);
    }

    #[test]
    fn living_and_profit_step_a_craft_up() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(0.0), vec![]);
        pop.sol_samples.push_back(5.0);
        pop.sol_samples.push_back(6.0);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        // Unmet bids, so the step is not blocked as thin.
        let mut market = band(&[1]);
        market.goods.get_mut(&1).unwrap().sought = 10.0;
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 0.25);
        assert_eq!(pop.line_votes[0].direction, 1);
    }

    #[test]
    fn size_a_step_to_sales_and_unmet_bids() {
        // Each step makes 2 units. Selling 4 with 6 more sought than traded,
        // and all the volume ours, aims at 10 units, 5 steps. A line on 2
        // steps has a gap of 3 and closes a quarter of it, so it grows 1.
        let row = MarketGood { sought: 10.0, volume: 4.0, ..MarketGood::new() };
        assert_eq!(super::sized_steps(2, 1, 2.0, 4.0, Some(&row), 5), 1);
        // Half the volume is ours, so half the unmet bids: 4 + 3 = 7 units,
        // 4 steps. Gap of 2 closes to 1.
        let row = MarketGood { sought: 14.0, volume: 8.0, ..MarketGood::new() };
        assert_eq!(super::sized_steps(2, 1, 2.0, 4.0, Some(&row), 5), 1);
        // Shrinking aims at the 4 units sold, 2 steps. A 7-step gap closes
        // a quarter, which is 1. A 2-step gap closes to 1.
        assert_eq!(super::sized_steps(9, -1, 2.0, 4.0, Some(&row), 5), 1);
        assert_eq!(super::sized_steps(4, -1, 2.0, 4.0, Some(&row), 5), 1);
        // An aim already met moves nothing. A hold or no market moves one.
        assert_eq!(super::sized_steps(9, 1, 2.0, 4.0, Some(&row), 5), 0);
        assert_eq!(super::sized_steps(2, 0, 2.0, 4.0, Some(&row), 5), 1);
        assert_eq!(super::sized_steps(2, 1, 2.0, 4.0, None, 5), 1);
        // A line growing from no steps takes one.
        assert_eq!(super::sized_steps(0, 1, 2.0, 4.0, Some(&row), 5), 1);
    }

    #[test]
    fn a_negative_direction_steps_down() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[0].completed = 1.0;
        pop.line_made[0] = 4.0;
        // The finished run rotted, so decay nays with the cold market and the living drop.
        // It sold none, so it closes a quarter of the 16-step gap to its
        // sales, four of 0.25.
        pop.property.insert(1, PopPRow::new(0.0).with_lost(4.0));
        pop.sol_samples.push_back(6.0);
        pop.sol_samples.push_back(5.0);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (2, 0.0)]);
        factuals.processes.insert(
            1,
            process(1, vec![input(TIME, 1.0), input(2, 1.0)], 1, 4.0),
        );
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood::new().with_salability(0.2));
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 3.0);
        assert_eq!(pop.line_votes[0].direction, -1);
    }

    #[test]
    fn a_craft_under_the_subsistence_bar_stays_off() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 0.5));
        // The line already has time. Profit and a full share would expand, and subsistence keeps it.
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood::new().with_salability(1.0));
        pop.planning(&factuals, Some(&market));
        assert_eq!(pop.job.lines[0].target, Some(1.0));
    }

    #[test]
    fn an_idle_craft_takes_one_step() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(0.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (2, 0.0)]);
        factuals.processes.insert(
            1,
            process(1, vec![input(TIME, 1.0), input(2, 2.0)], 1, 1.0),
        );
        // Unmet bids, so the step is not blocked as thin.
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood { sought: 10.0, ..MarketGood::new().with_salability(1.0) });
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 0.25);
    }

    #[test]
    fn split_for_the_best_paying_labor_that_has_traded_long_enough() {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0), (6, 0.0), (7, 0.0)]);
        factuals.config.pop.labor_trade_days = 3;
        factuals.config.pop.labor_trade_min_days = 3;
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        // Labor 2 pays 6 an hour and labor 3 pays 5. Labor 4 pays 9, but its
        // good has traded only 2 days in a row.
        for (id, good, amount) in [(2, 5, 6.0), (3, 6, 5.0), (4, 7, 9.0)] {
            let mut labor = process(id, vec![input(TIME, 1.0)], good, amount);
            labor.process_tags.push(ProcessTag::Labor);
            factuals.processes.insert(id, labor);
        }
        let mut market = band(&[1, 5, 6, 7]);
        for (good, days) in [(5, 3), (6, 3), (7, 2)] {
            let row = market.goods.get_mut(&good).unwrap();
            row.trade_days = days;
            row.salability = 1.0;
        }
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        // Labor 2 pays more, but 3 is close enough to be drawn.
        let pick = pop.labor_to_split_for(&factuals, &market, &HashSet::default());
        assert!(pick == Some(2) || pick == Some(3), "{pick:?}");
        // A pop with a labor line may take another labor that pays more than its own, and never its own.
        let mut labored = pop.clone();
        labored.job.lines[1] = JobLine::new(3, Some(1.0), vec![]);
        assert_eq!(labored.labor_to_split_for(&factuals, &market, &HashSet::default()), Some(2));
        labored.job.lines[1] = JobLine::new(2, Some(1.0), vec![]);
        assert_eq!(labored.labor_to_split_for(&factuals, &market, &HashSet::default()), None);
        // Labor 2 selling a third of what is offered pays 2, under labor 3.
        market.goods.get_mut(&5).unwrap().salability = 1.0 / 3.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), Some(3));
        market.goods.get_mut(&5).unwrap().salability = 1.0;
        // Labor under the craft is not worth leaving for.
        factuals.processes.get_mut(&1).unwrap().outputs[0].amount = 7.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), None);
        // A full labor is skipped for the next best.
        factuals.processes.get_mut(&1).unwrap().outputs[0].amount = 4.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &[2].into_iter().collect::<crate::game::util::HashSet<_>>()), Some(3));
        // Nor is labor whose good has not traded long enough.
        factuals.config.pop.labor_trade_min_days = 4;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), None);
        // Labor 4 pays more than twice the craft's 4, so it needs 3 times
        // (4 / 9) squared, rounded up, one day. Its 2 days are enough.
        factuals.config.pop.labor_trade_min_days = 1;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), Some(4));
    }

    #[test]
    fn split_for_a_craft_the_pop_does_not_run_once_its_good_has_stayed_short() {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0), (6, 0.0)]);
        factuals.config.pop.labor_trade_days = 3;
        factuals.config.pop.labor_trade_min_days = 3;
        // The pop's craft 1 pays 4 an hour. Craft 2 pays 6 an hour, and craft 3
        // pays 6 but is industrial, so no pop may run it. Craft 4 pays 6 and
        // costs an input, which leaves it 3. Subsistence 5 is never a craft.
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        factuals.processes.insert(2, process(2, vec![input(TIME, 1.0)], 5, 6.0));
        let mut industrial = process(3, vec![input(TIME, 1.0)], 6, 6.0);
        industrial.process_tags.push(ProcessTag::Industrial);
        factuals.processes.insert(3, industrial);
        let costly = process(4, vec![input(TIME, 1.0), input(1, 3.0)], 6, 6.0);
        factuals.processes.insert(4, costly);
        let mut subsistence = process(5, vec![input(TIME, 1.0)], 6, 9.0);
        subsistence.process_tags.push(ProcessTag::Subsistence);
        factuals.processes.insert(5, subsistence);
        let mut market = band(&[1, 5, 6]);
        for good in [1, 5, 6] {
            let row = market.goods.get_mut(&good).unwrap();
            row.salability = 1.0;
        }
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        // Nothing has traded or been short, so no craft has a price to trust.
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), None);
        // Good 5 has no maker, so it cannot trade, but it has a shortage
        // pressure of three short days.
        market.goods.get_mut(&5).unwrap().shortage_pressure = 3.0 * factuals.config.market.pressure_day_share;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), Some(2));
        // Good 6 is made by an industrial process and a subsistence one, never a craft.
        market.goods.get_mut(&6).unwrap().trade_days = 30;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), Some(2));
        // The craft the pop already runs is not a choice, and a full one is passed over.
        pop.job.lines[0] = JobLine::new(2, Some(1.0), vec![]);
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), None);
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &[2].into_iter().collect::<crate::game::util::HashSet<_>>()), None);
        // A craft that pays no more than the pop's own is not worth leaving for.
        factuals.processes.get_mut(&2).unwrap().outputs[0].amount = 4.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), None);
    }

    #[test]
    fn pass_over_a_craft_whose_materials_nobody_offers() {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.config.pop.labor_trade_days = 3;
        factuals.config.pop.labor_trade_min_days = 3;
        // The pop's craft 1 pays 4. Craft 2 pays 8 less a unit of good 1, 7 an hour.
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        factuals.processes.insert(2, process(2, vec![input(TIME, 1.0), input(1, 1.0)], 5, 8.0));
        let mut market = band(&[1, 5]);
        market.goods.get_mut(&5).unwrap().short_days = 3;
        market.goods.get_mut(&5).unwrap().salability = 1.0;
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), None);
        market.goods.get_mut(&1).unwrap().offered = 1.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::default()), Some(2));
    }

    #[test]
    fn weigh_a_craft_at_what_it_sold_unless_its_good_is_short() {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        let craft = process(1, vec![input(TIME, 1.0)], 1, 4.0);
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 6.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(1, craft.clone());
        let mut market = band(&[1, 5]);
        let mut pop = worker();
        let full = super::line_value(&craft, Some(&market), &factuals);
        // With no sales yet the craft counts all its output.
        near(pop.line_per_time(0, &craft, &factuals, Some(&market)), full.per_time);
        // Selling half of it counts half the output against the whole cost.
        pop.sell_through[0] = Some(0.5);
        let time = craft.required_time();
        near(pop.line_per_time(0, &craft, &factuals, Some(&market)), (full.output * 0.5 - full.cost) / time);
        // Labor selling half of what it offers is worth half its output.
        let wage = super::line_value(&labor, Some(&market), &factuals);
        pop.sell_through[1] = Some(0.5);
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), wage.per_time * 0.5);
        // Selling 4.5 an hour, more than its recipe's half, it is worth that at its price.
        pop.sold_per_time[1] = Some(4.5);
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), 4.5 * market.price(5));
        // Runs drawing a skill have made 18 an hour, so selling 4.5 of them
        // is a quarter, under the half its sell-through gives: 9 an hour.
        pop.made_per_time[1] = Some(18.0);
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), 9.0 * market.price(5));
        // Selling never counts for more than the runs made.
        pop.sold_per_time[1] = Some(30.0);
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), 18.0 * market.price(5));
        pop.made_per_time[1] = None;
        pop.sold_per_time[1] = Some(4.5);
        // A short labor good would sell, so all of it counts.
        market.goods.get_mut(&5).unwrap().short_days = 1;
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), wage.per_time);
        // A short good would sell, so all of it counts.
        market.goods.get_mut(&1).unwrap().short_days = 1;
        near(pop.line_per_time(0, &craft, &factuals, Some(&market)), full.per_time);
    }

    #[test]
    fn take_the_households_share_of_skill_and_money_into_a_split() {
        let mut pop = worker();
        pop.demographics.household.count = 10.0;
        pop.property.insert(5, PopPRow::new(100.0));
        pop.property.insert(9, PopPRow::new(10.0));
        pop.property.insert(1, PopPRow::new(50.0));
        let new = pop.split_off(2, 2.0, &[5], &[9]);
        near(new.holding(5), 20.0);
        near(new.holding(9), 2.0);
        near(new.holding(1), 0.0);
        near(pop.holding(5), 80.0);
        near(pop.holding(9), 8.0);
        near(pop.holding(1), 50.0);
    }

    #[test]
    fn split_half_keeps_every_total() {
        // Ten and a half households, coin in stock and savings, a skill and
        // a stock good: each half takes half of each, and the totals stay.
        let mut pop = worker();
        pop.demographics.household.count = 10.5;
        pop.property.insert(5, PopPRow::new(101.0));
        pop.savings.insert(5, 7.0);
        pop.property.insert(9, PopPRow::new(0.03));
        pop.property.insert(1, PopPRow::new(3.0));
        let new = pop.split_half(2);
        near(new.demographics.household.count, 5.25);
        near(pop.demographics.household.count, 5.25);
        for (good, total) in [(5, 108.0), (9, 0.03), (1, 3.0)] {
            near(new.holding(good), 0.5 * total);
            near(pop.holding(good) + new.holding(good), total);
        }
        assert_eq!(new.id, 2);
    }

    #[test]
    fn split_half_leaves_one_household_of_two() {
        let mut pop = worker();
        pop.demographics.household.count = 2.0;
        let new = pop.split_half(2);
        near(pop.demographics.household.count, 1.0);
        near(new.demographics.household.count, 1.0);
    }

    #[test]
    fn an_even_tally_holds_both_lines() {
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        // Both lines earn 4 an hour, so neither gives the other a step.
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 4.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let market = band(&[1, 5]);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 4.0);
        near(pop.job.lines[1].target.unwrap(), 4.0);
        near(pop.subsistence_rate, 0.15);
    }

    #[test]
    fn a_line_far_behind_in_profit_gives_a_step_to_the_better_line() {
        // The craft earns 4 an hour and labor 1, under half of it. Labor
        // steps down one step and the craft steps up one.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 1.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let market = band(&[1, 5]);
        let mut held = pop.clone();
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 4.25);
        near(pop.job.lines[1].target.unwrap(), 3.75);

        // A held better line takes nothing, and the worse one keeps its time.
        held.craft_held[0] = true;
        held.planning(&factuals, Some(&market));
        near(held.job.lines[0].target.unwrap(), 4.0);
        near(held.job.lines[1].target.unwrap(), 4.0);

        // A switch share of 0 never switches.
        let mut off = worker();
        off.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        off.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        factuals.config.pop.switch_share = 0.0;
        off.planning(&factuals, Some(&market));
        near(off.job.lines[0].target.unwrap(), 4.0);
        near(off.job.lines[1].target.unwrap(), 4.0);
    }

    #[test]
    fn a_line_paying_far_under_subsistence_gives_it_a_step() {
        // Labor pays a thousandth of a Duckat an hour, far under subsistence,
        // which makes 5 of good 1 from a quarter of a household-day.
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 1.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let mut subsist = process(3, vec![input(TIME, 0.25)], 1, 5.0);
        subsist.process_tags.push(ProcessTag::Subsistence);
        factuals.processes.insert(3, subsist);
        let mut market = band(&[1, 5]);
        market.amv.insert(1, 1.0);
        market.amv.insert(5, 0.001);
        let bar = pop.best_option_next_hour(&factuals, Some(&market));
        assert!(0.001 < factuals.config.pop.switch_share * bar, "bar {bar}");
        let mut short = pop.clone();
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[1].target.unwrap(), 3.75);

        // A short output keeps its time.
        market.goods.get_mut(&5).expect("labor row").short_days = 1;
        short.planning(&factuals, Some(&market));
        assert!(short.job.lines[1].target.unwrap() >= 4.0);
    }

    #[test]
    fn a_labor_line_that_does_not_sell_is_cut() {
        let mut pop = worker();
        // Sixteen steps of labor, and none of it sold over the window.
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        pop.job.lines[1].completed = 4.0;
        pop.line_made[1] = 4.0;
        pop.craft_window[1] = vec![(4.0, 0.0), (4.0, 0.0)];
        let mut factuals = world(&[(TIME, 0.0), (5, 1.0)]);
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 1.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let market = band(&[5]);
        pop.planning(&factuals, Some(&market));
        // Nothing sold, so the cut trims a quarter of the 16 steps, and labor
        // that does not sell works one step less: 11 of 0.25. The line is
        // held down.
        near(pop.job.lines[1].target.unwrap(), 2.75);
        assert!(pop.craft_held[1]);
        assert!(pop.craft_window[1].is_empty());
    }

    #[test]
    fn a_short_line_takes_a_step_from_a_line_paying_the_same() {
        // Both lines earn 2 an hour. The craft's good is short, so it is not
        // far behind and takes a step from labor.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 2.0));
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 2.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let mut market = band(&[1, 5]);
        let mut level = pop.clone();
        market.goods.get_mut(&1).unwrap().short_days = 1;
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 4.25);
        near(pop.job.lines[1].target.unwrap(), 3.75);

        // Without a shortage the equal lines hold.
        market.goods.get_mut(&1).unwrap().short_days = 0;
        level.planning(&factuals, Some(&market));
        near(level.job.lines[0].target.unwrap(), 4.0);
        near(level.job.lines[1].target.unwrap(), 4.0);
    }

    #[test]
    fn the_better_paid_short_line_takes_the_step() {
        // Both goods are short. Labor earns 3 an hour against the craft's 2,
        // so labor takes the step.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 2.0));
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 3.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let mut market = band(&[1, 5]);
        market.goods.get_mut(&1).unwrap().short_days = 1;
        market.goods.get_mut(&5).unwrap().short_days = 1;
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 3.75);
        near(pop.job.lines[1].target.unwrap(), 4.25);
    }

    #[test]
    fn a_short_line_keeps_its_last_step_through_a_cut() {
        // One step of craft sold a tenth of what it made over the window,
        // but buyers want more than is offered, so the step stays.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(0.25), vec![]);
        pop.job.lines[0].completed = 0.25;
        pop.line_made[0] = 1.0;
        pop.craft_window[0] = vec![(1.0, 0.1), (1.0, 0.1)];
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let mut market = band(&[1]);
        market.goods.get_mut(&1).unwrap().short_days = 1;
        let mut glut = pop.clone();
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[0].target.unwrap() >= 0.25 - 1e-9);

        // Without a shortage the cut takes the line to nothing.
        market.goods.get_mut(&1).unwrap().short_days = 0;
        glut.planning(&factuals, Some(&market));
        near(glut.job.lines[0].target.unwrap(), 0.0);
    }

    #[test]
    fn a_kept_labor_line_stays_at_one_household_through_a_cut() {
        // The glut of the test above cuts the line to nothing. A pop of 2
        // households that keeps the line holds one household's worth of its
        // grant: half its steps.
        let mut pop = worker();
        pop.demographics.household.count = 2.0;
        pop.job.lines[0] = JobLine::new(1, Some(0.25), vec![]);
        pop.job.lines[0].completed = 0.25;
        pop.line_made[0] = 1.0;
        pop.craft_window[0] = vec![(1.0, 0.1), (1.0, 0.1)];
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let mut market = band(&[1]);
        // Buyers have sought plenty of it, so the keeper floor is the whole
        // household.
        market.goods.get_mut(&1).unwrap().sought_avg = 1e6;
        let mut cut = pop.clone();
        cut.planning(&factuals, Some(&market));
        near(cut.job.lines[0].target.unwrap(), 0.0);
        pop.labor_keep = vec![1];
        let share = factuals.config.pop.plan_step_share;
        let step = share * pop.time_grant(&factuals);
        let floor = ((1.0 / share).round() / 2.0).ceil();
        assert_eq!(crate::game::pop::household_floor_steps(share, 2.0), floor as i32);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), floor * step);
        // A kept line already at nothing is raised to the floor.
        let mut idle = cut.clone();
        idle.labor_keep = vec![1];
        idle.planning(&factuals, Some(&market));
        near(idle.job.lines[0].target.unwrap(), floor * step);
        // With nobody seeking the labor the floor is a single step.
        market.goods.get_mut(&1).unwrap().sought_avg = 0.0;
        let mut quiet = cut.clone();
        quiet.labor_keep = vec![1];
        quiet.planning(&factuals, Some(&market));
        near(quiet.job.lines[0].target.unwrap(), step);
    }

    #[test]
    fn size_the_keeper_floor_to_the_sought_labor_under_one_household() {
        use crate::game::pop::keeper_floor_steps;
        // 2 units a step: 1.25 times 10 sought takes 7 steps (6.25).
        assert_eq!(keeper_floor_steps(50, 12.5, 2.0), 7);
        // Never over the household floor, never under one step.
        assert_eq!(keeper_floor_steps(5, 12.5, 2.0), 5);
        assert_eq!(keeper_floor_steps(50, 0.0, 2.0), 1);
        // A step that makes nothing keeps the household floor.
        assert_eq!(keeper_floor_steps(50, 12.5, 0.0), 50);
    }

    #[test]
    fn size_the_owner_floor_for_a_whole_unit_of_labor_a_firm_and_hold_it_to_the_grant() {
        // 0.075 units a step: one unit takes 14 steps, two units 27 (26.7).
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 0.75, None, 1.0, 1, 100), 14);
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 0.75, None, 2.0, 1, 100), 27);
        // A line that has been making twice the recipe needs half the steps.
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 0.75, Some(1.5), 1.0, 1, 100), 7);
        // Never over the grant's steps, never under the craft minimum.
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 0.75, None, 2.0, 1, 5), 5);
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 40.0, None, 1.0, 3, 100), 3);
        // A line that makes nothing a step gets the minimum.
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 0.0, 0.75, None, 1.0, 2, 100), 2);
    }

    #[test]
    fn hold_an_owner_s_line_of_its_firms_labor_at_a_whole_unit_through_a_cut() {
        // The cut of the keeper test takes a line to nothing, and a line at
        // nothing stays there. An owner's line for its firm's labor ends the
        // day at the steps that make one whole unit, the more with two firms.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(0.25), vec![]);
        pop.job.lines[0].completed = 0.25;
        // A quarter run made an eighth of a unit: half a unit an hour.
        pop.line_made[0] = 0.125;
        pop.craft_window[0] = vec![(1.0, 0.1), (1.0, 0.1)];
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 0.5));
        let market = band(&[1]);
        let mut cut = pop.clone();
        cut.planning(&factuals, Some(&market));
        near(cut.job.lines[0].target.unwrap(), 0.0);
        let share = factuals.config.pop.plan_step_share;
        let step = share * pop.time_grant(&factuals);
        let per_step = step * 0.5;
        let one = (1.0 / per_step - 1e-9).ceil();
        let mut own = pop.clone();
        own.owner_labor = vec![(1, 1)];
        own.planning(&factuals, Some(&market));
        near(own.job.lines[0].target.unwrap(), one * step);
        // A line already at nothing is raised to the floor.
        let mut idle = cut.clone();
        idle.owner_labor = vec![(1, 1)];
        idle.planning(&factuals, Some(&market));
        near(idle.job.lines[0].target.unwrap(), one * step);
        // Two firms need two units.
        let mut two = cut.clone();
        two.owner_labor = vec![(1, 2)];
        two.planning(&factuals, Some(&market));
        near(two.job.lines[0].target.unwrap(), (2.0 / per_step - 1e-9).ceil() * step);
        // A line the owner does not work for its firm is cut as before.
        let mut other = pop.clone();
        other.owner_labor = vec![(2, 1)];
        other.planning(&factuals, Some(&market));
        near(other.job.lines[0].target.unwrap(), 0.0);
    }

    /// An owner with one share of firm 1, one labor process that pays 0.5 for
    /// a unit of time, and leisure worth 1 a unit of the good, so that
    /// leisure takes half of any labor offered beyond the floor.
    fn leisure_owner() -> (Pop, Factuals, Market) {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        let mut labor = process(1, vec![input(TIME, 1.0)], 1, 0.5);
        labor.process_tags.push(crate::game::process::ProcessTag::Labor);
        factuals.processes.insert(1, labor);
        let mut market = band(&[1]);
        market.firms.insert(1);
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 1, 1.0);
        let mut pop = worker();
        pop.records.leisure_rate = 1.0;
        (pop, factuals, market)
    }

    fn post_labor(amount: f64) -> Vec<super::SellOffer> {
        vec![super::SellOffer { seller: crate::game::actor::Actor::Pop(1), good: 1, amount }]
    }

    #[test]
    fn leave_only_the_floor_of_the_labor_an_owner_works_for_its_firm_on_offer_whole() {
        // An owner that holds a share keeps back labor that leisure
        // out-pays. The floor units of the labor its own firm spends are left
        // whole and what it offers past them is held back as any other labor.
        let (mut pop, factuals, market) = leisure_owner();
        let price = market.price(1);
        let share = price / (price + pop.records.leisure_rate);
        assert!(share > 0.0 && share < 1.0, "{share}");
        let mut offers = post_labor(4.0);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, 4.0 * share);

        pop.owner_labor = vec![(1, 1)];
        let floor = super::buy_step(&market, &factuals, 1);
        assert!(floor > 0.0 && floor < 4.0, "{floor}");
        let mut offers = post_labor(4.0);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, floor + (4.0 - floor) * share);

        // Two firms need two floors, and an offer under the floor is whole.
        pop.owner_labor = vec![(1, 2)];
        let mut offers = post_labor(4.0);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, 2.0 * floor + (4.0 - 2.0 * floor) * share);
        let mut offers = post_labor(floor);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, floor);

        // No leisure holds nothing back.
        pop.records.leisure_rate = 0.0;
        let mut offers = post_labor(4.0);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, 4.0);
    }

    /// An owner on a labor line with a 10 hour grant, 4 steps of it past a
    /// floor of 1 unit. The line pays 0.5 an hour.
    fn owner_on_labor(leisure_rate: f64, owner_labor: bool) -> (Pop, Factuals, Market) {
        let (mut pop, factuals, market) = leisure_owner();
        pop.records.leisure_rate = leisure_rate;
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        if owner_labor {
            pop.owner_labor = vec![(1, 1)];
        }
        (pop, factuals, market)
    }

    #[test]
    fn cut_an_owner_s_labor_line_above_the_floor_when_leisure_pays_more() {
        // Leisure is worth far more an hour than the line, so the line steps
        // down a day. With no leisure the owner's line is left to grow.
        let (mut pop, factuals, market) = owner_on_labor(5.0, false);
        assert!(pop.time_price(Some(0), &factuals, Some(&market)) > 0.5);
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[0].target.unwrap() < 4.0 - 1e-9, "{:?}", pop.job.lines[0].target);

        let (mut pop, factuals, market) = owner_on_labor(0.0, false);
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[0].target.unwrap() >= 4.0 - 1e-9, "{:?}", pop.job.lines[0].target);
    }

    #[test]
    fn hold_the_floor_of_an_owner_s_labor_line_whatever_leisure_pays() {
        // The same line cut every day for a month stops at the floor, the
        // units the firm needs, and a pop with no floor keeps going under it.
        let (mut owner, factuals, market) = owner_on_labor(5.0, true);
        let (mut free, _, _) = owner_on_labor(5.0, false);
        for _ in 0..60 {
            owner.planning(&factuals, Some(&market));
            free.planning(&factuals, Some(&market));
        }
        let floor = owner.job.lines[0].target.unwrap();
        assert!(floor >= super::buy_step(&market, &factuals, 1) / 0.5 - 1e-9, "{floor}");
        assert!(free.job.lines[0].target.unwrap() < floor - 1e-9, "{:?} {floor}", free.job.lines[0].target);
    }

    #[test]
    fn leave_an_owner_s_leisure_out_of_the_ask_on_labor_for_its_own_firm() {
        // The same owner, with and without its firm needing this labor.
        let (owner, factuals, market) = owner_on_labor(5.0, true);
        let (free, _, _) = owner_on_labor(5.0, false);
        let leisure = owner.leisure_step_value(&factuals);
        assert!(leisure > 0.0);
        // Labor for no firm of its own asks at its full time price.
        near(free.ask_time_price(0, &factuals, Some(&market)), free.time_price(Some(0), &factuals, Some(&market)));
        // Labor for its own firm leaves the leisure step out.
        let ask = owner.ask_time_price(0, &factuals, Some(&market));
        assert!(ask < owner.time_price(Some(0), &factuals, Some(&market)) - 1e-9, "{ask}");
        near(owner.time_price(Some(0), &factuals, Some(&market)), leisure.max(ask));
    }

    #[test]
    fn cost_a_labor_unit_at_the_time_price_over_what_the_line_makes_an_hour() {
        let (mut pop, factuals, market) = owner_on_labor(5.0, false);
        let time = pop.ask_time_price(0, &factuals, Some(&market));
        assert!(time > 0.0);
        // No realized rate yet: a unit counts as one unit of time.
        near(pop.labor_yield(0), 1.0);
        near(pop.labor_unit_cost(0, &factuals, Some(&market)).unwrap(), time);
        // A line making 4 an hour costs a quarter of that a unit.
        pop.made_per_time[0] = Some(4.0);
        near(pop.labor_unit_cost(0, &factuals, Some(&market)).unwrap(), time / 4.0);
    }

    #[test]
    fn leave_a_non_owner_s_bar_at_subsistence_when_no_other_line_pays_more() {
        // A pop with no share has no leisure value, so its bar is what it
        // was before: the next step of subsistence, or a better other line.
        let (mut pop, factuals, market) = two_lines();
        pop.desires[0].push(desire(6.0, 2));
        let time_price = pop.time_price(Some(0), &factuals, Some(&market));
        let subsistence = pop.best_option_next_hour(&factuals, Some(&market));
        near(pop.leisure_step_value(&factuals), 0.0);
        let other = pop.line_per_time(1, factuals.get_process(11).unwrap(), &factuals, Some(&market));
        near(time_price, subsistence.max(other));
        // A held other line is no alternative for the planning bar.
        pop.craft_held[1] = true;
        near(pop.time_price_of(Some(0), true, true, &factuals, Some(&market)), subsistence);
    }

    #[test]
    fn a_household_s_worth_of_steps_is_the_grant_s_steps_over_the_count() {
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 50.0), 2);
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 30.0), 4);
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 1.0), 100);
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 0.5), 100);
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 500.0), 1);
    }

    #[test]
    fn a_line_that_makes_money_is_not_cut_for_unsold_coin() {
        // Sixteen steps of minting. The window sold half of what it made, and
        // today the pop sold no coin. Money is not sold, so today's coin
        // counts as sold, the window clears the sales share and the line
        // keeps its time.
        let mut pop = worker();
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        pop.job.lines[1].completed = 4.0;
        pop.line_made[1] = 4.0;
        pop.craft_window[1] = vec![(4.0, 2.0), (4.0, 2.0)];
        let mut factuals = world(&[(TIME, 0.0), (5, 1.0)]);
        factuals.goods.get_mut(&5).unwrap().tags.insert(GoodTag::Money);
        factuals.processes.insert(2, process(2, vec![input(TIME, 1.0)], 5, 1.0));
        let mut market = band(&[5]);
        let mut uncoined = pop.clone();
        market.currencies.push(5);
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[1].target.unwrap() >= 4.0);
        assert!(!pop.craft_held[1]);

        // A market that does not take the coin weighs it at its sales, and
        // the unsold half cuts the line.
        market.currencies.clear();
        uncoined.planning(&factuals, Some(&market));
        assert!(uncoined.job.lines[1].target.unwrap() < 4.0);
    }

    #[test]
    fn a_line_that_makes_money_grows_against_an_unwanted_coin_book() {
        // The coin book is all offers and no bids, since every pop holds
        // coin and none shops for it. A mint line that finished its runs and
        // beats subsistence still takes a step, because coin is always
        // taken. The same recipe for a good the market does not take as
        // money meets that book as a glut and holds.
        let mut pop = worker();
        pop.job.lines[1] = JobLine::new(2, Some(1.0), vec![]);
        pop.job.lines[1].completed = 1.0;
        pop.line_made[1] = 1.0;
        let mut factuals = world(&[(TIME, 0.0), (5, 1.0)]);
        factuals.goods.get_mut(&5).unwrap().tags.insert(GoodTag::Money);
        factuals.processes.insert(2, process(2, vec![input(TIME, 1.0)], 5, 1.0));
        let mut market = band(&[5]);
        market.goods.get_mut(&5).unwrap().offered = 50.0;
        let mut uncoined = pop.clone();
        market.currencies.push(5);
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[1].target.unwrap() > 1.0);
        assert_eq!(pop.line_votes[1].demand, 0);
        assert_eq!(pop.line_votes[1].salability, 0);

        market.currencies.clear();
        uncoined.planning(&factuals, Some(&market));
        near(uncoined.job.lines[1].target.unwrap(), 1.0);
    }

    #[test]
    fn holds_yield_so_a_craft_stays_on_its_step() {
        let mut pop = worker();
        pop.time_consumed = 9.0;
        pop.desires[0].push(desire(6.0, 1));
        // Four steps, and profit is the only vote, so the line holds.
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let market = band(&[1]);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 1.0);
        near(pop.held_desire_time + pop.held_transport_time, 9.0);
        near(pop.subsistence_rate, 0.0);
    }

    #[test]
    fn a_full_grant_does_not_take_a_partial_step() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        // The line already has every step. Profit and a rise in living would take another.
        pop.job.lines[0] = JobLine::new(1, Some(10.0), vec![]);
        pop.sol_samples.push_back(5.0);
        pop.sol_samples.push_back(6.0);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let market = band(&[1]);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 10.0);
        assert_eq!(pop.line_votes[0].direction, 1);
        near(pop.held_desire_time, 0.0);
        near(pop.held_transport_time, 0.0);
        near(pop.subsistence_rate, 0.0);
    }

    #[test]
    fn no_morning_time_clears_the_plan() {
        let mut pop = worker();
        pop.demographics.household.adult_labor = 0.0;
        pop.held_desire_time = 2.0;
        pop.held_transport_time = 2.0;
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        pop.planning(&factuals, None);
        near(pop.subsistence_rate, 0.0);
        assert_eq!(pop.job.lines[0].target, Some(0.0));
        assert_eq!(pop.job.lines[1].target, Some(0.0));
        assert_eq!(pop.held_desire_time, 0.0);
        assert_eq!(pop.held_transport_time, 0.0);
    }
}

#[cfg(test)]
mod buy_should {
    use crate::game::util::{HashMap, HashSet};

    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use super::{buy_from_offers, pick_seller, Pop, PopPRow, SellOffer, ShopBook, ShopStop};
    use crate::game::config::{BULK_HAUL_SHARE, TRANSACTION_COST};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::job::{Job, JobLine};
    use crate::game::market::Market;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    const GRAIN: usize = 1;
    const BREAD: usize = 3;
    const BEER: usize = 25;
    const WOOD: usize = 7;
    const CABIN: usize = 8;
    const GOLD: usize = 9;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn plain(id: usize, untradeable: bool) -> Good {
        let mut tags = HashSet::default();
        if untradeable {
            tags.insert(GoodTag::Untradeable);
        }
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 1.0,
            volume: 0.0,
            tags,
            categories: vec![],
            storage: Default::default(),
        }
    }

    fn world(untradeable: &[usize]) -> Factuals {
        let mut factuals = Factuals::new();
        for id in [GRAIN, BREAD, BEER, CABIN, 7] {
            factuals.goods.insert(id, plain(id, untradeable.contains(&id)));
        }
        // Grain is the market's currency, so it carries the money tag.
        factuals.goods.get_mut(&GRAIN).expect("grain").tags.insert(GoodTag::Money);
        factuals
    }

    /// A gold coin: money the market can take as a currency.
    fn gold() -> Good {
        let mut gold = plain(GOLD, false);
        gold.tags.insert(GoodTag::Money);
        gold
    }

    fn market() -> Market {
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market
    }

    fn desire(amount: f64, targets: Vec<(usize, f64)>) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 1,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: targets
                .into_iter()
                .map(|(good, efficiency)| DesireTarget::new(good, DesireTargetType::Consume, efficiency))
                .collect(),
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 1.0,
        }
    }

    fn with_grain(id: usize, loose: f64) -> Pop {
        let mut pop = Pop::new(id);
        if loose > 0.0 {
            pop.property.insert(GRAIN, PopPRow::new(loose));
        }
        pop
    }

    fn offer(pop: usize, good: usize, amount: f64) -> SellOffer {
        SellOffer { seller: crate::game::actor::Actor::Pop(pop), good, amount }
    }

    fn shop(
        pops: &mut [Pop], market: &Market, factuals: &Factuals, offers: &mut Vec<SellOffer>,
    ) -> HashMap<usize, f64> {
        shop_book(pops, market, factuals, offers).sought
    }

    fn shop_book(
        pops: &mut [Pop], market: &Market, factuals: &Factuals, offers: &mut Vec<SellOffer>,
    ) -> ShopBook {
        let mut rng = StdRng::seed_from_u64(1);
        buy_from_offers(pops, &mut [], market, factuals, offers, &mut rng)
    }

    fn qty(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    fn saved(pop: &Pop, good: usize) -> f64 {
        pop.savings.get(&good).copied().unwrap_or(0.0)
    }

    fn plan(pop: &mut Pop, listed: Vec<usize>) {
        pop.job = Job::new([
            JobLine::new(1, Some(1.0), listed),
            JobLine::new(0, Some(0.0), Vec::new()),
        ]);
    }

    fn bake(inputs: Vec<ProcessInput>) -> Process {
        let mut process = Process::new(1, "work", 0);
        for input in inputs {
            process = process.with_input(input);
        }
        process
    }

    fn destroyed(good: usize, amount: f64, optional: bool) -> ProcessInput {
        ProcessInput::new(good, amount, false, InputType::Destroyed, optional)
    }

    #[test]
    fn a_bid_is_cut_to_what_the_purse_pays() {
        // Four satisfaction asks for five loaves at one coin each. Two coins
        // pay for two, so two are bid and the market sees no shortage.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 2.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.sought[&BREAD], 2.0);
        near(book.volume[&BREAD], 2.0);
        near(qty(&pops[0], BREAD), 2.0);
    }

    /// The world of [`world`] with bids and asks on, on a tick of a cent,
    /// and `tries` random draws before the lowest ask.
    fn dealing(tries: u32) -> Factuals {
        let mut factuals = world(&[]);
        factuals.config.deal.enabled = true;
        factuals.config.deal.random_tries = tries;
        factuals.config.market.price_tick = 0.01;
        factuals
    }

    #[test]
    fn meet_an_ask_the_bid_covers_at_the_midpoint() {
        // Bread is at 1. A bid of 1.10 meets an ask of 0.80 at 0.95, so
        // two coins buy two loaves for 1.90.
        let factuals = dealing(2);
        let mut market = market();
        let seller = crate::game::actor::Actor::Pop(2);
        market.deal_asks.insert((seller, BREAD), 0.80);
        let mut buyer = with_grain(1, 2.0);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller_pop = Pop::new(2);
        seller_pop.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller_pop];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 2.0);
        near(qty(&pops[1], GRAIN), 1.9);
        near(book.deal.traded_value[&BREAD], 1.9);
        // Each take of the walk is one met first try.
        assert_eq!(book.deal.tries.len(), 1);
        assert!(book.deal.tries[0] >= 1);
        assert_eq!(book.deal.misses, vec![0]);
        // The purse ran out before the want was filled: no raise. The ask was
        // far under the bid, so the buyer notes it overbid.
        let outcome = book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)];
        assert!(!outcome.raises() && outcome.bought && outcome.overbid);
    }

    #[test]
    fn pass_over_an_ask_over_the_bid_and_meet_the_lowest_ask() {
        // With no random draws the buyer goes to the lowest ask. The large
        // seller asks 1.50 and is never met; the small one asks 0.90.
        let factuals = dealing(0);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 1.50);
        market.deal_asks.insert((crate::game::actor::Actor::Pop(3), BREAD), 0.90);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut dear = Pop::new(2);
        dear.property.insert(BREAD, PopPRow::new(50.0));
        let mut cheap = Pop::new(3);
        cheap.property.insert(BREAD, PopPRow::new(1.0));
        let mut pops = [buyer, dear, cheap];
        let mut offers = vec![offer(2, BREAD, 50.0), offer(3, BREAD, 1.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[2], BREAD), 0.0);
        near(qty(&pops[1], BREAD), 50.0);
        // One loaf met at 0.95. The second loaf finds only the dear ask, a
        // miss on the last try, so the buyer is priced out.
        near(book.deal.traded_value[&BREAD], 0.95);
        assert_eq!(book.deal.tries, vec![2]);
        assert_eq!(book.deal.misses, vec![1]);
        assert_eq!(book.deal.priced_out_takes, 1);
        // Priced out is an unmet want, not a purse stop.
        assert!(!matches!(pops[0].shop_stop, ShopStop::Purse { .. }));
    }

    #[test]
    fn note_the_gap_of_a_refusal_for_the_buyer_and_the_seller() {
        // Bread is at 1. A bid of 1.00 meets no ask of 1.03: a 3% gap, noted
        // for the buyer and for the seller. An ask under the bid notes no
        // gap.
        let factuals = dealing(0);
        let mut first = market();
        let dear = crate::game::actor::Actor::Pop(2);
        first.deal_asks.insert((dear, BREAD), 1.03);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut big = Pop::new(2);
        big.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [buyer, big];
        let mut offers = vec![offer(2, BREAD, 5.0)];
        let book = shop_book(&mut pops, &first, &factuals, &mut offers);
        near(book.deal.seller_gaps[&(dear, BREAD)], 0.03);
        near(book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)].gap.unwrap(), 0.03);
        assert!(book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)].raise);
        // A buyer that meets an ask it covers notes no gap.
        let mut cheap_market = market();
        cheap_market.deal_asks.insert((dear, BREAD), 0.95);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut big = Pop::new(2);
        big.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [buyer, big];
        let mut offers = vec![offer(2, BREAD, 5.0)];
        let book = shop_book(&mut pops, &cheap_market, &factuals, &mut offers);
        assert!(book.deal.seller_gaps.is_empty());
    }

    #[test]
    fn note_a_buyer_overbid_when_the_ask_it_struck_is_far_under_its_bid() {
        // A bid of 1.10 meets an ask of 0.80: 30% over, past the 5% margin.
        let factuals = dealing(2);
        let mut far = market();
        let seller = crate::game::actor::Actor::Pop(2);
        far.deal_asks.insert((seller, BREAD), 0.80);
        let mut buyer = with_grain(1, 2.0);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller_pop = Pop::new(2);
        seller_pop.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller_pop];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &far, &factuals, &mut offers);
        let outcome = book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)];
        assert!(outcome.overbid);
        assert!(!outcome.raise);
        // An ask 4% under the bid is inside the margin: no overbid.
        let mut near_ask = market();
        near_ask.deal_asks.insert((seller, BREAD), 1.06);
        let mut buyer = with_grain(1, 2.0);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller_pop = Pop::new(2);
        seller_pop.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller_pop];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &near_ask, &factuals, &mut offers);
        let outcome = book.deal.outcomes.get(&(crate::game::actor::Actor::Pop(1), BREAD)).copied().unwrap_or_default();
        assert!(!outcome.overbid);
    }

    #[test]
    fn raise_by_the_most_a_buyer_that_found_no_seller() {
        // Nobody offers bread: the take is empty and the buyer, whose purse
        // pays its bid, notes a raise with no gap to size it by.
        let factuals = dealing(2);
        let empty_market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = Vec::new();
        let book = shop_book(&mut pops, &empty_market, &factuals, &mut offers);
        let outcome = book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)];
        assert!(outcome.raises() && outcome.finds_no_seller());
        assert!(outcome.gap.is_none());
        assert!(book.deal.stand_in.contains_key(&BREAD));
        assert_eq!(book.deal.priced_out_takes, 0);
    }

    #[test]
    fn leave_the_bid_of_a_buyer_that_bought_some_and_ran_out_of_sellers() {
        // Two loaves on offer against a want of four: the buyer got a seller,
        // so its bid is not raised by the most. The want is short, but there
        // was no one left to bid against.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 0.9);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller_pop = Pop::new(2);
        seller_pop.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller_pop];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 2.0);
        let outcome = book.deal.outcomes.get(&(crate::game::actor::Actor::Pop(1), BREAD)).copied().unwrap_or_default();
        assert!(outcome.bought);
        assert!(!outcome.finds_no_seller());
        assert!(!outcome.raises());
    }

    #[test]
    fn price_out_a_buyer_only_after_its_last_try_and_record_its_bid() {
        // Three sellers all ask 2 against a bid of 1. No ask is one the bid
        // can meet, so the take is priced out at once. That is a stand-in bid,
        // since the purse could pay the bid, and raises it. It is no purse
        // stop. The want stays sought and unmet, as with no seller at all.
        let factuals = dealing(2);
        let mut market = market();
        for id in [2, 3, 4] {
            market.deal_asks.insert((crate::game::actor::Actor::Pop(id), BREAD), 2.0);
        }
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = vec![buyer];
        let mut offers = Vec::new();
        for id in [2, 3, 4] {
            let mut seller = Pop::new(id);
            seller.property.insert(BREAD, PopPRow::new(5.0));
            pops.push(seller);
            offers.push(offer(id, BREAD, 5.0));
        }
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.volume.get(&BREAD).is_none());
        // Every take of bread is one miss, and only the cheapest ask, the
        // first listed on a tie, is refused.
        let takes = book.deal.priced_out_takes;
        assert!(takes >= 1);
        assert_eq!(book.deal.tries, vec![takes]);
        assert_eq!(book.deal.misses, vec![takes]);
        assert_eq!(book.deal.refused.len(), 1);
        assert_eq!(book.deal.seller_gaps.len(), 1);
        assert!(!matches!(pops[0].shop_stop, ShopStop::Purse { .. }));
        let (_, bids, count) = book.deal.priced_out[&BREAD];
        near(bids / count as f64, 1.0);
        near(book.deal.stand_in[&BREAD].0 / book.deal.stand_in[&BREAD].1 as f64, 1.0);
        assert!(book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)].raise);
        // The sought ledger is what the purse pays at the market price, as before.
        near(book.sought[&BREAD], 5.0);
    }

    #[test]
    fn meet_only_an_ask_the_bid_covers_and_refuse_only_the_cheapest_over_it() {
        // The bid is 1. Pop 3 asks 0.9 and has one loaf, pop 2 asks 1.5 and
        // pop 4 asks 2. The buyer meets pop 3 first, with no strike on the
        // dearer two. The second loaf finds no ask it can meet: the take is
        // priced out, and only the cheapest ask left, pop 2's, is refused.
        let factuals = dealing(2);
        let mut market = market();
        for (id, ask) in [(2, 1.5), (3, 0.9), (4, 2.0)] {
            market.deal_asks.insert((crate::game::actor::Actor::Pop(id), BREAD), ask);
        }
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(2.0, vec![(BREAD, 1.0)]));
        let mut pops = vec![buyer];
        let mut offers = Vec::new();
        for (id, units) in [(2, 50.0), (3, 1.0), (4, 50.0)] {
            let mut seller = Pop::new(id);
            seller.property.insert(BREAD, PopPRow::new(units));
            pops.push(seller);
            offers.push(offer(id, BREAD, units));
        }
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(book.deal.traded_value[&BREAD], 0.95);
        // The one meeting was a hit, and every priced-out take is one miss.
        assert_eq!(book.deal.misses.iter().sum::<u64>(), book.deal.priced_out_takes);
        assert!(book.deal.priced_out_takes >= 1);
        assert!(book.deal.tries.iter().sum::<u64>() > book.deal.misses.iter().sum::<u64>());
        let actor = crate::game::actor::Actor::Pop;
        assert!(book.deal.refused.contains(&(actor(2), BREAD)));
        assert!(!book.deal.refused.contains(&(actor(4), BREAD)));
        assert_eq!(book.deal.seller_gaps.len(), 1);
        near(book.deal.seller_gaps[&(actor(2), BREAD)], 0.5);
    }

    #[test]
    fn trade_at_a_meet_price_the_purse_pays_though_not_the_market_price() {
        // The bid 1.10 meets the ask 0.40 at 0.75. A purse of 0.8 cannot pay
        // the market price 1 but pays 0.75, so the loaf is bought and the
        // buyer is not stopped on its purse.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 0.4);
        let mut buyer = with_grain(1, 0.8);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(book.deal.traded_value[&BREAD], 0.75);
    }

    #[test]
    fn buy_from_a_preferred_owner_at_the_market_price_whatever_its_ask() {
        // A firm takes its owner's labor outside the bids and asks: the
        // preferred seller asks 1.5 against a market price of 1, and the firm
        // still buys two at 1.
        use crate::game::firm::{Firm, FirmPRow};
        let factuals = dealing(2);
        let mut market = market();
        let owner = crate::game::actor::Actor::Pop(2);
        market.deal_asks.insert((owner, BREAD), 1.5);
        let mut firm = Firm::new(1, "mill".to_string());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(10.0));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [seller];
        let mut offers = vec![offer(2, BREAD, 5.0)];
        let mut rng = StdRng::seed_from_u64(1);
        let mut index = super::OfferIndex::default();
        let mut ctx = super::ShopCtx {
            market: &market,
            factuals: &factuals,
            offers: &mut offers,
            index: &mut index,
            subsistence: None,
            book: ShopBook::default(),
            rng: &mut rng,
            buyer_firm: true,
            buyer: crate::game::actor::Actor::Firm(1),
            firms_before: &mut [],
            firms_after: &mut [],
            nation: None,
        };
        let take = super::take_for_firm(&mut firm, &mut pops, &mut ctx, BREAD, 2.0, Some(owner));
        near(take.units, 2.0);
        near(firm.property[&BREAD].quantity, 2.0);
        near(qty(&pops[0], GRAIN), 2.0);
        assert!(ctx.book.deal.refused.is_empty());
    }

    #[test]
    fn go_on_to_the_next_good_after_a_priced_out_one() {
        // Bread asks 2 against a bid of 1, so the buyer is priced out of it.
        // Beer asks 1 and is on the same list, so the buyer buys it.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 2.0);
        market.deal_asks.insert((crate::game::actor::Actor::Pop(3), BEER), 1.0);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.deal.bid.insert(BEER, 0.0);
        buyer.desires[0].push(desire(2.0, vec![(BREAD, 1.0)]));
        buyer.desires[0].push(desire(2.0, vec![(BEER, 1.0)]));
        let mut baker = Pop::new(2);
        baker.property.insert(BREAD, PopPRow::new(5.0));
        let mut brewer = Pop::new(3);
        brewer.property.insert(BEER, PopPRow::new(5.0));
        let mut pops = [buyer, baker, brewer];
        let mut offers = vec![offer(2, BREAD, 5.0), offer(3, BEER, 5.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 0.0);
        assert!(qty(&pops[0], BEER) >= 2.0);
        assert!(book.deal.priced_out_takes >= 1);
        assert!(book.sought[&BREAD] > 0.0);
        assert!(!matches!(pops[0].shop_stop, ShopStop::Purse { .. }));
    }

    #[test]
    fn still_stop_at_a_good_the_purse_cannot_pay_at_the_market_price() {
        // Half a coin cannot pay one loaf at the market price 1, whatever
        // the ask. The buyer stops on its purse and trades nothing.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 0.4);
        let mut buyer = with_grain(1, 0.5);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.volume.get(&BREAD).is_none());
        assert!(book.deal.priced_out.is_empty());
    }

    #[test]
    fn miss_a_meeting_the_purse_pays_at_market_but_not_at_the_meet_price() {
        // The bid 1.20 covers the ask 1.16 and meets at 1.18. A purse of 1.1
        // pays the market price 1, but not 1.18, so the meeting is a miss,
        // not a purse stop.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 1.16);
        let mut buyer = with_grain(1, 1.1);
        buyer.deal.bid.insert(BREAD, 0.20);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.volume.get(&BREAD).is_none());
        assert!(book.deal.priced_out_takes >= 1);
        assert!(!matches!(pops[0].shop_stop, ShopStop::Purse { .. }));
    }

    #[test]
    fn draw_a_first_bid_differential_and_record_a_stand_in_with_no_seller() {
        // No one sells bread. The buyer draws its first bid differential,
        // from 0 to a tenth, and its affordable bid is a stand-in.
        let factuals = dealing(2);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = Vec::new();
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        let diff = pops[0].deal.bid[&BREAD];
        assert!((0.0..=0.10).contains(&diff), "{diff}");
        // Each empty take of the walk records the same bid.
        let (bids, count) = book.deal.stand_in[&BREAD];
        let mean = bids / count as f64;
        assert!(mean >= 1.0 && mean <= 1.10 + 1e-9, "{mean}");
        // It found no seller all day, so its bid is raised by the most.
        let outcome = book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)];
        assert!(outcome.finds_no_seller() && !outcome.raise);
    }

    #[test]
    fn trade_at_the_market_price_with_deals_off() {
        // The same meeting with deals off pays the market price.
        let factuals = world(&[]);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 0.80);
        let mut buyer = with_grain(1, 2.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[1], GRAIN), 2.0);
        near(book.deal.traded_value[&BREAD], 2.0);
        assert!(book.deal.tries.is_empty());
        assert!(pops[0].deal.bid.is_empty());
    }

    #[test]
    fn a_purse_short_of_one_step_bids_nothing() {
        // Half a coin cannot pay for one loaf, so the want is not a bid.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 0.5);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.sought.get(&BREAD).is_none());
        assert!(book.volume.get(&BREAD).is_none());
    }

    #[test]
    fn buys_the_offered_good_and_pays_the_seller() {
        // Four satisfaction rounds up by 2%, so the pop buys five loaves and reserves them.
        // One basic day costs four coins. The three-day total then parks the last coin.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0), offer(1, GRAIN, 10.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        near(sought[&BREAD], 5.0);
        assert!(sought.get(&GRAIN).is_none());
        near(qty(&pops[0], BREAD), 5.0);
        near(pops[0].property[&BREAD].reserved, 5.0);
        near(pops[0].property[&BREAD].fresh, 0.0);
        // The loaves are set aside for the one desire that bought them.
        near(pops[0].cover_slot(0, 0, 1.0, 0), 5.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].savings()[&GRAIN], 5.0);
        near(pops[0].effective_savings, 5.0);
        near(qty(&pops[1], BREAD), 1.0);
        near(qty(&pops[1], GRAIN), 5.0);
        near(pops[1].property[&GRAIN].fresh, 0.0);
        near(offers[0].amount, 1.0);
        near(offers[1].amount, 0.0);
        near(offers[2].amount, 5.0);
        assert_eq!(offers[2].seller, crate::game::actor::Actor::Pop(2));
        assert_eq!(offers[2].good, GRAIN);
        // Three days cost twelve coins. Five were parked, so the walk stops there.
        assert_eq!(pops[0].shop_stop, ShopStop::Savings { days: 3.0 });
    }

    #[test]
    fn does_not_buy_its_own_offer() {
        // Four loaves on hand cover half the desire. The rest of the offer is this pop's own.
        let factuals = world(&[]);
        let market = market();
        let mut pop = with_grain(1, 10.0);
        pop.desires[0].push(desire(8.0, vec![(BREAD, 1.0)]));
        pop.property.insert(BREAD, PopPRow::new(4.0));
        let mut pops = [pop];
        let mut offers = vec![offer(1, BREAD, 4.0), offer(1, GRAIN, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        // The loaves on hand are claimed, so they leave the offer. The own listing is not bought.
        near(qty(&pops[0], BREAD), 4.0);
        near(pops[0].property[&BREAD].reserved, 4.0);
        near(pops[0].cover_slot(0, 0, 1.0, 0), 4.0);
        near(qty(&pops[0], GRAIN), 10.0);
        near(offers[0].amount, 0.0);
    }

    #[test]
    fn holdings_cover_the_desire() {
        // The loaves already in the house cover the desire, so the offer stays up.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(4.0));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        // Holdings that already meet the aim are not topped up by the overshoot.
        near(qty(&pops[0], BREAD), 4.0);
        near(pops[0].property[&BREAD].reserved, 4.0);
        near(qty(&pops[1], BREAD), 4.0);
        near(offers[0].amount, 4.0);
        // One day costs four. The three-day total parks the other six.
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].savings()[&GRAIN], 10.0);
    }

    #[test]
    fn a_reserved_meal_is_not_bought_again() {
        // The morning reserve already holds the four loaves. The shop buys none of them.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(4.0));
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.property[&BREAD].reserved, 4.0);
        near(buyer.desire_hold_at(0, 0, 1.0), 4.0);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        assert!(sought.get(&BREAD).is_none());
        near(qty(&pops[0], BREAD), 4.0);
        near(qty(&pops[1], BREAD), 6.0);
    }

    #[test]
    fn a_partial_reserve_buys_only_the_gap() {
        // Two of the four loaves are reserved. The gap of two rounds up by 2% to three.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.desire_hold_at(0, 0, 1.0), 2.0);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        near(sought[&BREAD], 3.0);
        near(qty(&pops[0], BREAD), 5.0);
        near(qty(&pops[1], BREAD), 3.0);
    }

    #[test]
    fn a_meal_is_reserved_before_a_job_input() {
        // Basic desires reserve before production, so the meal holds the
        // four loaves and the desire has nothing left to buy.
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 4.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(4.0));
        plan(&mut buyer, vec![]);
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.property[&BREAD].reserved, 4.0);
        near(buyer.desire_hold_at(0, 0, 1.0), 4.0);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(8.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 8.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        assert!(!sought.contains_key(&BREAD));
        near(qty(&pops[0], BREAD), 4.0);
    }

    fn covered(amount: f64, targets: Vec<(usize, f64)>) -> Desire {
        let mut desire = desire(amount, targets);
        desire.satisfaction = amount;
        desire
    }

    #[test]
    fn a_partial_second_luxury_level_buys_only_its_gap() {
        // Six cabins finish level 1 and part of level 2. The shop buys level 2's gap only.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 8.0);
        buyer.desires[0].push(covered(1.0, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(covered(1.0, vec![(BEER, 1.0)]));
        buyer.desires[2].push(desire(4.0, vec![(CABIN, 1.0)]));
        buyer.property.insert(CABIN, PopPRow::new(6.0));
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.desire_hold_at(2, 0, 1.0), 4.0);
        near(buyer.desire_hold_at(2, 0, 2.0), 2.0);
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(10.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 10.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        near(sought[&CABIN], 3.0);
        near(qty(&pops[0], CABIN), 9.0);
    }

    #[test]
    fn a_satisfied_luxury_level_keeps_the_next_reserve() {
        // Stored satisfaction covers level 1, so the four cabins are level 2. Neither is bought.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 5.0);
        buyer.desires[0].push(covered(1.0, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(covered(1.0, vec![(BEER, 1.0)]));
        buyer.desires[2].push(covered(4.0, vec![(CABIN, 1.0)]));
        buyer.property.insert(CABIN, PopPRow::new(4.0));
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.desire_hold_at(2, 0, 1.0), 0.0);
        near(buyer.desire_hold_at(2, 0, 2.0), 4.0);
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 6.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        assert!(sought.get(&CABIN).is_none());
        near(qty(&pops[0], CABIN), 4.0);
        near(qty(&pops[1], CABIN), 6.0);
    }

    #[test]
    fn cheapest_satisfaction_is_bought() {
        // Beer satisfies twice what bread does, at the same price, so the pop buys beer.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 2.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(8.0));
        seller.property.insert(BEER, PopPRow::new(8.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 8.0), offer(2, BEER, 8.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BEER), 2.0);
        near(qty(&pops[0], BREAD), 0.0);
        near(qty(&pops[1], GRAIN), 2.0);
    }

    fn three_goods(min_on_last: f64) -> (Factuals, Desire) {
        let mut factuals = world(&[]);
        for id in [11, 12, 13] {
            factuals.goods.insert(id, plain(id, false));
        }
        let mut row = desire(6.0, vec![(11, 1.0), (12, 1.0), (13, 1.0)]);
        row.target[2] = DesireTarget::new(13, DesireTargetType::Consume, 1.0).with_min(min_on_last);
        (factuals, row)
    }

    #[test]
    fn a_zero_minimum_is_not_bought_when_another_good_can_cover() {
        // Equal prices. Good 13 names no floor. Good 11 takes the cap and good 12 takes the rest.
        let (mut factuals, row) = three_goods(0.0);
        factuals.config.pop.desire_share_by_price = false;
        let market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        buyer.property.insert(11, PopPRow::new(4.0));
        buyer.property.insert(12, PopPRow::new(2.0));
        buyer.property.insert(13, PopPRow::new(5.0));
        let mut seller = Pop::new(2);
        seller.property.insert(13, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, 13, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&11].reserved, 4.0);
        near(pops[0].property[&12].reserved, 2.0);
        near(pops[0].property[&13].reserved, 0.0);
        near(qty(&pops[0], 13), 5.0);
        near(offers[0].amount, 5.0);
    }

    #[test]
    fn by_price_equal_prices_split_evenly_and_half_price_takes_double() {
        // Three goods at equal prices weigh the same, so each takes a third
        // of the level of 6: 2 each. Halving good 13's price doubles its
        // weight, so it takes half, 3, and the others a quarter, 1.5 each.
        let (factuals, row) = three_goods(0.0);
        let mut market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row.clone());
        for good in [11, 12, 13] {
            buyer.property.insert(good, PopPRow::new(5.0));
        }
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        for good in [11, 12, 13] {
            near(pops[0].property[&good].reserved, 2.0);
        }
        market.set_amv(13, 0.5);
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        for good in [11, 12, 13] {
            buyer.property.insert(good, PopPRow::new(5.0));
        }
        let mut pops = [buyer];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&13].reserved, 3.0);
        near(pops[0].property[&11].reserved, 1.5);
        near(pops[0].property[&12].reserved, 1.5);
    }

    #[test]
    fn by_price_a_good_that_runs_short_leaves_its_share_to_the_others() {
        // Equal prices, but only 1 of good 11 is held, so the other two
        // cover the rest of the level of 6 up to their caps.
        let (factuals, row) = three_goods(0.0);
        let market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        buyer.property.insert(11, PopPRow::new(1.0));
        buyer.property.insert(12, PopPRow::new(5.0));
        buyer.property.insert(13, PopPRow::new(5.0));
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&11].reserved, 1.0);
        let rest = pops[0].property[&12].reserved + pops[0].property[&13].reserved;
        near(rest, 5.0);
    }

    #[test]
    fn a_zero_minimum_is_bought_when_it_is_the_cheapest() {
        // Good 13 is half the price of the others, so the no-floor good takes the cap.
        let (factuals, row) = three_goods(0.0);
        let mut market = market();
        market.set_amv(13, 0.5);
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        buyer.property.insert(11, PopPRow::new(1.0));
        buyer.property.insert(12, PopPRow::new(1.0));
        buyer.property.insert(13, PopPRow::new(4.0));
        let mut seller = Pop::new(2);
        seller.property.insert(13, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, 13, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&13].reserved, 4.0);
        near(pops[0].property[&11].reserved, 1.0);
        near(pops[0].property[&12].reserved, 1.0);
        near(qty(&pops[0], 13), 4.0);
        near(offers[0].amount, 5.0);
    }

    #[test]
    fn a_zero_minimum_covers_what_the_other_goods_miss() {
        // Goods 11 and 12 are not for sale and not on hand. Good 13 is all that is left, so it fills the level.
        let (factuals, row) = three_goods(0.0);
        let market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        buyer.property.insert(13, PopPRow::new(10.0));
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&13].reserved, 6.0);
        near(qty(&pops[0], 13), 10.0);
    }

    #[test]
    fn a_missing_good_leaves_the_other_to_fill_the_full_level() {
        // Bread and beer split the level, each capped at three of four. Nobody offers beer.
        // The second walk drops the cap, so bread fills the whole level, with or without price shares.
        for by_price in [true, false] {
            let mut factuals = world(&[]);
            factuals.config.pop.desire_share_by_price = by_price;
            let market = market();
            let mut buyer = with_grain(1, 20.0);
            buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 1.0)]));
            let mut seller = Pop::new(2);
            seller.property.insert(BREAD, PopPRow::new(10.0));
            let mut pops = [buyer, seller];
            let mut offers = vec![offer(2, BREAD, 10.0)];
            shop(&mut pops, &market, &factuals, &mut offers);
            assert!(qty(&pops[0], BREAD) > 3.5, "bread stopped at its cap, by_price {by_price}");
            near(pops[0].property[&BREAD].reserved, qty(&pops[0], BREAD));
            near(qty(&pops[0], BEER), 0.0);
        }
    }

    #[test]
    fn the_second_walk_goes_cheapest_per_satisfaction_first_and_ignores_minimums() {
        // Three goods share a level of 120. The first walk aims the best good at its cap of 80 and
        // each other good at its minimum of 20, each rounded up to whole units. Wood, the dearest,
        // is not offered, so the level is left short. The second walk gives the rest to the
        // cheapest per satisfaction, past its cap, and holds nothing back for the other minimums.
        let mut factuals = world(&[]);
        factuals.config.pop.desire_share_by_price = false;
        let run = |bread_price: f64, beer_price: f64, beer_efficiency: f64| {
            let mut market = market();
            market.set_amv(BREAD, bread_price);
            market.set_amv(BEER, beer_price);
            market.set_amv(WOOD, 4.0);
            let mut buyer = with_grain(1, 1000.0);
            buyer.desires[0].push(desire(
                120.0,
                vec![(BREAD, 1.0), (BEER, beer_efficiency), (WOOD, 1.0)],
            ));
            let mut seller = Pop::new(2);
            seller.property.insert(BREAD, PopPRow::new(500.0));
            seller.property.insert(BEER, PopPRow::new(500.0));
            let mut pops = [buyer, seller];
            let mut offers = vec![offer(2, BREAD, 500.0), offer(2, BEER, 500.0)];
            shop(&mut pops, &market, &factuals, &mut offers);
            (qty(&pops[0], BREAD), qty(&pops[0], BEER), qty(&pops[0], WOOD))
        };
        // Bread costs 1 a satisfaction and beer 2: bread goes past its cap to 100. Beer keeps its minimum.
        let (bread, beer, wood) = run(1.0, 2.0, 1.0);
        near(bread, 100.0);
        near(beer, 21.0);
        near(wood, 0.0);
        // Beer at 1.5 a unit and twice the satisfaction costs 0.75 a satisfaction, so it goes first.
        let (bread, beer, wood) = run(1.0, 1.5, 2.0);
        near(bread, 21.0);
        near(beer, 50.0);
        near(wood, 0.0);
    }

    #[test]
    fn an_absolute_shortage_is_still_sought() {
        // Nobody offers bread or beer. The pop seeks both, the walk stops short, and no good is
        // sought twice over for the same level.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        assert!(sought[&BREAD] > 0.0 && sought[&BREAD] <= 5.0 + 1e-9);
        assert!(sought[&BEER] > 0.0 && sought[&BEER] <= 5.0 + 1e-9);
        near(qty(&pops[0], GRAIN), 20.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Short { tier: 0 });
    }

    #[test]
    fn the_second_walk_stops_when_the_purse_runs_out() {
        // Bread costs two coins and beer is not offered. Three coins buy one loaf, and the
        // second loaf the level still needs cannot be paid.
        let factuals = world(&[]);
        let mut market = market();
        market.set_amv(BREAD, 2.0);
        let mut buyer = with_grain(1, 3.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(10.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], GRAIN), 1.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Purse { good: BREAD });
    }

    #[test]
    fn stops_at_money_and_whole_units() {
        // 2.4 grain buys two whole loaves. An offer of 1.9 sells one.
        let factuals = world(&[]);
        let market = market();
        let mut short = with_grain(1, 2.4);
        short.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(10.0));
        let mut pops = [short, seller];
        let mut offers = vec![offer(2, BREAD, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 2.0);
        near(qty(&pops[0], GRAIN), 0.4);

        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.9));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.9)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(offers[0].amount, 0.9);
    }

    #[test]
    fn savings_are_not_a_purse() {
        // One loose coin buys one loaf. Three coins already saved stay saved.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 1.0);
        buyer.savings.insert(GRAIN, 3.0);
        buyer.desires[0].push(desire(3.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(3.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 3.0), offer(1, GRAIN, 1.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].savings()[&GRAIN], 3.0);
        near(qty(&pops[1], GRAIN), 1.0);
        near(offers[1].amount, 0.0);
    }

    #[test]
    fn reserved_tender_stays_put() {
        // Four of the five coins are earmarked. Only the loose coin can pay.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(5.0).with_reserve(4.0));
        buyer.desires[0].push(desire(3.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(3.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 3.0), offer(1, GRAIN, 1.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], GRAIN), 4.0);
        near(pops[0].property[&GRAIN].reserved, 4.0);
    }

    #[test]
    fn common_waits_until_basic_is_covered() {
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 2.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        // Basic bread is not on offer and not in hand, so the cabin stays unsold.
        near(qty(&pops[0], CABIN), 0.0);
        near(offers[0].amount, 4.0);

        buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(5.0));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 2.0)]));
        seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(4.0));
        pops = [buyer, seller];
        offers = vec![offer(2, CABIN, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        // One basic day parks five coins. Three cabins cover the common desire. The three-day total then parks the rest.
        near(qty(&pops[0], CABIN), 3.0);
        near(pops[0].property[&CABIN].reserved, 3.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].savings()[&GRAIN], 7.0);
        near(qty(&pops[1], GRAIN), 3.0);
    }

    #[test]
    fn an_untradeable_good_is_skipped() {
        // Wood would be the cheaper satisfaction, and it cannot be bought. Bread can.
        let factuals = world(&[7]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(7, 10.0), (BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(7, PopPRow::new(4.0));
        seller.property.insert(BREAD, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, 7, 4.0), offer(2, BREAD, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 4.0);
        near(qty(&pops[0], 7), 0.0);
        near(offers[0].amount, 4.0);
    }

    #[test]
    fn the_rng_draws_which_pop_buys_first() {
        // One loaf is offered to two pops that each want it. The seed picks who shops first.
        // Both pops win under some seed, and one seed always picks the same pop.
        let factuals = world(&[]);
        let market = market();
        let winner = |seed: u64| {
            let mut first = with_grain(1, 5.0);
            first.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
            let mut second = with_grain(2, 5.0);
            second.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
            let mut seller = Pop::new(3);
            seller.property.insert(BREAD, PopPRow::new(1.0));
            let mut pops = [first, second, seller];
            let mut offers = vec![offer(3, BREAD, 1.0)];
            let mut rng = StdRng::seed_from_u64(seed);
            buy_from_offers(&mut pops, &mut [], &market, &factuals, &mut offers, &mut rng);
            near(qty(&pops[0], BREAD) + qty(&pops[1], BREAD), 1.0);
            if qty(&pops[0], BREAD) > 0.5 { 1 } else { 2 }
        };
        let winners: Vec<u8> = (0..32).map(winner).collect();
        assert!(winners.contains(&1) && winners.contains(&2), "{winners:?}");
        for seed in 0..32 {
            assert_eq!(winner(seed), winners[seed as usize]);
        }
    }

    #[test]
    fn a_sale_keeps_fresh_inside_quantity() {
        // Four loaves leave a pile of six that was four fresh: the two aged go first.
        // Four coins leave a stack of five that was four fresh. The leftover fresh coin is parked.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(5.0).with_fresh(4.0));
        buyer.desires[0].push(desire(3.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0).with_fresh(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[1], BREAD), 2.0);
        near(pops[1].property[&BREAD].fresh, 2.0);
        near(qty(&pops[0], BREAD), 4.0);
        near(pops[0].property[&BREAD].fresh, 0.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].property[&GRAIN].fresh, 0.0);
        near(pops[0].savings()[&GRAIN], 1.0);
        near(qty(&pops[1], GRAIN), 4.0);
        near(pops[1].property[&GRAIN].fresh, 0.0);
    }

    #[test]
    fn a_required_input_is_bought_before_an_optional_or_a_desire() {
        // One coin buys one of the two wood the plan needs. Beer and bread are not reached.
        let mut factuals = world(&[]);
        let optional = destroyed(BEER, 1.0, true).with_optional(InputEffect::ExtraOutput(5, 20.0));
        factuals.processes.insert(
            1,
            bake(vec![destroyed(WOOD, 2.0, false), optional])
                .with_output(ProcessOutput::new(5, 1.0, false)),
        );
        let market = market();
        let mut buyer = with_grain(1, 1.0);
        plan(&mut buyer, vec![BEER]);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        seller.property.insert(BEER, PopPRow::new(5.0));
        seller.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0), offer(2, BEER, 5.0), offer(2, BREAD, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(pops[0].property[&WOOD].reserved, 1.0);
        near(qty(&pops[0], BEER), 0.0);
        near(qty(&pops[0], BREAD), 0.0);
        near(qty(&pops[0], GRAIN), 0.0);
    }

    #[test]
    fn a_costly_optional_is_not_bought() {
        // The listed beer only adds cost, so the plan buys the wood and leaves the beer.
        let mut factuals = world(&[]);
        factuals.processes.insert(
            1,
            bake(vec![destroyed(WOOD, 1.0, false), destroyed(BEER, 1.0, true)])
                .with_output(ProcessOutput::new(5, 1.0, false)),
        );
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![BEER]);
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        seller.property.insert(BEER, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0), offer(2, BEER, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(qty(&pops[0], BEER), 0.0);
        near(qty(&pops[0], GRAIN), 9.0);
        near(offers[1].amount, 5.0);
    }

    #[test]
    fn a_worthwhile_optional_is_bought() {
        // Extra output of 20 covers the beer's cost, so the listed optional is bought and reserved.
        let mut factuals = world(&[]);
        let optional = destroyed(BEER, 1.0, true).with_optional(InputEffect::ExtraOutput(5, 20.0));
        factuals.processes.insert(
            1,
            bake(vec![destroyed(WOOD, 1.0, false), optional])
                .with_output(ProcessOutput::new(5, 1.0, false)),
        );
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![BEER]);
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        seller.property.insert(BEER, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0), offer(2, BEER, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(qty(&pops[0], BEER), 1.0);
        near(pops[0].property[&BEER].reserved, 1.0);
        near(qty(&pops[0], GRAIN), 8.0);
    }

    /// A pop whose one job line needs one tool of a bucket of WOOD and CABIN,
    /// WOOD current, with `split` the day's demand split.
    fn bucket_world(split: Vec<(usize, f64)>, amount: f64) -> Factuals {
        let mut factuals = world(&[]);
        let mut slot = ProcessInput::new(WOOD, amount, false, InputType::Capital, false).with_bucket(vec![WOOD, CABIN]);
        slot.split = split;
        factuals.processes.insert(1, bake(vec![slot]).with_output(ProcessOutput::new(5, 1.0, false)));
        factuals
    }

    fn bucket_pops(offered: &[(usize, f64)], purse: f64) -> ([Pop; 2], Vec<SellOffer>) {
        let mut buyer = with_grain(1, purse);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        let mut offers = Vec::new();
        for &(good, amount) in offered {
            seller.property.insert(good, PopPRow::new(amount));
            offers.push(offer(2, good, amount));
        }
        ([buyer, seller], offers)
    }

    #[test]
    fn a_bucket_slot_buys_its_split_member_first() {
        // The split sends the whole gap to cabins, which are offered.
        let factuals = bucket_world(vec![(CABIN, 1.0)], 1.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        let sought = shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 1.0);
        near(qty(&pops[0], WOOD), 0.0);
        near(sought.get(&CABIN).copied().unwrap_or(0.0), 1.0);
    }

    #[test]
    fn a_bucket_slot_falls_back_to_its_current_good_when_a_member_has_no_seller() {
        // Nobody sells cabins, so the same buy takes the wood instead.
        let factuals = bucket_world(vec![(CABIN, 1.0)], 1.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0)], 10.0);
        shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 0.0);
        near(qty(&pops[0], WOOD), 1.0);
    }

    #[test]
    fn a_bucket_slot_counts_what_a_member_brings_in_toward_its_need() {
        // Two tools are needed and half the gap goes to cabins: one cabin
        // and one wood, not a second set of two.
        let factuals = bucket_world(vec![(CABIN, 0.5)], 2.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 1.0);
        near(qty(&pops[0], WOOD), 1.0);
    }

    #[test]
    fn a_bucket_slot_with_no_split_buys_only_its_current_good() {
        let factuals = bucket_world(Vec::new(), 1.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(qty(&pops[0], CABIN), 0.0);
    }

    #[test]
    fn a_bucket_slot_whose_members_are_all_locked_seeks_nothing() {
        // Wood and cabins are both locked behind tech 7, so wood stays the
        // current good, and the slot asks for neither.
        let mut factuals = bucket_world(Vec::new(), 1.0);
        for (id, made) in [(20, WOOD), (21, CABIN)] {
            let mut make = bake(vec![]).with_output(ProcessOutput::new(made, 1.0, false));
            make.id = id;
            factuals.processes.insert(id, make);
        }
        crate::game::techtree::lock_behind(&mut factuals, 7, &[20, 21], &[WOOD, CABIN]);
        let market = market();
        assert!(super::is_locked_bucket_current(&factuals, &market, WOOD));
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 0.0);
        near(qty(&pops[0], CABIN), 0.0);
        near(sought.get(&WOOD).copied().unwrap_or(0.0), 0.0);
        near(sought.get(&CABIN).copied().unwrap_or(0.0), 0.0);
    }

    #[test]
    fn a_bucket_slot_held_in_another_member_needs_no_purchase() {
        // A cabin held and reserved for the slot covers its need.
        let factuals = bucket_world(vec![(CABIN, 1.0)], 1.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        pops[0].property.insert(CABIN, PopPRow::new(1.0));
        pops[0].reserve_production(&factuals);
        shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 1.0);
        near(qty(&pops[0], WOOD), 0.0);
    }

    #[test]
    fn an_input_below_one_whole_unit_is_rounded_up_and_the_desire_still_buys() {
        // 0.4 wood rounds up to one whole unit. The bread desire still buys.
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(WOOD, 0.4, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        seller.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0), offer(2, BREAD, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(qty(&pops[0], BREAD), 2.0);
        // One day costs one coin. The three-day total parks three. The
        // wood costs one coin.
        near(qty(&pops[0], GRAIN), 4.0);
        near(saved(&pops[0], GRAIN), 3.0);
    }

    #[test]
    fn an_input_is_rounded_up_to_a_whole_unit() {
        // 1.2 wood rounds up to two units. The 0.8 left over stays in stock.
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(WOOD, 1.2, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 2.0);
        near(qty(&pops[0], GRAIN), 8.0);
        near(offers[0].amount, 3.0);
    }

    #[test]
    fn an_input_offer_that_runs_out_still_reaches_the_desire() {
        // Three bread are needed and one is offered. The cabin desire still buys two.
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 3.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        buyer.desires[0].push(desire(1.0, vec![(CABIN, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.0));
        seller.property.insert(CABIN, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.0), offer(2, CABIN, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(pops[0].property[&BREAD].reserved, 1.0);
        near(qty(&pops[0], CABIN), 2.0);
        near(pops[0].property[&CABIN].reserved, 2.0);
        // One day costs one coin. The three-day total parks three.
        near(saved(&pops[0], GRAIN), 3.0);
        near(qty(&pops[0], GRAIN), 4.0);
    }

    #[test]
    fn a_short_purse_stops_before_the_next_desire() {
        // Bread costs two coins. One loaf of the two sought leaves a coin, and the beer is not tried.
        let factuals = world(&[]);
        let mut market = market();
        market.set_amv(BREAD, 2.0);
        let mut buyer = with_grain(1, 3.0);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        buyer.desires[0].push(desire(1.0, vec![(BEER, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(5.0));
        seller.property.insert(BEER, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 5.0), offer(2, BEER, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], BEER), 0.0);
        near(qty(&pops[0], GRAIN), 1.0);
        near(offers[1].amount, 5.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Purse { good: BREAD });
    }

    #[test]
    fn a_currency_input_is_bought_in_thousandths() {
        // The plan needs 1.234 grain. Gold pays that, truncated to a thousandth.
        let mut factuals = world(&[]);
        factuals.goods.insert(GOLD, gold());
        factuals.processes.insert(1, bake(vec![destroyed(GRAIN, 1.234, false)]));
        let mut market = market();
        market.currencies.push(GOLD);
        let mut buyer = Pop::new(1);
        buyer.property.insert(GOLD, PopPRow::new(10.0));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(GRAIN, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, GRAIN, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], GRAIN), 1.234);
        near(pops[0].property[&GRAIN].reserved, 1.234);
        near(qty(&pops[0], GOLD), 8.766);
        near(saved(&pops[0], GRAIN), 0.0);
        near(saved(&pops[0], GOLD), 0.0);
        near(qty(&pops[1], GRAIN), 3.766);
        near(qty(&pops[1], GOLD), 1.234);
    }

    #[test]
    fn a_currency_food_is_bought_in_thousandths() {
        // One grain of food rounds up by 2% to 1.020. Gold pays it.
        let mut factuals = world(&[]);
        factuals.goods.insert(GOLD, gold());
        let mut market = market();
        market.currencies.push(GOLD);
        let mut buyer = Pop::new(1);
        buyer.property.insert(GOLD, PopPRow::new(10.0));
        buyer.desires[0].push(desire(1.0, vec![(GRAIN, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(GRAIN, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, GRAIN, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], GRAIN), 1.02);
        near(pops[0].property[&GRAIN].reserved, 1.02);
        // One day parks one gold coin. The three-day total parks two more.
        near(qty(&pops[0], GOLD), 5.98);
        near(saved(&pops[0], GOLD), 3.0);
        near(qty(&pops[1], GRAIN), 3.98);
        near(qty(&pops[1], GOLD), 1.02);
    }

    #[test]
    fn the_least_durable_tender_pays_first() {
        // Grain rots and gold does not. The loaf and the saved day are both paid in grain.
        let mut factuals = world(&[]);
        factuals.goods.get_mut(&GRAIN).expect("grain").decay_rate = 0.4;
        factuals.goods.insert(GOLD, plain(GOLD, false));
        let mut market = market();
        market.currencies.push(GOLD);
        let mut buyer = with_grain(1, 20.0);
        buyer.property.insert(GOLD, PopPRow::new(5.0));
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(8.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 8.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 5.0);
        near(qty(&pops[0], GOLD), 5.0);
        // Five coins buy the loaves. Three days of the four-coin basket park twelve more.
        near(qty(&pops[0], GRAIN), 3.0);
        near(saved(&pops[0], GRAIN), 12.0);
        near(saved(&pops[0], GOLD), 0.0);
    }

    #[test]
    fn savings_follow_an_even_split_of_basic_desires() {
        // Holdings cover the level. One day prices half the satisfaction on each good, and that is 3.
        let mut factuals = world(&[]);
        factuals.config.pop.desire_share_by_price = false;
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(BREAD, PopPRow::new(1.0));
        buyer.property.insert(BEER, PopPRow::new(2.0));
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 2.0)]));
        // The cabin is not offered, so the walk stops before the three-day save.
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        // The cabin bid is recorded even though nobody offered one.
        near(sought[&CABIN], 5.0);
        assert!(sought.get(&BREAD).is_none());
        assert!(sought.get(&BEER).is_none());
        near(pops[0].property[&BEER].reserved, 1.5);
        near(pops[0].property[&BREAD].reserved, 1.0);
        near(qty(&pops[0], GRAIN), 7.0);
        near(saved(&pops[0], GRAIN), 3.0);
        near(pops[0].effective_savings, 3.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Short { tier: 1 });
    }

    #[test]
    fn bank_deposits_count_toward_the_savings_target() {
        // Same setup as the even split: three coins of basic savings are wanted.
        // Two coins already on deposit leave one to park, and effective savings stay 3.
        let mut factuals = world(&[]);
        factuals.config.pop.desire_share_by_price = false;
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(BREAD, PopPRow::new(1.0));
        buyer.property.insert(BEER, PopPRow::new(2.0));
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 2.0)]));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 1.0)]));
        buyer.set_bank_deposits(2.0);
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(saved(&pops[0], GRAIN), 1.0);
        near(qty(&pops[0], GRAIN), 9.0);
        near(pops[0].effective_savings, 3.0);
        // The deposit is cached bookkeeping only: the pop's own coin is untouched by it.
        near(pops[0].bank_deposits(), 2.0);

        // A deposit that covers the whole target parks nothing.
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(BREAD, PopPRow::new(1.0));
        buyer.property.insert(BEER, PopPRow::new(2.0));
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 2.0)]));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 1.0)]));
        buyer.set_bank_deposits(5.0);
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(saved(&pops[0], GRAIN), 0.0);
        near(pops[0].effective_savings, 5.0);
    }

    #[test]
    fn savings_buy_a_more_durable_currency() {
        // One basic day costs 1.234. Three days buy 3.702 gold into savings, and the gold stays out of property.
        let mut factuals = world(&[]);
        factuals.goods.get_mut(&GRAIN).expect("grain").decay_rate = 0.4;
        factuals.goods.insert(GOLD, gold());
        let mut market = market();
        market.currencies.push(GOLD);
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.desires[0].push(desire(1.234, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(GOLD, PopPRow::new(10.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, GOLD, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], GOLD), 0.0);
        near(saved(&pops[0], GOLD), 3.702);
        near(saved(&pops[0], GRAIN), 0.0);
        near(qty(&pops[0], GRAIN), 6.298);
        near(pops[0].effective_savings, 3.702);
        near(qty(&pops[1], GOLD), 6.298);
        near(qty(&pops[1], GRAIN), 3.702);
    }

    #[test]
    fn a_short_savings_pile_stops_before_common() {
        // Bread on hand covers the basic desire. Two coins cannot fill one day, so the cabin stays.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 2.0);
        buyer.property.insert(BREAD, PopPRow::new(5.0));
        buyer.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 2.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 0.0);
        near(offers[0].amount, 4.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(saved(&pops[0], GRAIN), 2.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Savings { days: 1.0 });
    }

    #[test]
    fn a_reachable_day_rounds_the_deposit_up() {
        // One day costs 1.0004 and three days cost 3.0012. The pile rounds up to 3.002.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 5.0);
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.desires[0].push(desire(1.0004, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(saved(&pops[0], GRAIN), 3.002);
        near(qty(&pops[0], GRAIN), 1.998);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn a_short_thousandth_stays_short_of_the_day() {
        // The day costs 1.0004 and the purse holds 1.000, so the extra step is out of reach.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 1.0);
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.desires[0].push(desire(1.0004, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(saved(&pops[0], GRAIN), 1.0);
        near(qty(&pops[0], CABIN), 0.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Savings { days: 1.0 });
    }

    #[test]
    fn saving_fresh_coins_leaves_fresh_inside_what_remains() {
        // Ten coins, eight fresh. One day parks the two aged coins, and the three-day total parks four fresh.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(10.0).with_fresh(8.0));
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.desires[0].push(desire(2.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![offer(1, GRAIN, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], GRAIN), 4.0);
        near(pops[0].property[&GRAIN].fresh, 4.0);
        near(saved(&pops[0], GRAIN), 6.0);
        near(offers[0].amount, 4.0);
    }

    #[test]
    fn a_rate_of_two_loaves_per_coin_halves_the_saved_day() {
        // Bread at two per coin costs half a coin. One day is 2 and three days park 6.
        let factuals = world(&[]);
        let mut market = market();
        market.set_amv(BREAD, 0.5);
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(BREAD, PopPRow::new(4.0));
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(saved(&pops[0], GRAIN), 6.0);
        near(qty(&pops[0], GRAIN), 4.0);
        near(pops[0].effective_savings, 6.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn release_holds_returns_savings_and_clears_reserves() {
        // Saved coins come back onto quantity. Fresh and produced stay as they were.
        let mut pop = Pop::new(1);
        pop.property.insert(GRAIN, PopPRow::new(4.0).with_reserve(3.0).with_fresh(1.0));
        pop.property.insert(BREAD, PopPRow::new(2.0).with_reserve(2.0).with_produced(2.0));
        pop.savings.insert(GRAIN, 5.0);
        pop.effective_savings = 5.0;
        pop.desire_hold = vec![vec![vec![4.0]]];
        pop.add_cover(0, 0, 1.0, 0, 4.0);
        pop.release_holds();
        near(qty(&pop, GRAIN), 9.0);
        near(pop.property[&GRAIN].fresh, 1.0);
        near(pop.property[&GRAIN].reserved, 0.0);
        near(pop.property[&GRAIN].produced, 0.0);
        near(pop.property[&BREAD].reserved, 0.0);
        near(pop.property[&BREAD].produced, 2.0);
        near(pop.effective_savings, 0.0);
        assert!(pop.savings().is_empty());
        // The desire hold and cover wait for eating.
        near(pop.desire_hold_at(0, 0, 1.0), 4.0);
        near(pop.cover_slot(0, 0, 1.0, 0), 4.0);
    }

    fn transport_time(factuals: &mut Factuals) {
        let mut time = plain(TIME, true);
        time.mass = 0.0;
        time.volume = 0.0;
        time.set_transport_efficiency(1.0);
        factuals.goods.insert(TIME, time);
    }

    #[test]
    fn no_tender_leaves_the_pop_idle() {
        let factuals = world(&[]);
        let market = Market::new(1);
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.sought.is_empty());
        assert!(book.volume.is_empty());
        assert_eq!(pops[0].shop_stop, ShopStop::Idle);
    }

    #[test]
    fn a_seller_is_weighted_by_the_units_still_offered() {
        // Nine units against one. Across 400 draws the heavy offer is the usual seller.
        let offers = vec![offer(2, BREAD, 1.0), offer(3, BREAD, 9.0)];
        let mut light = 0;
        for seed in 0..400u64 {
            let mut rng = StdRng::seed_from_u64(seed);
            let (seller, room) = pick_seller(
                &offers, BREAD, crate::game::actor::Actor::Pop(1), 1.0, &mut rng, None,
            )
            .expect("a seller");
            if seller == crate::game::actor::Actor::Pop(2) {
                light += 1;
                near(room, 1.0);
            } else {
                assert_eq!(seller, crate::game::actor::Actor::Pop(3));
                near(room, 9.0);
            }
        }
        assert!(light > 15 && light < 70, "{light}");
        // The buyer's own pile is not a choice, however large it is.
        let mut rng = StdRng::seed_from_u64(1);
        let own = vec![offer(1, BREAD, 100.0), offer(2, BREAD, 1.0)];
        let (seller, _) = pick_seller(
            &own, BREAD, crate::game::actor::Actor::Pop(1), 1.0, &mut rng, None,
        )
        .expect("the other seller");
        assert_eq!(seller, crate::game::actor::Actor::Pop(2));
    }

    #[test]
    fn one_seller_pays_the_flat_cost_once() {
        // Friction is 0, so bulk drops out. Two loaves from one seller are one meeting.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(TRANSACTION_COST));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        near(qty(&pops[1], GRAIN), 2.0);
        near(pops[1].property[&BREAD].sold, 2.0);
        near(qty(&pops[0], TIME), 0.0);
        near(pops[0].property[&TIME].spent, TRANSACTION_COST);
        near(pops[0].transport_spent, TRANSACTION_COST);
        near(pops[0].transport_purchased, 0.0);
        assert!(pops[1].property.get(&TIME).is_none());
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn each_seller_adds_a_flat_transport_cost() {
        // The same two loaves from two sellers are two meetings. One flat fee covers one.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(TRANSACTION_COST));
        plan(&mut buyer, vec![]);
        let mut left = Pop::new(2);
        left.property.insert(BREAD, PopPRow::new(1.0));
        let mut right = Pop::new(3);
        right.property.insert(BREAD, PopPRow::new(1.0));
        let mut pops = [buyer, left, right];
        let mut offers = vec![offer(2, BREAD, 1.0), offer(3, BREAD, 1.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 1.0);
        near(qty(&pops[1], GRAIN) + qty(&pops[2], GRAIN), 1.0);
        near(pops[0].transport_spent, TRANSACTION_COST);
        near(qty(&pops[1], BREAD) + qty(&pops[2], BREAD), 1.0);
        assert!(pops[1].property.get(&TIME).is_none());
        assert!(pops[2].property.get(&TIME).is_none());
        assert_eq!(pops[0].shop_stop, ShopStop::Transport { good: BREAD });
    }

    #[test]
    fn bulk_adds_to_the_flat_fee_and_the_buyer_pays_it() {
        // Loaf bulk 1 and coin bulk 1. Friction 1. The haul charges a quarter of that.
        // Time for one loaf does not cover the second loaf in the same meeting.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let one = (1.0 + 1.0) * BULK_HAUL_SHARE + TRANSACTION_COST;
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(one));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 1.0);
        near(book.sought[&BREAD], 2.0);
        near(pops[0].transport_spent, one);
        near(pops[0].property[&TIME].spent, one);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], GRAIN), 9.0);
        assert!(pops[1].property.get(&TIME).is_none());
        assert_eq!(pops[0].shop_stop, ShopStop::Transport { good: BREAD });
    }

    #[test]
    fn negative_bulk_cannot_cut_the_flat_cost() {
        // Bread bulk is -10. One meeting of both loaves still costs the flat fee.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.get_mut(&BREAD).expect("bread").mass = -10.0;
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(1.0));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        near(pops[0].transport_spent, TRANSACTION_COST);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn an_immobile_good_keeps_its_bulk_off_the_bill() {
        // Bread stands in for a shelter: bulk 40, restricted, and immobile.
        // The tile trade still buys it. The bill is the flat fee plus a quarter of the coins.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        {
            let bread = factuals.goods.get_mut(&BREAD).expect("bread");
            bread.mass = 20.0;
            bread.volume = 0.05;
            bread.tags.insert(GoodTag::Immobile);
            bread.tags.insert(GoodTag::Restricted);
            assert!((bread.bulk() - 40.0).abs() < 1e-12);
            assert!(bread.is_buyable());
            assert!(!bread.may_leave_market());
        }
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let mut buyer = with_grain(1, 10.0);
        let bill = 2.0 * BULK_HAUL_SHARE + TRANSACTION_COST;
        buyer.property.insert(TIME, PopPRow::new(bill));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        near(pops[0].transport_spent, bill);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    fn haul(id: usize, efficiency: f64, mass: f64) -> Good {
        let mut good = plain(id, false);
        good.mass = mass;
        good.volume = 0.0;
        good.set_transport_efficiency(efficiency);
        good
    }

    #[test]
    fn a_short_haul_buys_cargo_and_then_the_good() {
        // No time on hand. Cargo is bulky, and the meeting still costs only the flat fee.
        // One cargo covers the bread and that fee.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.insert(46, haul(46, 4.0, 40.0));
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        seller.property.insert(46, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0), offer(2, 46, 4.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        let bread_haul = (2.0 + 2.0) * BULK_HAUL_SHARE + TRANSACTION_COST;
        near(book.volume[&BREAD], 2.0);
        near(book.sought[&46], 1.0);
        near(book.volume[&46], 1.0);
        near(qty(&pops[0], 46), 1.0 - (TRANSACTION_COST + bread_haul) / 4.0);
        near(pops[0].transport_spent, TRANSACTION_COST + bread_haul);
        near(pops[0].transport_purchased, 4.0);
        near(qty(&pops[1], 46), 3.0);
        near(qty(&pops[0], GRAIN), 7.0);
        assert!(pops[0].property.get(&TIME).is_none());
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn the_haul_buys_the_transport_with_more_cover_per_coin() {
        // Four cover at four coins is one per coin. Two cover at one coin wins.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.insert(50, haul(50, 4.0, 1.0));
        factuals.goods.insert(51, haul(51, 2.0, 1.0));
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 1.0, false)]));
        let mut market = market();
        market.set_amv(50, 4.0);
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.0));
        seller.property.insert(50, PopPRow::new(4.0));
        seller.property.insert(51, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.0), offer(2, 50, 4.0), offer(2, 51, 4.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 1.0);
        assert!(book.sought.get(&50).is_none());
        near(book.sought[&51], 1.0);
        near(qty(&pops[0], 51), 1.0 - (TRANSACTION_COST + TRANSACTION_COST) / 2.0);
        near(qty(&pops[1], 50), 4.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn enough_time_does_not_buy_cargo() {
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.insert(46, haul(46, 4.0, 0.0));
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(TRANSACTION_COST));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        seller.property.insert(46, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0), offer(2, 46, 4.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        assert!(book.sought.get(&46).is_none());
        near(qty(&pops[1], 46), 4.0);
        near(pops[0].transport_purchased, 0.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn a_purse_that_buys_the_haul_and_not_the_good_stops_on_the_good() {
        // One coin buys the cargo or the loaf, not both. The haul is bought first.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.insert(46, haul(46, 4.0, 0.0));
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 1.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 1.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.0));
        seller.property.insert(46, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.0), offer(2, 46, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&46], 1.0);
        assert!(book.volume.get(&BREAD).is_none());
        near(qty(&pops[0], GRAIN), 0.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Purse { good: BREAD });
    }

    #[test]
    fn friction_without_a_transport_good_moves_the_goods_for_free() {
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        near(pops[0].transport_spent, 0.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn a_bill_off_the_grain_grid_still_buys() {
        // Gold is the principal. Grain at 2.2 cannot hit a 2.231 bill on
        // the thousandth grid. One extra thousandth of grain covers it. The
        // harder coin stays put.
        let mut factuals = world(&[]);
        factuals.goods.insert(GOLD, plain(GOLD, false));
        factuals.goods.get_mut(&GRAIN).unwrap().decay_rate = 0.05;
        factuals.goods.get_mut(&GOLD).unwrap().decay_rate = 0.001;
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 1.0, false)]));
        let mut market = Market::new(1);
        market.currencies = vec![GOLD, GRAIN];
        market.set_amv(GRAIN, 2.2);
        market.set_amv(BREAD, 2.2315);
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(GOLD, PopPRow::new(5.0));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(*book.volume.get(&BREAD).unwrap_or(&0.0), 1.0);
        near(qty(&pops[0], GRAIN), 8.985);
        near(qty(&pops[0], GOLD), 5.0);
        near(qty(&pops[1], GRAIN), 1.015);
        near(qty(&pops[1], BREAD), 0.0);
    }

    #[test]
    fn a_currency_buys_in_thousandths() {
        // Half a loaf is below one whole unit. A money loaf the market
        // takes as currency buys that half.
        let mut factuals = world(&[]);
        let mut loaf = plain(BREAD, false);
        loaf.tags.insert(GoodTag::Money);
        factuals.goods.insert(BREAD, loaf);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 0.5, false)]));
        let mut market = market();
        market.currencies.push(BREAD);
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(0.5));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 0.5)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(*book.volume.get(&BREAD).unwrap_or(&0.0), 0.5);
    }

    #[test]
    fn a_money_good_the_market_does_not_take_buys_whole_units() {
        // The loaf is tagged money, but the market's only currency is
        // grain. Of the 2.5 loaves offered, only the 2 whole ones sell.
        let mut factuals = world(&[]);
        let mut loaf = plain(BREAD, false);
        loaf.tags.insert(GoodTag::Money);
        factuals.goods.insert(BREAD, loaf);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.5, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.5));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.5)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(*book.volume.get(&BREAD).unwrap_or(&0.0), 2.0);
    }
}

#[cfg(test)]
mod sentiments_should {
    use std::collections::VecDeque;

    use super::{Pop, PopEffect, PopPRow};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireEffect, DesireTarget, DesireTargetType};
    use crate::game::good::TIME;
    use crate::game::market::Market;
    use crate::game::scalingfactor::ScalingFactor;
    use crate::game::sentiment::{Sentiment, SentimentKind};

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn make_pop() -> Pop {
        Pop::new(1)
    }

    fn desire(id: usize, targets: Vec<DesireTarget>, amount: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: id,
            priority: 0,
            target: targets,
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    #[test]
    fn standard_of_living_sums_tiers_and_desire_satisfaction_effects() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 2.0;
        basic.effect.push(DesireEffect::Satisfaction(6.0, true));
        let mut common = desire(2, vec![DesireTarget::new(2, DesireTargetType::Consume, 1.0)], 4.0);
        common.satisfaction = 4.0;
        common.effect.push(DesireEffect::Satisfaction(2.0, false));
        pop.desires[0].push(basic);
        pop.desires[1].push(common);

        let sol = pop.calculate_sol();

        near(sol, 4.5);
        near(pop.records.satisfaction, 4.5);
    }

    #[test]
    fn standard_of_living_adds_pop_satisfaction_and_drops_that_effect() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 1, amount: 1.5 });
        pop.stored_effects.push(PopEffect::Birthrate(0.01));

        let sol = pop.calculate_sol();

        near(sol, 2.5);
        assert_eq!(pop.stored_effects, vec![PopEffect::Birthrate(0.01)]);
    }

    #[test]
    fn calculate_sol_records_infinity_when_there_are_no_desires() {
        let mut pop = make_pop();
        let sol = pop.calculate_sol();
        assert!(sol.is_infinite());
        assert!(pop.records.satisfaction.is_infinite());
    }

    #[test]
    fn update_sentiments_shifts_happiness_from_a_met_desire() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        basic.effect.push(DesireEffect::SentimentFlat(SentimentKind::Happiness, 0.2, true));
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.happiness(), 0.2 / 1.2);
        near(pop.sentiment.contentment(), 1.0 / 1.2);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);
        assert_eq!(pop.sentiment.hope(), 0.0);
    }

    #[test]
    fn update_sentiments_applies_stored_hope_and_drops_it() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.effect.push(DesireEffect::SentimentFlat(SentimentKind::Anger, -0.2, false));
        pop.desires[0].push(basic);
        pop.stored_effects.push(PopEffect::SentimentFlat {
            kind: SentimentKind::Hope,
            delta: 0.2,
        });
        pop.stored_effects.push(PopEffect::Birthrate(0.01));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.24 / 1.48);
        near(pop.sentiment.fear(), 0.04 / 1.48);
        near(pop.sentiment.hope(), 0.2 / 1.48);
        near(pop.sentiment.contentment(), 1.0 / 1.48);
        assert_eq!(pop.stored_effects, vec![PopEffect::Birthrate(0.01)]);
    }

    #[test]
    fn update_sentiments_scales_one_emotion_from_its_current_share() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::even();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        basic.effect.push(DesireEffect::SentimentRelative(SentimentKind::Hope, 0.5, true));
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.27 / 1.1);
        near(pop.sentiment.happiness(), 0.17 / 1.1);
        near(pop.sentiment.contentment(), 0.32 / 1.1);
    }

    #[test]
    fn update_sentiments_moves_hope_from_wealth_per_household() {
        let mut pop = make_pop();
        pop.property.insert(1, PopPRow::new(10.0));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.10 / 1.10);
        near(pop.sentiment.contentment(), 1.0 / 1.10);
        assert_eq!(pop.sentiment.happiness(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);
    }

    #[test]
    fn update_sentiments_prices_wealth_from_the_market() {
        let mut pop = make_pop();
        pop.property.insert(1, PopPRow::new(10.0));
        let mut market = Market::new(1);
        market.currencies = vec![9];
        market.set_amv(1, 0.5);

        pop.update_sentiments(Some(&market), &[]);

        near(pop.sentiment.hope(), 0.05 / 1.05);
        near(pop.sentiment.contentment(), 1.0 / 1.05);
    }

    #[test]
    fn update_sentiments_splits_basic_shortfalls_across_desires() {
        let mut pop = make_pop();
        let mut met = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        met.satisfaction = 8.0;
        let unmet = desire(2, vec![DesireTarget::new(2, DesireTargetType::Consume, 1.0)], 4.0);
        pop.desires[0].push(met);
        pop.desires[0].push(unmet);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.02 / 1.04);
        near(pop.sentiment.fear(), 0.02 / 1.04);
        near(pop.sentiment.contentment(), 1.0 / 1.04);
    }

    #[test]
    fn update_sentiments_lets_common_satisfaction_pass_one_level() {
        let mut pop = make_pop();
        let mut common = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        common.satisfaction = 4.0;
        common.effect.push(DesireEffect::Satisfaction(0.5, true));
        pop.desires[1].push(common);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 1.03 / 1.03);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sentiment.hope(), 0.0);
    }

    #[test]
    fn update_sentiments_counts_each_luxury_level() {
        let mut pop = make_pop();
        for id in [1, 2] {
            let mut luxury = desire(id, vec![DesireTarget::new(id, DesireTargetType::Consume, 1.0)], 4.0);
            luxury.satisfaction = 8.0;
            pop.desires[2].push(luxury);
        }

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.02 / 1.04);
        near(pop.sentiment.happiness(), 0.02 / 1.04);
        near(pop.sentiment.contentment(), 1.0 / 1.04);
    }

    #[test]
    fn update_sentiments_adds_stored_satisfaction_on_its_tier() {
        let mut pop = make_pop();
        pop.desires[1].push(desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0));
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 1, amount: 1.5 });
        pop.stored_effects.push(PopEffect::Birthrate(0.01));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 1.03 / 1.03);
        assert_eq!(
            pop.stored_effects,
            vec![
                PopEffect::Satisfaction { tier: 1, amount: 1.5 },
                PopEffect::Birthrate(0.01),
            ]
        );
    }

    #[test]
    fn update_sentiments_records_living_before_it_can_shift() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sol_samples.len(), 1);
        near(pop.sol_samples[0], 1.0);
        assert_eq!(pop.recorded_living(), Some(1.0));
    }

    #[test]
    fn update_sentiments_moves_hope_and_happiness_from_a_rising_living() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(0.0);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.25 / 1.50);
        near(pop.sentiment.happiness(), 0.25 / 1.50);
        near(pop.sentiment.contentment(), 1.0 / 1.50);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);
    }

    #[test]
    fn update_sentiments_moves_anger_and_fear_from_a_falling_living() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(2.0);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.25 / 1.50);
        near(pop.sentiment.fear(), 0.25 / 1.50);
        near(pop.sentiment.contentment(), 1.0 / 1.50);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.happiness(), 0.0);
    }

    #[test]
    fn update_sentiments_lets_a_rising_living_outweigh_wealth() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(0.0);
        pop.property.insert(1, PopPRow::new(10.0));
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.35 / 1.60);
        near(pop.sentiment.happiness(), 0.25 / 1.60);
        near(pop.sentiment.contentment(), 1.0 / 1.60);
    }

    #[test]
    fn update_sentiments_drops_the_oldest_living_sample() {
        let mut pop = make_pop();
        pop.sol_samples = VecDeque::from([0.0, 1.0, 1.0, 1.0, 1.0]);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.05 / 1.10);
        near(pop.sentiment.happiness(), 0.05 / 1.10);
        near(pop.sentiment.contentment(), 1.0 / 1.10);
        assert_eq!(pop.sol_samples.len(), 5);
        assert!(pop.sol_samples.iter().all(|sample| (sample - 1.0).abs() < 1e-9));
    }

    #[test]
    fn update_sentiments_skips_an_infinite_living() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(1.0);

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sol_samples, VecDeque::from([1.0]));
    }

    #[test]
    fn update_sentiments_divides_wealth_by_households_and_skips_time() {
        let mut pop = make_pop();
        pop.demographics.household.count = 5.0;
        pop.property.insert(TIME, PopPRow::new(100.0));
        pop.property.insert(1, PopPRow::new(10.0));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.02 / 1.02);
        near(pop.sentiment.contentment(), 1.0 / 1.02);
        assert_eq!(pop.sentiment.fear(), 0.0);
    }

    #[test]
    fn update_sentiments_leaves_an_untradeable_good_out_of_wealth() {
        // Ten of good 1 is wealth. Ten of good 2, listed untradeable, is not.
        let mut pop = make_pop();
        pop.demographics.household.count = 5.0;
        pop.property.insert(1, PopPRow::new(10.0));
        pop.property.insert(2, PopPRow::new(1000.0));
        pop.savings.insert(2, 1000.0);
        near(pop.wealth_per_household(None, &[2]), 2.0);
        near(pop.wealth_per_household(None, &[]), 2.0 + 400.0);
        pop.update_sentiments(None, &[2]);
        near(pop.sentiment.hope(), 0.02 / 1.02);
    }

    #[test]
    fn update_sentiments_moves_fear_from_negative_wealth() {
        let mut pop = make_pop();
        pop.savings.insert(1, -10.0);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.fear(), 0.10 / 1.10);
        near(pop.sentiment.contentment(), 1.0 / 1.10);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.anger(), 0.0);
    }

    #[test]
    fn update_sentiments_skips_wealth_when_there_are_no_households() {
        let mut pop = make_pop();
        pop.demographics.household.count = 0.0;
        pop.property.insert(1, PopPRow::new(10.0));

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sentiment.hope(), 0.0);
    }

    #[test]
    fn update_sentiments_reduces_basic_unmet_by_stored_satisfaction() {
        let mut pop = make_pop();
        pop.desires[0].push(desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0));
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 0, amount: 0.5 });

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.02 / 1.04);
        near(pop.sentiment.fear(), 0.02 / 1.04);
        near(pop.sentiment.contentment(), 1.0 / 1.04);
        assert_eq!(
            pop.stored_effects,
            vec![PopEffect::Satisfaction { tier: 0, amount: 0.5 }]
        );
    }

    #[test]
    fn update_sentiments_lets_stored_basic_satisfaction_clear_the_gap() {
        let mut pop = make_pop();
        pop.desires[0].push(desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0));
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 0, amount: 1.5 });

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);
        assert_eq!(
            pop.stored_effects,
            vec![PopEffect::Satisfaction { tier: 0, amount: 1.5 }]
        );
    }

    #[test]
    fn update_sentiments_deepens_basic_unmet_with_a_satisfaction_malus() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.effect.push(DesireEffect::Satisfaction(0.5, false));
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.06 / 1.12);
        near(pop.sentiment.fear(), 0.06 / 1.12);
        near(pop.sentiment.contentment(), 1.0 / 1.12);
    }

    #[test]
    fn update_sentiments_leaves_a_met_basic_bonus_alone() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        basic.effect.push(DesireEffect::Satisfaction(0.5, true));
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.happiness(), 0.0);
        assert_eq!(pop.sentiment.anger(), 0.0);
    }

    #[test]
    fn update_sentiments_shows_common_satisfaction_above_one_level() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::even();
        let mut common = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        common.satisfaction = 4.0;
        common.effect.push(DesireEffect::Satisfaction(0.5, true));
        pop.desires[1].push(common);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 0.35 / 1.03);
        near(pop.sentiment.happiness(), 0.17 / 1.03);
        near(pop.sentiment.hope(), 0.17 / 1.03);
        near(pop.sentiment.anger(), 0.17 / 1.03);
        near(pop.sentiment.fear(), 0.17 / 1.03);
    }

    #[test]
    fn update_sentiments_adds_luxury_bonus_levels() {
        let mut pop = make_pop();
        let mut luxury = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        luxury.satisfaction = 8.0;
        luxury.effect.push(DesireEffect::Satisfaction(0.5, true));
        pop.desires[2].push(luxury);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.03 / 1.06);
        near(pop.sentiment.happiness(), 0.03 / 1.06);
        near(pop.sentiment.contentment(), 1.0 / 1.06);
    }

    #[test]
    fn update_sentiments_ignores_a_negative_common_level() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::even();
        let mut common = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        common.effect.push(DesireEffect::Satisfaction(0.5, false));
        pop.desires[1].push(common);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 0.32);
        near(pop.sentiment.happiness(), 0.17);
        near(pop.sentiment.anger(), 0.17);
        near(pop.sentiment.fear(), 0.17);
        near(pop.sentiment.hope(), 0.17);
    }

    #[test]
    fn update_sentiments_counts_stored_satisfaction_on_an_empty_tier() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::even();
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 1, amount: 1.5 });

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 0.35 / 1.03);
        near(pop.sentiment.happiness(), 0.17 / 1.03);
        near(pop.sentiment.hope(), 0.17 / 1.03);
        assert!(pop.sol_samples.is_empty());
        assert_eq!(
            pop.stored_effects,
            vec![PopEffect::Satisfaction { tier: 1, amount: 1.5 }]
        );
    }

    #[test]
    fn update_sentiments_adds_nothing_when_living_matches_the_average() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(1.0);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sol_samples, VecDeque::from([1.0, 1.0]));
    }

    #[test]
    fn update_sentiments_adds_the_living_shift_again_on_the_next_day() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(0.0);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);
        pop.update_sentiments(None, &[]);

        let carried_hope = 0.25 / 1.50;
        let carried_contentment = 1.0 / 1.50;
        let hope = carried_hope * (1.0 - 0.15) + 0.125;
        let contentment = carried_contentment + 0.15 * carried_hope * 2.0;
        let mass = hope + hope + contentment;
        near(pop.sentiment.hope(), hope / mass);
        near(pop.sentiment.happiness(), hope / mass);
        near(pop.sentiment.contentment(), contentment / mass);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sol_samples, VecDeque::from([0.0, 1.0, 1.0]));
    }

    #[test]
    fn update_sentiments_lets_a_falling_living_outweigh_unmet_basic() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(1.0);
        pop.desires[0].push(desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.29 / 1.58);
        near(pop.sentiment.fear(), 0.29 / 1.58);
        near(pop.sentiment.contentment(), 1.0 / 1.58);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.happiness(), 0.0);
    }

    #[test]
    fn update_sentiments_pulls_a_larger_share_harder_toward_contentment() {
        let mut far = make_pop();
        far.sentiment = Sentiment::from_parts(0.0, 0.2, 0.8, 0.0, 0.0);
        let mut near_pop = make_pop();
        near_pop.sentiment = Sentiment::from_parts(0.0, 0.8, 0.2, 0.0, 0.0);

        far.update_sentiments(None, &[]);
        near_pop.update_sentiments(None, &[]);

        near(far.sentiment.anger(), 0.68);
        near(far.sentiment.contentment(), 0.32);
        near(near_pop.sentiment.anger(), 0.17);
        near(near_pop.sentiment.contentment(), 0.83);
    }

    #[test]
    fn update_sentiments_pulls_again_when_the_cause_is_gone() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::from_parts(0.0, 0.0, 1.0, 0.0, 0.0);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.85);
        near(pop.sentiment.contentment(), 0.15);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.happiness(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.7225);
        near(pop.sentiment.contentment(), 0.2775);
    }
}

#[cfg(test)]
mod offer_scale_should {
    use super::*;
    use crate::game::config::PopConfig;
    use crate::game::pop_property::PopPRow;

    const GRAIN: usize = 3;
    const COIN: usize = 1;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn offer(good: usize, amount: f64) -> SellOffer {
        SellOffer {
            seller: Actor::Pop(7),
            good,
            amount,
        }
    }

    /// Posts `amount` grain, sells `sold` of it, and reviews the day.
    fn day(pop: &mut Pop, amount: f64, sold: f64) -> f64 {
        let config = PopConfig::default();
        let mut offers = vec![offer(GRAIN, amount)];
        pop.scale_offers(&mut offers, &[COIN, TIME]);
        pop.property.entry(GRAIN).or_default().sold = sold;
        pop.review_offers(&config);
        pop.clear_sold();
        offers[0].amount
    }

    #[test]
    fn halve_the_offer_after_three_days_that_sold_under_half() {
        let mut pop = Pop::new(7);
        pop.property.insert(GRAIN, PopPRow::new(100.0));
        near(day(&mut pop, 100.0, 10.0), 100.0);
        near(day(&mut pop, 100.0, 10.0), 100.0);
        near(day(&mut pop, 100.0, 10.0), 100.0);
        // The window sold 30 of 300, so the next offer is half.
        near(day(&mut pop, 100.0, 40.0), 50.0);
        near(day(&mut pop, 100.0, 40.0), 50.0);
        near(day(&mut pop, 100.0, 40.0), 50.0);
        // That window sold 120 of 150, so the scale doubles back to 1.
        near(day(&mut pop, 100.0, 0.0), 100.0);
        assert!(pop.offer_records[&GRAIN].scale == 1.0);
    }

    #[test]
    fn stop_at_the_lowest_scale_and_drop_a_record_back_at_one() {
        let mut pop = Pop::new(7);
        for _ in 0..30 {
            day(&mut pop, 100.0, 0.0);
        }
        near(pop.offer_records[&GRAIN].scale, PopConfig::default().offer_scale_min);
        near(day(&mut pop, 100.0, 0.0), 1.0);

        let mut pop = Pop::new(7);
        for _ in 0..3 {
            day(&mut pop, 100.0, 100.0);
        }
        assert!(!pop.offer_records.contains_key(&GRAIN));
    }

    #[test]
    fn leave_exempt_goods_and_other_sellers_whole() {
        let mut pop = Pop::new(7);
        pop.offer_records.insert(COIN, OfferRecord { scale: 0.5, ..OfferRecord::default() });
        pop.offer_records.insert(GRAIN, OfferRecord { scale: 0.5, ..OfferRecord::default() });
        let mut offers = vec![
            offer(COIN, 10.0),
            offer(GRAIN, 10.0),
            SellOffer { seller: Actor::Pop(8), good: GRAIN, amount: 10.0 },
        ];
        pop.scale_offers(&mut offers, &[COIN]);
        near(offers[0].amount, 10.0);
        near(offers[1].amount, 5.0);
        near(offers[2].amount, 10.0);
        near(pop.offer_records[&GRAIN].last_offered, 5.0);
        // An exempt offer is recorded whole, for the visualizer.
        near(pop.offer_records[&COIN].last_offered, 10.0);
    }
}

#[cfg(test)]
mod judge_craft_should {
    use super::{judge_craft, CraftVerdict};
    use crate::game::config::PopConfig;

    /// Adds `days` of (`made`, `sold`) to `window` with 8 steps and a hold
    /// vote, and returns the last answer.
    fn run(window: &mut Vec<(f64, f64)>, days: usize, made: f64, sold: f64, floor: i32) -> (i32, i32, CraftVerdict) {
        let config = PopConfig::default();
        let mut last = (8, 0, CraftVerdict::Open);
        for _ in 0..days {
            last = judge_craft(window, &config, (made, sold, 100.0), false, (8, 0), floor);
        }
        last
    }

    #[test]
    fn trim_a_quarter_of_the_gap_to_sales_after_a_window_that_sold_under_half() {
        let mut window = Vec::new();
        // Two days are not a full window.
        assert_eq!(run(&mut window, 2, 10.0, 1.0, 0), (8, 0, CraftVerdict::Open));
        // The third day judges 3 sold of 30 made: none of the 8 steps sold,
        // so a quarter of the gap of 8 goes.
        assert_eq!(run(&mut window, 1, 10.0, 1.0, 0), (6, 0, CraftVerdict::Cut));
        assert!(window.is_empty());
        // Selling 40% sold 3 of 8 steps. A quarter of the gap of 5 rounds up
        // to 2 steps.
        assert_eq!(run(&mut window, 3, 10.0, 4.0, 0), (6, 0, CraftVerdict::Cut));
    }

    #[test]
    fn step_up_after_a_window_that_sold_well() {
        let mut window = Vec::new();
        assert_eq!(run(&mut window, 3, 10.0, 9.0, 0), (8, 1, CraftVerdict::Sold));
        // Selling between the two shares leaves the vote alone.
        assert_eq!(run(&mut window, 3, 10.0, 6.0, 0), (8, 0, CraftVerdict::Open));
    }

    #[test]
    fn keep_the_floor_and_skip_days_with_nothing_made_or_sold() {
        let config = PopConfig::default();
        let mut window = Vec::new();
        for _ in 0..3 {
            judge_craft(&mut window, &config, (0.0, 0.0, 0.0), false, (1, 0), 1);
        }
        assert!(window.is_empty());
        let mut last = (1, 0, CraftVerdict::Open);
        for _ in 0..3 {
            last = judge_craft(&mut window, &config, (5.0, 0.0, 5.0), false, (1, 0), 1);
        }
        // One step is the floor, so the cut keeps it.
        assert_eq!(last, (1, 0, CraftVerdict::Cut));
        // With no floor the last step goes and the time returns to subsistence.
        for _ in 0..3 {
            last = judge_craft(&mut window, &config, (5.0, 0.0, 5.0), false, (1, 0), 0);
        }
        assert_eq!(last, (0, 0, CraftVerdict::Cut));
        // Sales with nothing made do not judge the line while a pile is left.
        for _ in 0..3 {
            last = judge_craft(&mut window, &config, (0.0, 2.0, 10.0), false, (0, 0), 0);
        }
        assert_eq!(last, (0, 0, CraftVerdict::Open));
        // Selling down past what is left counts as selling well.
        for _ in 0..3 {
            last = judge_craft(&mut window, &config, (0.0, 2.0, 4.0), false, (0, 0), 0);
        }
        assert_eq!(last, (0, 1, CraftVerdict::Sold));
    }
}

#[cfg(test)]
mod split_priced_goods_should {
    use super::*;
    use crate::game::good::Good;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::job::{Job, JobLine};
    use crate::game::market::{Market, MarketGood};
    use crate::game::pop_property::PopPRow;
    use crate::game::scalingfactor::ScalingFactor;
    use crate::game::util::{HashMap, HashSet};

    const GRAIN: usize = 2;
    const BREAD: usize = 3;

    fn food() -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![
                DesireTarget::new(GRAIN, DesireTargetType::Consume, 1.0),
                DesireTarget::new(BREAD, DesireTargetType::Consume, 2.0),
            ],
            amount: 3.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn plain(id: usize) -> Good {
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 1.0,
            tags: HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        }
    }

    fn world() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(BREAD, plain(BREAD));
        factuals
    }

    /// Grain and bread priced as given; bread offered when `offered` is above 0.
    fn market(grain: f64, bread: f64, offered: f64) -> Market {
        let mut market = Market::new(1);
        market.set_amv(GRAIN, grain);
        market.set_amv(BREAD, bread);
        market.goods.insert(BREAD, MarketGood { offered, ..MarketGood::new() });
        market
    }

    fn grain_holder() -> Pop {
        let mut pop = Pop::new(1);
        pop.job = Job::new([
            JobLine::new(0, Some(0.0), Vec::new()),
            JobLine::new(0, Some(0.0), Vec::new()),
        ]);
        pop.desires[0].push(food());
        pop.property.insert(GRAIN, PopPRow::new(3.0));
        pop
    }

    fn reserved(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.reserved).unwrap_or(0.0)
    }

    #[test]
    fn flag_a_good_when_an_offered_good_costs_under_the_share() {
        // Bread costs 0.5 per satisfaction, grain 1.0.
        assert_eq!(dear_targets(&food(), &world(), &market(1.0, 1.0, 5.0)), vec![true, false]);
        // Grain at 0.6: bread at 0.5 is above 0.8 of it.
        assert_eq!(dear_targets(&food(), &world(), &market(0.6, 1.0, 5.0)), vec![false, false]);
        // Bread not offered yesterday: nothing is dear.
        assert_eq!(dear_targets(&food(), &world(), &market(1.0, 1.0, 0.0)), vec![false, false]);
    }

    #[test]
    fn offer_held_grain_when_bread_is_cheaper() {
        let factuals = world();
        let mut kept = grain_holder();
        kept.split_priced_goods(&factuals, None);
        assert!(reserved(&kept, GRAIN) > 0.0);

        let mut swapped = grain_holder();
        let offers = swapped.split_priced_goods(&factuals, Some(&market(1.0, 1.0, 5.0)));
        assert_eq!(reserved(&swapped, GRAIN), 0.0);
        let grain = offers.iter().find(|offer| offer.good == GRAIN).map_or(0.0, |offer| offer.amount);
        assert!((grain - 3.0).abs() < 1e-9, "{grain}");

        // Dear bread keeps the grain.
        let mut dear = grain_holder();
        dear.split_priced_goods(&factuals, Some(&market(1.0, 4.0, 5.0)));
        assert!((reserved(&dear, GRAIN) - reserved(&kept, GRAIN)).abs() < 1e-9);
    }
}

#[cfg(test)]
mod offer_index_should {
    use super::{OfferIndex, SellOffer};
    use crate::game::actor::Actor;

    #[test]
    fn list_offers_in_the_order_a_scan_meets_them() {
        // Positions by good and by seller match a scan of the whole list,
        // also after offers are appended between lookups.
        let mut offers: Vec<SellOffer> = (0..40)
            .map(|at| SellOffer { seller: Actor::Pop(at % 7), good: at % 4, amount: 1.0 })
            .collect();
        let mut index = OfferIndex::default();
        index.sync(&offers);
        offers.push(SellOffer { seller: Actor::Firm(3), good: 2, amount: 2.0 });
        offers.push(SellOffer { seller: Actor::Pop(1), good: 5, amount: 2.0 });
        index.sync(&offers);
        for good in 0..6 {
            let scan: Vec<usize> = (0..offers.len()).filter(|&at| offers[at].good == good).collect();
            assert_eq!(index.of_good(good), scan.as_slice());
            for seller in (0..7).map(Actor::Pop).chain([Actor::Firm(3)]) {
                let scan: Vec<usize> =
                    (0..offers.len()).filter(|&at| offers[at].good == good && offers[at].seller == seller).collect();
                assert_eq!(index.of_seller(seller, good), scan.as_slice());
            }
        }
        // A shorter list is indexed again from the start.
        offers.truncate(3);
        index.sync(&offers);
        assert_eq!(index.of_good(0), &[0]);
        assert!(index.of_good(5).is_empty());
    }
}

#[cfg(test)]
mod luxury_save_days_should {
    use super::luxury_save_days;
    use crate::game::config::PopConfig;
    use crate::game::market::{Market, OwnershipSubject};

    #[test]
    fn step_one_day_a_level_for_an_owner_and_two_for_another_pop() {
        let mut market = Market::new(1);
        market.firms.insert(1);
        market.issue_ownership(OwnershipSubject::Firm(1), 1, 1.0);
        let config = PopConfig::default();
        assert_eq!(luxury_save_days(&market, &config, 1, 1.0), 5.0);
        assert_eq!(luxury_save_days(&market, &config, 1, 3.0), 7.0);
        assert_eq!(luxury_save_days(&market, &config, 2, 3.0), 9.0);
    }
}

#[cfg(test)]
mod durable_inputs_should {
    use super::*;
    use crate::game::good::Good;
    use crate::game::process::ProcessOutput;

    const LABOR: usize = 4;
    const TOOL: usize = 6;
    const LAND: usize = 7;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn good(id: usize, decay_rate: f64) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 0.0,
            tags: HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        }
    }

    /// A recipe that spends one labor and uses `tools` tools a run, with a
    /// land factor when `land` is set.
    fn recipe(id: usize, tools: f64, land: bool) -> Process {
        let mut process = Process::new(id, "work", 0)
            .with_input(ProcessInput::new(LABOR, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(9, 1.0, false));
        if tools > 0.0 {
            process = process.with_input(ProcessInput::new(TOOL, tools, false, InputType::Capital, false));
        }
        if land {
            process = process.with_input(ProcessInput::new(LAND, 1.0, false, InputType::Factor, false));
        }
        process
    }

    #[test]
    fn cut_runs_to_the_held_capital_and_leave_the_rest_for_the_next_line() {
        // Four tools at two a run cover two of three runs and are all used,
        // so a second line on the same tool runs none.
        let mut held = [(TOOL, 4.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        near(durable_runs(&recipe(1, 2.0, false), 3.0, &mut held), 2.0);
        near(held[&TOOL], 0.0);
        near(durable_runs(&recipe(2, 1.0, false), 1.0, &mut held), 0.0);
        // A worn tool covers the share of a run it holds.
        let mut held = [(TOOL, 0.5)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        near(durable_runs(&recipe(1, 1.0, false), 1.0, &mut held), 0.5);
        // A recipe with no durable input keeps all its runs.
        near(durable_runs(&recipe(3, 0.0, false), 2.5, &mut HashMap::default()), 2.5);
    }

    #[test]
    fn need_any_of_a_factor_for_every_run_and_keep_it() {
        let mut held = [(LAND, 0.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        near(durable_runs(&recipe(1, 0.0, true), 3.0, &mut held), 0.0);
        let mut held = [(LAND, 0.5)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        near(durable_runs(&recipe(1, 0.0, true), 3.0, &mut held), 3.0);
        near(held[&LAND], 0.5);
    }

    #[test]
    fn order_needs_most_durable_first_and_keep_ties_in_order() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(LABOR, good(LABOR, 1.0));
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        factuals.goods.insert(LAND, good(LAND, 0.0));
        factuals.goods.insert(8, good(8, 0.2));
        let mut needs = vec![(LABOR, 1.0), (99, 1.0), (8, 1.0), (LAND, 1.0), (TOOL, 1.0)];
        sort_durable_first(&mut needs, &factuals);
        let order: Vec<usize> = needs.iter().map(|&(good, _)| good).collect();
        assert_eq!(order, vec![LAND, TOOL, 8, LABOR, 99]);
    }

    #[test]
    fn round_a_lasting_buffer_down_to_whole_units_and_never_under_the_need() {
        // A lasting good bought whole adds only whole units.
        near(buffer_target(1.0, 0.51, 1.0, true), 1.0);
        near(buffer_target(4.0, 0.51, 1.0, true), 6.0);
        // Other goods keep the share and the buy rounds it up.
        near(buffer_target(4.0, 0.01, 1.0, false), 4.04);
        // A currency step does not round.
        near(buffer_target(1.0, 0.51, 0.001, true), 1.51);
        near(buffer_target(2.0, -1.0, 1.0, true), 2.0);
    }
}

#[cfg(test)]
mod optional_efficiency_should {
    use super::*;
    use crate::game::job::{Job, JobLine};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};

    /// A tool of efficiency 1.
    const STEEL: usize = 20;
    /// A tool of efficiency 1.5.
    const MACHINE: usize = 21;
    /// Good the recipe spends.
    const INPUT: usize = 10;
    /// Good the recipe makes.
    const OUTPUT: usize = 1;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// One input makes two output, so an iteration's margin is 1 at price 1.
    fn recipe() -> Process {
        Process::new(1, "make", 0)
            .with_input(ProcessInput::new(INPUT, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(OUTPUT, 2.0, false))
    }

    /// An optional tool slot of steel at 1 and machine tools at 1.5, with
    /// `effect`.
    fn tools(kind: InputType, amount: f64, effect: InputEffect) -> ProcessInput {
        ProcessInput::new(STEEL, amount, false, kind, true)
            .with_bucket(vec![STEEL, MACHINE])
            .with_efficiency(vec![1.0, 1.5])
            .with_optional(effect)
    }

    #[test]
    fn scale_an_output_bonus_by_the_serving_members_efficiency() {
        // An output bonus of 0.5 on a run of 2 adds 1 at efficiency 1 and
        // 0.75 of the run, 1.5, at efficiency 1.5.
        let process = recipe().with_input(tools(InputType::Capital, 1.0, InputEffect::Output(0.5)));
        let slot = process.get_input(STEEL).unwrap();
        near(optional_gain(&process, slot, STEEL, None), 1.0);
        near(optional_gain(&process, slot, MACHINE, None), 1.5);
    }

    #[test]
    fn scale_throughput_input_and_extra_output_the_same_way() {
        // Throughput 0.2 lifts output and input cost together: a run of 2
        // for 1 gains 0.2 at efficiency 1 and 0.3 at 1.5.
        let process = recipe().with_input(tools(InputType::Capital, 1.0, InputEffect::Throughput(0.2)));
        let slot = process.get_input(STEEL).unwrap();
        near(optional_gain(&process, slot, STEEL, None), 0.2);
        near(optional_gain(&process, slot, MACHINE, None), 0.3);
        // An input cut of 0.2 saves 0.2 of the 1 spent, and 0.3 at 1.5.
        let process = recipe().with_input(tools(InputType::Capital, 1.0, InputEffect::Input(0.2)));
        let slot = process.get_input(STEEL).unwrap();
        near(optional_gain(&process, slot, STEEL, None), 0.2);
        near(optional_gain(&process, slot, MACHINE, None), 0.3);
        // Extra output of 2 at price 1 is worth 2, and 3 at 1.5.
        let process = recipe().with_input(tools(InputType::Capital, 1.0, InputEffect::ExtraOutput(OUTPUT, 2.0)));
        let slot = process.get_input(STEEL).unwrap();
        near(optional_gain(&process, slot, STEEL, None), 2.0);
        near(optional_gain(&process, slot, MACHINE, None), 3.0);
    }

    #[test]
    fn leave_one_good_slots_and_slots_with_no_effect_unscaled() {
        // A one-good slot has no efficiency to scale by.
        let single = recipe().with_input(
            ProcessInput::new(STEEL, 1.0, false, InputType::Capital, true).with_optional(InputEffect::Output(0.5)),
        );
        near(optional_gain(&single, single.get_input(STEEL).unwrap(), STEEL, None), 1.0);
        // A bucket with no effect gives no gain at either member, only its cost.
        let idle = recipe().with_input(
            ProcessInput::new(STEEL, 0.4, false, InputType::Destroyed, true)
                .with_bucket(vec![STEEL, MACHINE])
                .with_efficiency(vec![1.0, 1.5]),
        );
        let slot = idle.get_input(STEEL).unwrap();
        near(optional_gain(&idle, slot, STEEL, None), -0.4);
        near(optional_gain(&idle, slot, MACHINE, None), -0.4);
    }

    #[test]
    fn keep_an_optional_when_the_serving_member_earns_its_cost() {
        // The tool is spent: 1.2 a use. Steel adds 1, so it does not keep
        // its value. Machine tools add 1.5, so they do. With no member
        // named the slot is judged by its current good, steel.
        let process = recipe().with_input(tools(InputType::Destroyed, 1.2, InputEffect::Output(0.5)));
        let slot = process.get_input(STEEL).unwrap();
        assert!(!optional_keeps_value_by(&process, slot, STEEL, None));
        assert!(optional_keeps_value_by(&process, slot, MACHINE, None));
        assert!(!optional_keeps_value(&process, slot, None));
    }

    #[test]
    fn reserve_the_optional_by_the_member_the_pop_holds() {
        // Same recipe. A pop holding only machine tools reserves them for
        // two iterations, and one holding only steel reserves none.
        let process = recipe().with_input(tools(InputType::Destroyed, 1.2, InputEffect::Output(0.5)));
        let mut factuals = Factuals::new();
        factuals.processes.insert(1, process);
        let reserved = |held: usize| {
            let mut pop = Pop::new(1);
            pop.job = Job::new([JobLine::new(1, Some(2.0), vec![STEEL, MACHINE]), JobLine::new(0, Some(0.0), Vec::new())]);
            pop.property.insert(INPUT, PopPRow::new(10.0));
            pop.property.insert(held, PopPRow::new(10.0));
            pop.split_goods_sale_reserve(&factuals);
            pop.property[&held].reserved
        };
        near(reserved(MACHINE), 2.4);
        near(reserved(STEEL), 0.0);
    }
}

#[cfg(test)]
mod midday_bid_bump_should {
    use super::*;
    use crate::game::actor::Actor;
    use crate::game::firm::{Firm, FirmPRow, ProductionLine};
    use crate::game::pop_property::PopPRow;
    use rand::SeedableRng;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::good::{Good, GoodTag};
    use crate::game::process::ProcessOutput;

    const COIN: usize = 1;
    const GRAIN: usize = 2;
    const BREAD: usize = 3;
    const LABOR: usize = 4;
    const BEER: usize = 5;
    const BAKE: usize = 10;
    const BREW: usize = 11;
    const TOAST: usize = 12;

    fn near(left: f64, right: f64) {
        assert!((left - right).abs() < 1e-6, "{left} != {right}");
    }

    /// Coin, grain at 0.10, bread at 1.00, labor at 1.00 and beer at 1.00.
    /// Deals are on, on a tick of 0.01, with no random draws.
    fn world() -> (Factuals, Market) {
        let mut factuals = Factuals::new();
        for id in [COIN, GRAIN, BREAD, LABOR, BEER] {
            factuals.goods.insert(id, Good {
                id,
                name: format!("good {id}"),
                class: None,
                decay_rate: 0.0,
                wear_rate: 0.0,
                decay_result: HashMap::default(),
                mass: 1.0,
                volume: 1.0,
                tags: HashSet::default(),
                categories: vec![],
                storage: Default::default(),
            });
        }
        factuals.goods.get_mut(&COIN).unwrap().tags.insert(GoodTag::Money);
        factuals.config.deal.enabled = true;
        factuals.config.deal.random_tries = 0;
        factuals.config.market.price_tick = 0.01;
        // Bake: 1 grain into 2 bread. Break-even for grain is 2.00.
        let bake = Process::new(BAKE, "bake", 0)
            .with_input(ProcessInput::new(GRAIN, 1.0, true, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, true));
        // Brew: 2 labor into 10 beer. Break-even for labor is 5.00.
        let brew = Process::new(BREW, "brew", 0)
            .with_input(ProcessInput::new(LABOR, 2.0, true, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BEER, 10.0, true));
        factuals.processes.insert(BAKE, bake);
        factuals.processes.insert(BREW, brew);
        // Toast: 1 bread into 2 beer. Break-even for bread is 2.00.
        let toast = Process::new(TOAST, "toast", 0)
            .with_input(ProcessInput::new(BREAD, 1.0, true, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BEER, 2.0, true));
        factuals.processes.insert(TOAST, toast);
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.set_amv(COIN, 1.0);
        market.set_amv(GRAIN, 0.10);
        market.set_amv(BREAD, 1.00);
        market.set_amv(LABOR, 1.00);
        market.set_amv(BEER, 1.00);
        (factuals, market)
    }

    fn pop_with(id: usize, coin: f64) -> Pop {
        let mut pop = Pop::new(id);
        pop.property.insert(COIN, PopPRow::new(coin));
        pop
    }

    fn coin_of(pop: &Pop) -> f64 {
        pop.property.get(&COIN).map_or(0.0, |row| row.quantity)
    }

    fn held(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map_or(0.0, |row| row.quantity)
    }

    /// A craft baker, pop 1, bidding 0.10 for grain, and pop 2 offering
    /// `stock` grain at `ask`.
    fn baker_and_seller(ask: f64, stock: f64, coin: f64) -> (Vec<Pop>, Market, Vec<SellOffer>) {
        let (_, mut market) = world();
        let mut baker = pop_with(1, coin);
        baker.job = Job::new([JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(0, Some(0.0), Vec::new())]);
        baker.deal.bid_abs.insert(GRAIN, 0.10);
        let mut seller = pop_with(2, 0.0);
        seller.property.insert(GRAIN, PopPRow::new(stock));
        market.deal_asks.insert((Actor::Pop(2), GRAIN), ask);
        let offers = vec![SellOffer { seller: Actor::Pop(2), good: GRAIN, amount: stock }];
        (vec![baker, seller], market, offers)
    }

    fn shop(pops: &mut [Pop], market: &Market, factuals: &Factuals, offers: &mut Vec<SellOffer>) -> ShopBook {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        buy_from_offers(pops, &mut [], market, factuals, offers, &mut rng)
    }

    #[test]
    fn bump_a_craft_pop_priced_out_of_a_profitable_input() {
        let (factuals, _) = world();
        let (mut pops, market, mut offers) = baker_and_seller(0.50, 5.0, 10.0);
        let book = shop(&mut pops, &market, &factuals, &mut offers);
        // Bumped to 0.51, met at 0.51 (the midpoint rounded to the tick).
        near(held(&pops[0], GRAIN), 1.0);
        near(coin_of(&pops[0]), 10.0 - 0.51);
        near(coin_of(&pops[1]), 0.51);
        near(coin_of(&pops[0]) + coin_of(&pops[1]), 10.0);
        // The filled take leaves no priced-out record or refusal behind.
        assert_eq!(book.deal.priced_out_takes, 0);
        assert!(book.deal.priced_out.is_empty());
        assert!(book.deal.refused.is_empty());
        assert!(book.deal.seller_gaps.is_empty());
        // Only the meeting that filled is counted; the priced-out try is taken back.
        assert_eq!(book.deal.tries.iter().sum::<u64>(), 1, "{:?}", book.deal.tries);
        assert_eq!(book.deal.misses.iter().sum::<u64>(), 0, "{:?}", book.deal.misses);
        let outcome = book.deal.outcomes[&(Actor::Pop(1), GRAIN)];
        assert!(outcome.bought && !outcome.raise && outcome.gap.is_none());
        // Day-only: the stored bid is untouched by the bump.
        near(pops[0].deal.bid_abs[&GRAIN], 0.10);
        // The bought grain bakes.
        pops[0].produce(&factuals);
        near(held(&pops[0], BREAD), 2.0);
        near(held(&pops[0], GRAIN), 0.0);
    }

    #[test]
    fn keep_a_craft_pop_priced_out_when_the_ask_is_past_break_even() {
        let (factuals, _) = world();
        // Grain at 2.50 is past the 2.00 break-even.
        let (mut pops, market, mut offers) = baker_and_seller(2.50, 5.0, 10.0);
        let book = shop(&mut pops, &market, &factuals, &mut offers);
        near(held(&pops[0], GRAIN), 0.0);
        near(coin_of(&pops[0]), 10.0);
        assert_eq!(book.deal.priced_out_takes, 1);
        assert!(book.deal.refused.contains(&(Actor::Pop(2), GRAIN)));
        assert!(book.deal.outcomes[&(Actor::Pop(1), GRAIN)].raise);
    }

    #[test]
    fn keep_a_craft_pop_priced_out_when_its_coin_cannot_pay_the_ask() {
        let (factuals, _) = world();
        let (mut pops, market, mut offers) = baker_and_seller(0.50, 5.0, 0.3);
        let book = shop(&mut pops, &market, &factuals, &mut offers);
        near(held(&pops[0], GRAIN), 0.0);
        near(coin_of(&pops[0]), 0.3);
        assert_eq!(book.deal.priced_out_takes, 1);
    }

    #[test]
    fn leave_a_consumer_buy_priced_out() {
        let (factuals, _) = world();
        let (_, mut market) = world();
        // Pop 1 wants bread to eat, bids 0.50, and bread asks 0.80. It also
        // runs a toast line that turns bread into beer at a profit, idle
        // today, so its break-even for bread is high: only a recipe-input
        // take may bump, and a desire buy must stay priced out.
        let mut buyer = pop_with(1, 10.0);
        buyer.job = Job::new([JobLine::new(TOAST, Some(0.0), Vec::new()), JobLine::new(0, Some(0.0), Vec::new())]);
        buyer.deal.bid_abs.insert(BREAD, 0.50);
        buyer.desires[0].push(Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(BREAD, DesireTargetType::Consume, 1.0)],
            amount: 1.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 1.0,
        });
        let mut seller = pop_with(2, 0.0);
        seller.property.insert(BREAD, PopPRow::new(5.0));
        market.deal_asks.insert((Actor::Pop(2), BREAD), 0.80);
        let mut pops = vec![buyer, seller];
        let mut offers = vec![SellOffer { seller: Actor::Pop(2), good: BREAD, amount: 5.0 }];
        let book = shop(&mut pops, &market, &factuals, &mut offers);
        near(held(&pops[0], BREAD), 0.0);
        near(coin_of(&pops[0]), 10.0);
        assert!(book.deal.priced_out_takes >= 1);
    }

    /// A brewery firm bidding 1.00 for labor, and pop 2 offering 10 labor
    /// at `ask`. Returns the firm, the pops, the market and the offers.
    fn brewery_and_labor(ask: f64, coin: f64) -> (Firm, Vec<Pop>, Market, Vec<SellOffer>) {
        let (_, mut market) = world();
        let mut firm = Firm::new(1, "brewery".into());
        firm.property.insert(COIN, FirmPRow::new().with_quantity(coin));
        firm.add_production_line(ProductionLine { process: BREW, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        firm.deal.bid_abs.insert(LABOR, 1.00);
        let mut worker = pop_with(2, 0.0);
        worker.property.insert(LABOR, PopPRow::new(10.0));
        market.deal_asks.insert((Actor::Pop(2), LABOR), ask);
        let offers = vec![SellOffer { seller: Actor::Pop(2), good: LABOR, amount: 10.0 }];
        (firm, vec![worker], market, offers)
    }

    fn firm_coin(firm: &Firm) -> f64 {
        firm.property.get(&COIN).map_or(0.0, |row| row.quantity)
    }

    fn firm_held(firm: &Firm, good: usize) -> f64 {
        firm.property.get(&good).map_or(0.0, |row| row.quantity)
    }

    fn firm_shop(firm: &mut Firm, pops: &mut [Pop], market: &Market, factuals: &Factuals, offers: &mut Vec<SellOffer>) -> ShopBook {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        firm.market_day(market, factuals, offers, pops, &mut [], &mut [], &mut rng)
    }

    #[test]
    fn bump_a_firm_priced_out_of_labor_under_break_even() {
        let (factuals, _) = world();
        let (mut firm, mut pops, market, mut offers) = brewery_and_labor(2.00, 100.0);
        let book = firm_shop(&mut firm, &mut pops, &market, &factuals, &mut offers);
        let labor = firm_held(&firm, LABOR);
        assert!(labor >= 2.0, "labor {labor}, sought {:?}", book.sought);
        assert!(firm_coin(&firm) < 100.0);
        near(firm_coin(&firm) + coin_of(&pops[0]), 100.0);
        assert_eq!(book.deal.priced_out_takes, 0, "priced out {:?}", book.deal.priced_out);
        assert!(book.deal.refused.is_empty());
        near(firm.deal.bid_abs[&LABOR], 1.00);
        firm.produce(&factuals, Some(&market));
        assert!(firm_held(&firm, BEER) >= 10.0, "beer {}", firm_held(&firm, BEER));
    }

    #[test]
    fn keep_a_firm_priced_out_of_labor_past_break_even() {
        let (factuals, _) = world();
        let (mut firm, mut pops, market, mut offers) = brewery_and_labor(6.00, 100.0);
        let book = firm_shop(&mut firm, &mut pops, &market, &factuals, &mut offers);
        near(firm_held(&firm, LABOR), 0.0);
        near(firm_coin(&firm), 100.0);
        assert!(book.deal.priced_out_takes >= 1);
    }

    #[test]
    fn keep_a_firm_priced_out_of_labor_it_cannot_pay_for() {
        let (factuals, _) = world();
        let (mut firm, mut pops, market, mut offers) = brewery_and_labor(2.00, 1.5);
        let book = firm_shop(&mut firm, &mut pops, &market, &factuals, &mut offers);
        near(firm_held(&firm, LABOR), 0.0);
        near(firm_coin(&firm), 1.5);
        assert!(book.deal.priced_out_takes >= 1);
    }
}
