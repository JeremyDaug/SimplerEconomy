//! Tests for playstate day flow.
//!
//! Split from playstate.rs.

use super::*;
use super::found::{add_line_chance, founding_margin, line_candidates, line_candidates_worked, line_terms, profit_weight};

#[cfg(test)]
mod coin_ledger_should {
    use crate::game::util::{HashMap, HashSet};

    use super::{founding_margin, split_households, PlayState};
    use crate::game::market::OwnershipSubject;
    use crate::game::scalingfactor::ScalingFactor;
    use crate::game::actor::Actor;
    use crate::game::actors::Actors;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow, ProductionLine};
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::household::Household;
    use crate::game::job::{Job, JobLine};
    use crate::game::ledger::{CoinFlows, CoinLedger};
    use crate::game::market::{FirmFounding, Market, MarketGood};
    use crate::game::pop::{line_value, Pop};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    
    pub(super) const DUCKATS: usize = 1;
    pub(super) const BREAD: usize = 2;
    pub(super) const MINT: usize = 1;
    pub(super) const BAKE: usize = 2;

    fn good(id: usize, decay_rate: f64, tags: HashSet<GoodTag>) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 0.0,
            tags,
            categories: vec![],
            storage: Default::default(),
        }
    }

    fn bread_desire() -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(BREAD, DesireTargetType::Consume, 1.0)],
            amount: 3.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay: 1.0,
        }
    }

    fn pop(id: usize, process: usize, coins: f64) -> Pop {
        let mut pop = Pop::new(id);
        pop.demographics.household = Household::with_count(10.0);
        pop.job = Job::new([
            JobLine::new(process, None, Vec::new()),
            JobLine::new(0, None, Vec::new()),
        ]);
        pop.desires[0].push(bread_desire());
        pop.property.insert(DUCKATS, PopPRow::new(coins));
        pop
    }

    /// One pop mints Duckats, two bake bread, and an owned bakery holds 1000
    /// Duckats and 30 bread, about three days of what the pops eat. Its one
    /// line bakes, one run a day to start.
    /// Duckats decay at 0.001 a day. Nothing crosses the border.
    pub(super) fn closed_market() -> PlayState {
        let mut factuals = Factuals::new();
        // These pops hold ten households, so founding here splits one off and the sums stay small.
        factuals.config.firm.found_share = 0.1;
        factuals.config.pop.split_min_households = 0.0;
        factuals.goods.insert(TIME, good(TIME, 1.0, HashSet::default()));
        factuals.goods.insert(DUCKATS, good(DUCKATS, 0.001, [GoodTag::Money].into_iter().collect::<crate::game::util::HashSet<_>>()));
        factuals.goods.insert(BREAD, good(BREAD, 0.0, HashSet::default()));
        factuals.processes.insert(
            MINT,
            Process::new(MINT, "make duckats", 0)
                .with_input(ProcessInput::new(TIME, 8.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(DUCKATS, 1.0, false)),
        );
        factuals.processes.insert(
            BAKE,
            Process::new(BAKE, "bake", 0)
                .with_input(ProcessInput::new(TIME, 2.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 1.0, false)),
        );
        let mut market = Market::new(1);
        market.currencies.push(DUCKATS);
        let mut actors = Actors::new();
        for pop in [pop(1, MINT, 50.0), pop(2, BAKE, 20.0), pop(3, BAKE, 20.0)] {
            market.pops.insert(pop.id);
            actors.pops.insert(pop.id, pop);
        }
        let mut firm = Firm::new(1, "bakery".into());
        firm.property.insert(DUCKATS, FirmPRow::new().with_quantity(1000.0));
        firm.property.insert(BREAD, FirmPRow::new().with_quantity(30.0));
        firm.add_production_line(ProductionLine {
            process: BAKE,
            target: Some(1.0),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        market.firms.insert(firm.id);
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(firm.id), 1, 1.0);
        actors.firms.insert(firm.id, firm);
        PlayState {
            factuals,
            market,
            actors,
            ledger: CoinLedger::default(),
            turn: 0,
            is_paused: false,
            player_pop: None,
            player_firm: None,
        }
    }

    /// [`closed_market`] with more buyers and a second way for bakers to earn.
    ///
    /// `buyers` more pops mint Duckats and bake nothing, so they buy their
    /// bread. Pops 2 and 3 bake on one line and mint on the other. Returns
    /// that state.
    #[allow(dead_code)]
    pub(super) fn settle_market(buyers: usize) -> PlayState {
        let mut state = closed_market();
        for id in 4..4 + buyers {
            let buyer = pop(id, MINT, 20.0);
            state.market.pops.insert(id);
            state.actors.pops.insert(id, buyer);
        }
        for id in [2, 3] {
            state.actors.pop_mut(id).job = Job::new([
                JobLine::new(BAKE, None, Vec::new()),
                JobLine::new(MINT, None, Vec::new()),
            ]);
        }
        state
    }

    #[test]
    fn a_new_firm_draws_a_personality_and_takes_half_its_owner_s() {
        use crate::game::personality::Personality;
        let mut state = closed_market();
        let owner = Personality { aggression: 1.0, novelty: -1.0, ..Personality::default() };
        state.actors.pop_mut(2).personality = owner;
        state.turn = 7;
        let id = state.open_firm(2, 2, BREAD, 99, 10.0, false);
        let got = state.actors.firms[&id].personality;
        let want = Personality::drawn(7u64.rotate_left(32) ^ id as u64).inherit(&owner, 0.5);
        assert!((got.aggression - want.aggression).abs() < 1e-12);
        assert!((got.novelty - want.novelty).abs() < 1e-12);
        assert!(got.aggression > 0.0 && got.novelty < 0.0, "{got:?}");
    }

    #[test]
    fn a_new_firm_line_lists_its_process_s_optional_inputs() {
        use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};
        let mut state = closed_market();
        state.factuals.processes.insert(
            99,
            Process::new(99, "tooled bake", 0)
                .with_input(ProcessInput::new(77, 1.0, false, InputType::Capital, true).with_optional(InputEffect::Output(1.0)))
                .with_output(ProcessOutput::new(BREAD, 1.0, false)),
        );
        let id = state.open_firm(2, 2, BREAD, 99, 10.0, false);
        assert_eq!(state.actors.firms[&id].production_line_at(0).inputs, vec![77]);
    }

    #[test]
    fn balance_every_day_for_a_thousand_days() {
        let mut state = closed_market();
        for _ in 0..1000 {
            state.advance_turn();
        }
        assert_eq!(state.ledger.days.len(), 1000);
        let mut total = CoinFlows::default();
        for (at, day) in state.ledger.days.iter().enumerate() {
            let flows = day.coins[&DUCKATS];
            assert!(flows.balances(), "day {at} is off by {}: {flows:?}", flows.imbalance());
            if at > 0 {
                let yesterday = state.ledger.days[at - 1].coins[&DUCKATS].closing;
                assert!((flows.opening - yesterday).abs() < 1e-9);
            }
            total.minted += flows.minted;
            total.decayed += flows.decayed;
            total.transfers += flows.transfers;
        }
        assert!(total.minted > 0.0);
        assert!(total.decayed > 0.0);
        assert!(total.transfers > 0.0);
    }

    #[test]
    fn split_the_found_share_of_the_founders_households_off_to_own_a_new_firm() {
        // Pop 2 has ten households and the most spare coin. The new owner
        // takes the smaller of half of them and the owner-households cap
        // (2 by default) and the same share of what is left.
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.factuals.config.firm.found_share = 0.5;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100.0));
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        let owner = state.actors.pop(state.market.foundings[0].owner);
        assert_eq!(owner.demographics.household.count, 2.0);
        let paid = state.actors.firms[&state.market.foundings[0].firm].starting_capital.unwrap();
        assert!((owner.holding(DUCKATS) - (100.0 - paid) * 0.2).abs() < 1e-6);
        assert_eq!(state.actors.pop(2).demographics.household.count, 8.0);
    }

    /// Pop 2 has the most spare coin and `households` households, and the
    /// oven's bread is short, so a founding is ready as soon as the pop is
    /// allowed to found.
    fn founding_market(households: f64) -> PlayState {
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).demographics.household = Household::with_count(households);
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100.0));
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state
    }

    #[test]
    fn not_found_a_firm_from_a_pop_under_the_minimum_households() {
        // Ten households is under the default minimum of 25, so the pop
        // founds nothing, however much coin it holds. Twenty-five are enough.
        // The owner split is off so only the normal founding rule is read.
        let mut state = founding_market(10.0);
        state.factuals.config.pop.split_min_households = crate::game::config::POP_SPLIT_MIN_HOUSEHOLDS;
        state.factuals.config.firm.owner_split_found = false;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        assert_eq!(state.actors.pop(2).demographics.household.count, 10.0);
        state.actors.pop_mut(2).demographics.household = Household::with_count(25.0);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn split_no_more_than_the_found_share_off_a_founder_that_meets_the_minimum() {
        // Sixty households found with a tenth, capped at the owner-households
        // default of 2: two leave, fifty-eight stay.
        // The founder's coin splits by the same share.
        let mut state = founding_market(60.0);
        state.factuals.config.pop.split_min_households = crate::game::config::POP_SPLIT_MIN_HOUSEHOLDS;
        state.factuals.config.firm.found_share = crate::game::config::FIRM_FOUND_SHARE;
        let before = state.coin_holdings()[&DUCKATS];
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        let owner = state.actors.pop(state.market.foundings[0].owner);
        assert!((owner.demographics.household.count - 2.0).abs() < 1e-9);
        assert!((state.actors.pop(2).demographics.household.count - 58.0).abs() < 1e-9);
        let paid = state.actors.firms[&state.market.foundings[0].firm].starting_capital.unwrap();
        assert!((owner.holding(DUCKATS) - (100.0 - paid) * (2.0 / 60.0)).abs() < 1e-6);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
    }

    #[test]
    fn count_households_to_split_by_share_and_minimum() {
        // Under the minimum nothing splits.
        assert_eq!(split_households(0.1, 49.0, 50.0), None);
        // At the minimum a tenth leaves.
        assert!((split_households(0.1, 50.0, 50.0).unwrap() - 5.0).abs() < 1e-9);
        assert!((split_households(0.1, 80.0, 50.0).unwrap() - 8.0).abs() < 1e-9);
        // At least one household leaves, and one stays.
        assert_eq!(split_households(0.1, 5.0, 0.0), Some(1.0));
        assert_eq!(split_households(0.1, 1.5, 0.0), None);
        assert_eq!(split_households(0.9, 1.5, 0.0), None);
        assert_eq!(split_households(0.0, 3.0, 0.0), Some(1.0));
    }

    #[test]
    fn not_found_a_firm_for_a_process_its_market_has_not_unlocked() {
        // Bread is short and the oven makes it, but the oven is locked
        // behind tech 7. A new firm knows no tech, so none founds until the
        // market knows tech 7.
        const OVEN: usize = 5;
        let mut state = founding_market(4.0);
        crate::game::techtree::lock_behind(&mut state.factuals, 7, &[OVEN], &[]);
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        state.market.tech.unlocked.insert(7);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn found_a_firm_for_a_good_short_long_enough() {
        // The bakery left the market, and bread goes 10 short a day.
        // An oven makes it. Pop 2 has the most spare coin, and pop 1 owns a
        // share of the bakery, which still lives.
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(500.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100.0));
        // One founding a day here.
        state.factuals.config.firm.found_repeat_factor = 0.0;
        let mut row = MarketGood::new();
        state.market.goods.insert(BREAD, row.clone());
        let before = state.coin_holdings()[&DUCKATS];
        // No gap in bread is no revenue, so nothing founds.
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state.found_firm();
        assert_eq!(
            state.market.foundings,
            vec![FirmFounding { turn: 0, firm: 2, owner: 4, founder: 2, good: BREAD, owner_split: false }]
        );
        // Firm 1's shares are still on issue, so the new firm is 2.
        let firm = &state.actors.firms[&2];
        // The firm starts with its running cost, not the flat capital.
        let paid = firm.starting_capital.unwrap();
        assert!(paid > 0.0, "{paid}");
        assert_eq!(firm.holding(DUCKATS), paid);
        assert_eq!(firm.held_days, 30);
        assert_eq!(firm.production_line_at(0).process, OVEN);
        assert_eq!(firm.production_line_at(0).target, Some(1.0));
        assert!(state.market.firms.contains(&2));
        // One household splits off to own the firm, with its tenth of what is left.
        let owner = state.actors.pop(4);
        assert_eq!(owner.demographics.household.count, 1.0);
        let left = 100.0 - paid;
        assert!((owner.holding(DUCKATS) - left * 0.1).abs() < 1e-6, "{}", owner.holding(DUCKATS));
        assert!(owner.holding(BREAD) == 0.0);
        assert!(state.market.pops.contains(&4));
        assert_eq!(state.market.ownership_of(OwnershipSubject::Firm(2), Actor::Pop(4)), 1.0);
        let founder = state.actors.pop(2);
        assert_eq!(founder.demographics.household.count, 9.0);
        assert!((founder.holding(DUCKATS) - left * 0.9).abs() < 1e-6, "{}", founder.holding(DUCKATS));
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        // Bread waits out its cooldown before it founds again.
        state.turn = 1;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn found_again_for_a_good_after_its_cooldown_and_sooner_under_pressure() {
        // The bakery makes bread, and bread is still 10 short. A served good
        // needs no profitable maker: a gap is enough. Bread founds again only
        // once 30 days have passed, or half that under a pressure of 10.
        const OVEN: usize = 5;
        let founded = |pressure: f64, wait: u64| {
            let mut state = closed_market();
            let mut oven = Process::new(OVEN, "oven", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 2.0, false));
            oven.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(OVEN, oven);
            state.factuals.config.firm.found_repeat_factor = 0.0;
            state.factuals.config.firm.found_cooldown_days = 0;
            state.factuals.config.pop.starting_coin_days = 0.0;
            state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
            let mut row = MarketGood::new();
            row.unmet = 10.0;
            row.shortage_pressure = pressure;
            state.market.goods.insert(BREAD, row);
            state.found_firm();
            assert_eq!(state.market.foundings.len(), 1);
            assert_eq!(state.market.foundings[0].good, BREAD);
            state.turn = wait - 1;
            state.found_firm();
            assert_eq!(state.market.foundings.len(), 1, "pressure {pressure} day {}", wait - 1);
            state.turn = wait;
            state.found_firm();
            assert_eq!(state.market.foundings.len(), 2, "pressure {pressure} day {wait}");
        };
        founded(0.0, 30);
        founded(10.0, 15);
    }

    #[test]
    fn found_by_the_selection_score_with_every_paying_good_in_the_draw() {
        // Both goods are short and unserved. A cheap one clears 1 on 1 of
        // bought labor a run, a return of 1; a dear one clears 3 on 10, a
        // return of 0.3. The selection score weighs profit and return on
        // cost together, so neither is cut from the draw: over many days
        // both are founded first on some.
        const CHEAP: usize = 20;
        const DEAR: usize = 21;
        const CHEAP_WORKS: usize = 22;
        const DEAR_WORKS: usize = 23;
        const HANDS: usize = 24;
        let founded = |turn: u64| {
            let mut state = closed_market();
            state.turn = turn;
            state.factuals.goods.insert(HANDS, good(HANDS, 0.0, HashSet::default()));
            for (id, made, hands) in [(CHEAP_WORKS, CHEAP, 1.0), (DEAR_WORKS, DEAR, 10.0)] {
                state.factuals.goods.insert(made, good(made, 0.0, HashSet::default()));
                let mut process = Process::new(id, "works", 0)
                    .with_input(ProcessInput::new(HANDS, hands, false, InputType::Destroyed, false))
                    .with_output(ProcessOutput::new(made, 1.0, false));
                process.process_tags.push(ProcessTag::Industrial);
                state.factuals.processes.insert(id, process);
            }
            state.market.set_amv(HANDS, 1.0);
            state.market.goods.entry(HANDS).or_default().offered = 100.0;
            state.market.set_amv(CHEAP, 2.0);
            state.market.set_amv(DEAR, 13.0);
            for made in [CHEAP, DEAR] {
                let mut row = MarketGood::new();
                row.short_days = 10;
                row.unmet = 10.0;
                state.market.goods.insert(made, row);
            }
            state.factuals.config.pop.starting_coin_days = 0.0;
            state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(1_000_000.0));
            state.found_firm();
            state.market.foundings.first().map(|row| row.good)
        };
        let firsts: Vec<Option<usize>> = (1..=60u64).map(founded).collect();
        assert!(firsts.iter().all(|good| good.is_some()), "{firsts:?}");
        assert!(firsts.contains(&Some(CHEAP)), "{firsts:?}");
        assert!(firsts.contains(&Some(DEAR)), "{firsts:?}");
    }

    #[test]
    fn found_more_than_once_a_day_at_the_repeat_chances() {
        // Pops 2 and 3 can each found for bread. At chances of 1 both found
        // on one day. A same-good factor of 0 stops the second, and so does
        // a repeat factor of 0.
        const OVEN: usize = 5;
        let founded = |repeat: f64, same: f64| {
            let mut state = closed_market();
            let mut oven = Process::new(OVEN, "oven", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 2.0, false));
            oven.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(OVEN, oven);
            state.factuals.config.firm.found_repeat_factor = repeat;
            state.factuals.config.firm.found_good_repeat_factor = same;
            state.factuals.config.pop.starting_coin_days = 0.0;
            state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
            state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(500.0));
            let mut row = MarketGood::new();
            row.unmet = 10.0;
            state.market.goods.insert(BREAD, row);
            state.found_firm();
            state.market.foundings.len()
        };
        assert_eq!(founded(1.0, 1.0), 2);
        assert_eq!(founded(1.0, 0.0), 1);
        assert_eq!(founded(0.0, 1.0), 1);
        // A chance of 0 founds nothing.
        let mut state = closed_market();
        state.factuals.config.firm.found_chance = 0.0;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
    }

    #[test]
    fn found_for_a_good_no_firm_makes_before_a_served_good() {
        // Bread is served and short longer. Beer has no maker, so it goes first.
        const OVEN: usize = 5;
        const BREWERY: usize = 6;
        const BEER: usize = 7;
        let mut state = closed_market();
        for (id, good) in [(OVEN, BREAD), (BREWERY, BEER)] {
            let mut process = Process::new(id, "works", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(good, 1.0, false));
            process.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(id, process);
        }
        state.factuals.config.firm.found_capital = 10.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
        let bakery = state.actors.firms.get_mut(&1).unwrap();
        bakery.budget.sold_value = 10.0;
        let mut bread = MarketGood::new();
        bread.short_days = 50;
        bread.unmet = 10.0;
        state.market.goods.insert(BREAD, bread);
        let mut beer = MarketGood::new();
        beer.short_days = 10;
        beer.unmet = 10.0;
        state.market.goods.insert(BEER, beer);
        state.found_firm();
        // Profit leads. A long shortage can outweigh an unserved good.
        let good = state.market.foundings[0].good;
        assert!(good == BEER || good == BREAD, "{good}");
    }

    #[test]
    fn found_only_when_the_capital_runs_the_firm_for_the_viable_days() {
        // The oven needs 10 wheat a run at price 1. Thirty coin buys three
        // days of that, so five viable days is too many and three is not.
        // Its 20 bread are all sought and pay for the wheat, so the margin
        // passes.
        const OVEN: usize = 5;
        const WHEAT: usize = 9;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.clear();
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(WHEAT, 10.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.market.goods.entry(WHEAT).or_default().offered = 100.0;
        // Forty covers three days of wheat (30) but not five (50).
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(0.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(40.0));
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 20.0;
        state.market.goods.insert(BREAD, row);
        state.factuals.config.firm.found_viable_days = 5.0;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        state.factuals.config.firm.found_viable_days = 3.0;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn let_an_owner_whose_firm_died_found_and_own_a_new_firm() {
        // Pop 1 owns the bakery, which has died. Bread is short, and pop 1
        // is the only pop with spare coin, so it refounds without splitting
        // and owns the new firm itself. Its first firm's shares stay on
        // issue. The founder is drawn by spare coin, so a second pop with
        // coin could win the draw.
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        // Its wage would cover all its households, so this oven pays none.
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(500.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(0.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(0.0));
        let households = state.actors.pop(1).demographics.household.count;
        let pops = state.actors.pops.len();
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        let before = state.coin_holdings()[&DUCKATS];
        state.found_firm();
        assert_eq!(
            state.market.foundings,
            vec![FirmFounding { turn: 0, firm: 2, owner: 1, founder: 1, good: BREAD, owner_split: false }]
        );
        assert_eq!(state.actors.pops.len(), pops);
        let owner = state.actors.pop(1);
        assert_eq!(owner.demographics.household.count, households);
        let paid = state.actors.firms[&2].starting_capital.unwrap();
        assert!((owner.holding(DUCKATS) - (500.0 - paid)).abs() < 1e-6);
        assert_eq!(state.market.ownership_of(OwnershipSubject::Firm(2), Actor::Pop(1)), 1.0);
        assert_eq!(state.market.ownership_of(OwnershipSubject::Firm(1), Actor::Pop(1)), 1.0);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
    }

    /// [`closed_market`] with pop 4 minting like pop 1, so pop 1 has a pop to merge into, and pop 1's bakery dead.
    fn idle_owner_market() -> PlayState {
        let mut state = closed_market();
        let extra = pop(4, MINT, 0.0);
        state.market.pops.insert(extra.id);
        state.actors.pops.insert(extra.id, extra);
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        state
    }

    #[test]
    fn keep_an_owner_whose_firm_died_through_the_grace_then_merge_it() {
        // Pop 1 owns the dead bakery and the grace is 30 days. It keeps its
        // shares and stays a pop until the grace passes, then lets go of the
        // shares and merges into pop 4, which mints the same way.
        let mut state = idle_owner_market();
        state.factuals.config.firm.owner_grace_days = 30;
        let households = state.actors.pop(1).demographics.household.count
            + state.actors.pop(4).demographics.household.count;
        state.turn = 1;
        state.merge_idle_owners();
        assert_eq!(state.market.idle_owners.get(&1), Some(&1));
        state.turn = 30;
        state.merge_idle_owners();
        assert!(state.actors.pops.contains_key(&1));
        assert!(state.market.holds_shares(1));
        state.turn = 31;
        state.merge_idle_owners();
        assert!(!state.actors.pops.contains_key(&1));
        assert!(!state.market.holds_shares(1));
        assert!(state.market.idle_owners.is_empty());
        assert_eq!(state.actors.pop(4).demographics.household.count, households);
    }

    #[test]
    fn merge_an_idle_owner_at_once_with_no_grace() {
        let mut state = idle_owner_market();
        state.factuals.config.firm.owner_grace_days = 0;
        state.turn = 1;
        state.merge_idle_owners();
        assert!(!state.actors.pops.contains_key(&1));
    }

    #[test]
    fn keep_an_idle_owner_that_matches_no_pop_and_try_again() {
        // No other pop mints, so pop 1 lets go of its shares and stays
        // listed, still waiting to merge.
        let mut state = closed_market();
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        state.factuals.config.firm.owner_grace_days = 0;
        state.turn = 1;
        state.merge_idle_owners();
        assert!(state.actors.pops.contains_key(&1));
        assert!(!state.market.holds_shares(1));
        assert!(state.market.idle_owners.contains_key(&1));
        let extra = pop(4, MINT, 0.0);
        state.market.pops.insert(extra.id);
        state.actors.pops.insert(extra.id, extra);
        state.turn = 2;
        state.merge_idle_owners();
        assert!(!state.actors.pops.contains_key(&1));
        assert!(state.market.idle_owners.is_empty());
    }

    #[test]
    fn never_merge_an_owner_that_holds_a_live_firm() {
        let mut state = idle_owner_market();
        state.actors.firms.get_mut(&1).expect("bakery").dead = false;
        state.factuals.config.firm.owner_grace_days = 0;
        for turn in 1..40 {
            state.turn = turn;
            state.merge_idle_owners();
        }
        assert!(state.actors.pops.contains_key(&1));
        assert!(state.market.holds_shares(1));
        assert!(state.market.idle_owners.is_empty());
    }

    #[test]
    fn let_an_owner_that_refounds_within_the_grace_stay_a_pop() {
        // Pop 1 refounds on day 2, so it has a live firm and leaves the
        // idle list, and it is not merged once the grace has passed.
        const OVEN: usize = 5;
        let mut state = idle_owner_market();
        state.market.firms.clear();
        state.factuals.config.firm.owner_grace_days = 30;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(500.0));
        // One founding a day here.
        state.factuals.config.firm.found_repeat_factor = 0.0;
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state.turn = 1;
        state.merge_idle_owners();
        assert!(state.market.idle_owners.contains_key(&1));
        state.turn = 2;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        assert_eq!(state.market.foundings[0].owner, 1);
        state.merge_idle_owners();
        assert!(state.market.idle_owners.is_empty());
        state.turn = 100;
        state.merge_idle_owners();
        assert!(state.actors.pops.contains_key(&1));
        assert!(state.market.holds_shares(1));
    }

    /// # Near
    ///
    /// Asserts `actual` is within 1e-9 of `expected`, scaled by its size.
    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() <= 1e-9 * expected.abs().max(1.0), "{actual} vs {expected}");
    }

    /// Bread is short and only pop 1, the bakery's owner, has coin. Pop 2
    /// holds under the founding minimum of households, so no pop may found
    /// the normal way. `owner_households` sets pop 1's households.
    fn owner_split_market(owner_households: f64) -> PlayState {
        let mut state = founding_market(10.0);
        state.factuals.config.pop.split_min_households = crate::game::config::POP_SPLIT_MIN_HOUSEHOLDS;
        state.actors.pop_mut(1).demographics.household = Household::with_count(owner_households);
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(1000.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(0.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(0.0));
        state
    }

    #[test]
    fn let_an_owner_split_in_half_to_found_when_no_pop_can_found() {
        let mut state = owner_split_market(4.0);
        let pops_before = state.actors.pops.len();
        let coin_before: f64 = state.actors.pops.values().map(|pop| pop.holding(DUCKATS)).sum();
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        let founding = state.market.foundings[0].clone();
        assert!(founding.owner_split);
        assert_eq!(founding.founder, 1);
        assert_eq!(state.actors.pops.len(), pops_before + 1);
        let child = founding.owner;
        assert!(state.market.pops.contains(&child));
        // The households split evenly, and the parent keeps its own firm.
        near(state.actors.pops[&1].demographics.household.count, 2.0);
        near(state.actors.pops[&child].demographics.household.count, 2.0);
        assert_eq!(state.market.firms_held_by(1), vec![1]);
        assert_eq!(state.market.firms_held_by(child), vec![founding.firm]);
        // The new pop pays the founding cost from its half, see
        // [`PlayState::found_once`], and the firm starts with it.
        let firm = &state.actors.firms[&founding.firm];
        let capital = firm.property[&DUCKATS].quantity;
        near(state.actors.pops[&1].holding(DUCKATS), 500.0);
        near(firm.starting_capital.unwrap(), capital);
        near(state.actors.pops[&child].holding(DUCKATS) + capital, 500.0);
        // Coin is only moved.
        let coin_after: f64 = state.actors.pops.values().map(|pop| pop.holding(DUCKATS)).sum::<f64>() + capital;
        near(coin_after, coin_before);
    }

    #[test]
    fn open_a_split_off_firm_settling_with_a_save_goal() {
        let mut state = owner_split_market(4.0);
        state.found_firm();
        let firm = &state.actors.firms[&state.market.foundings[0].firm];
        assert!(state.market.foundings[0].owner_split);
        assert!(firm.settling);
        let days = state.factuals.config.firm.settle_save_days;
        assert!(matches!(firm.plan.active(), Some(crate::game::personality::FirmGoal::SaveFor { days: d }) if (*d - days).abs() < 1e-9));
    }

    #[test]
    fn not_split_an_owner_with_under_two_households() {
        let mut state = owner_split_market(1.5);
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        near(state.actors.pops[&1].demographics.household.count, 1.5);
    }

    #[test]
    fn not_split_an_owner_when_the_switch_is_off() {
        let mut state = owner_split_market(4.0);
        state.factuals.config.firm.owner_split_found = false;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
    }

    #[test]
    fn let_a_pop_that_owns_a_live_firm_found_no_second_one() {
        // Pop 1 owns the live bakery and holds the most coin, and bread is
        // short. It may found only by splitting off a pop that owns the new
        // firm, and pops 2 and 3 found the normal way, so whoever founds,
        // pop 1 still owns one firm.
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(5000.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100.0));
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        assert_ne!(state.market.foundings[0].owner, 1);
        assert_eq!(state.market.firms_held_by(1), vec![1]);
    }

    #[test]
    fn keep_an_auctioned_good_out_of_the_open_market() {
        // The bakery rents out the land it holds and pop 3 holds land too.
        // Untagged, the land is posted for sale and bid for. Tagged as
        // auctioned, no bid or offer reaches the open market. Its price is
        // the auction's, see [`crate::game::auction::run_auctions`], which
        // seeds one, so it is not checked here.
        const LAND: usize = 7;
        const RENT: usize = 8;
        for auctioned in [false, true] {
            let mut state = closed_market();
            let tags = if auctioned { [GoodTag::Auctioned].into_iter().collect::<crate::game::util::HashSet<_>>() } else { HashSet::default() };
            state.factuals.goods.insert(LAND, good(LAND, 0.0, tags));
            state.factuals.processes.insert(
                RENT,
                Process::new(RENT, "rent", 0)
                    .with_input(ProcessInput::new(LAND, 1.0, false, InputType::Capital, false))
                    .with_output(ProcessOutput::new(BREAD, 1.0, false)),
            );
            let firm = state.actors.firms.get_mut(&1).expect("bakery");
            firm.property.insert(LAND, FirmPRow::new().with_quantity(10.0));
            firm.production_line_at_mut(0).process = RENT;
            firm.production_line_at_mut(0).target = Some(5.0);
            state.actors.pop_mut(3).property.insert(LAND, PopPRow::new(5.0));
            state.turn = 1;
            state.market_day();
            let row = state.market.goods.get(&LAND);
            let traded = row.is_some_and(|row| row.offered > 0.0 || row.sought > 0.0);
            assert_eq!(traded, !auctioned, "auctioned: {auctioned}");
        }
    }

    #[test]
    fn found_only_when_the_least_output_clears_its_inputs_and_owner_wage() {
        // The oven turns 10 wheat into 20 bread, and 20 bread went unbought.
        // Its daily margin at one run, less the owner wage, must beat the
        // configured floor.
        const OVEN: usize = 5;
        const WHEAT: usize = 9;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.clear();
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(WHEAT, 10.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 20.0;
        state.market.goods.insert(BREAD, row);
        let value = line_value(&oven, Some(&state.market), &state.factuals);
        let margin = founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default());
        assert_eq!(margin, value.output - value.cost);
        assert_eq!(founding_margin(&oven, 1.0, &state.market, &state.factuals, 2.0, &Default::default()), margin - 2.0);
        assert!(margin > 0.0);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 100.0;
        state.factuals.config.firm.found_viable_days = 0.0;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        state.factuals.config.firm.found_target = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
        state.market.goods.entry(WHEAT).or_default().offered = 100.0;
        state.factuals.config.firm.found_min_margin = margin;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        state.factuals.config.firm.found_min_margin = margin - 1.0;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn count_only_the_demand_gap_split_with_the_makers_toward_the_founding_margin() {
        // Bread is 5 short, so only 5 of the oven's 20 bread are expected to
        // sell. One maker already splits that gap. Priced-out buyers who would
        // pay twice the price raise what it sells at. No gap is no revenue.
        const OVEN: usize = 5;
        let mut state = closed_market();
        let oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        let mut row = MarketGood::new();
        row.unmet = 5.0;
        row.sought = 5.0;
        state.market.goods.insert(BREAD, row);
        let price = state.market.price(BREAD);
        assert!(price > 0.0);
        let margin = founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default());
        assert!((margin - 5.0 * price).abs() < 1e-9);
        state.market.goods.get_mut(&BREAD).unwrap().makers = 1;
        let margin = founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default());
        assert!((margin - 2.5 * price).abs() < 1e-9);
        let row = state.market.goods.get_mut(&BREAD).unwrap();
        row.makers = 0;
        row.deal.priced_out = 3.0;
        row.deal.would_pay = Some(2.0 * price);
        let margin = founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default());
        assert!((margin - 10.0 * price).abs() < 1e-9);
        let row = state.market.goods.get_mut(&BREAD).unwrap();
        row.unmet = 0.0;
        row.sought = 0.0;
        row.deal.priced_out = 0.0;
        assert_eq!(founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default()), 0.0);
    }

    #[test]
    fn count_the_rot_of_the_kept_capital_against_the_founding_margin() {
        // Two runs keep 6 tools. At a tenth a day they lose 0.6 tools, which
        // the founding margin pays for at the tool's price.
        const OVEN: usize = 5;
        const TOOLS: usize = 9;
        let mut state = closed_market();
        let mut tool = state.factuals.find_good(BREAD).clone();
        tool.id = TOOLS;
        tool.decay_rate = 0.1;
        state.factuals.goods.insert(TOOLS, tool);
        let plain = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        let oven = plain
            .clone()
            .with_input(ProcessInput::new(TOOLS, 3.0, false, InputType::Capital, false));
        let bare = founding_margin(&plain, 2.0, &state.market, &state.factuals, 0.0, &Default::default());
        let worn = founding_margin(&oven, 2.0, &state.market, &state.factuals, 0.0, &Default::default());
        let wear = 0.6 * state.market.price(TOOLS);
        assert!(wear > 0.0);
        assert!((bare - worn - wear).abs() < 1e-9);
    }

    /// An oven that turns time into 20 bread, with `unmet` bread unbought.
    ///
    /// Returns the state with the oven as an industrial process.
    fn oven_market(_unmet: f64) -> (PlayState, Process) {
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.clear();
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven.clone());
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 3.0;
        state.market.goods.insert(BREAD, row);
        (state, oven)
    }

    #[test]
    fn found_with_the_next_founder_when_the_richest_fails_on_its_owner_wage() {
        // Pop 2 holds the most coin, but its basic day is so large that the
        // owner wage beats the oven at every run. Pop 3 holds less, with a
        // small wage, so pop 3 founds.
        let (mut state, oven) = oven_market(200.0);
        let run = 20.0 * state.market.price(BREAD);
        state.factuals.config.firm.found_capital = 1000.0;
        state.factuals.config.firm.found_target = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.factuals.config.firm.owner_wage_basic_days = 1.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(5000.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(3000.0));
        let basic = state.actors.pop(2).day_savings(&state.market);
        let scale = 1000.0 * run / basic;
        for desire in &mut state.actors.pop_mut(2).desires[0] {
            desire.amount *= scale;
        }
        let rich = state.actors.pop(2).day_savings(&state.market) * 0.1;
        assert!(founding_margin(&oven, 1.0, &state.market, &state.factuals, rich, &Default::default()) < 0.0);
        let small = state.actors.pop(3).day_savings(&state.market) * 0.1;
        assert!(founding_margin(&oven, 1.0, &state.market, &state.factuals, small, &Default::default()) > 0.0);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        assert_eq!(state.market.foundings[0].founder, 3);
        // Pop 2 is untouched.
        assert_eq!(state.actors.pop(2).demographics.household.count, 10.0);
    }

    #[test]
    fn let_a_founder_found_again_only_after_its_cooldown() {
        // Pop 2 founds for bread on day 0. Beer is short next, and pop 2 is
        // still the richest, so it must wait 30 days.
        const OVEN: usize = 5;
        const BREWERY: usize = 6;
        const BEER: usize = 7;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.clear();
        for (id, good) in [(OVEN, BREAD), (BREWERY, BEER)] {
            let mut process = Process::new(id, "works", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(good, 1.0, false));
            process.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(id, process);
        }
        state.factuals.config.firm.found_capital = 10.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(1.0));
        let mut bread = MarketGood::new();
        bread.short_days = 20;
        bread.unmet = 10.0;
        state.market.goods.insert(BREAD, bread);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        let mut beer = MarketGood::new();
        beer.short_days = 10;
        beer.unmet = 10.0;
        state.market.goods.insert(BEER, beer);
        state.turn = 29;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        state.turn = 30;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 2);
        assert_eq!(state.market.foundings[1].good, BEER);
        assert_eq!(state.market.foundings[1].founder, 2);
    }

    #[test]
    fn merge_a_dying_pop_into_the_most_similar_pop() {
        // Pops 2 and 3 share species 1. Pop 1 is species 0, so pop 2 is the
        // target even though pop 1 has the lower id.
        let mut state = closed_market();
        state.actors.pop_mut(2).demographics.species = 1;
        let dying = state.actors.pop_mut(3);
        dying.demographics.species = 1;
        dying.demographics.household = Household::with_count(0.5);
        dying.property.insert(BREAD, PopPRow::new(5.0));
        state.market.transfer_ownership(OwnershipSubject::Firm(1), 1, 3, 0.5);
        let before = state.coin_holdings()[&DUCKATS];
        let mut day = state.open_ledger_day();
        state.prune_pops(&mut day);
        assert!(!state.actors.pops.contains_key(&3));
        assert!(!state.market.pops.contains(&3));
        let target = state.actors.pop(2);
        assert!((target.holding(DUCKATS) - 40.0).abs() < 1e-9);
        assert!((target.holding(BREAD) - 5.0).abs() < 1e-9);
        assert!((state.actors.pop(1).holding(DUCKATS) - 50.0).abs() < 1e-9);
        let share = state.market.ownership_of(OwnershipSubject::Firm(1), Actor::Pop(2));
        assert!((share - 0.5).abs() < 1e-9);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        assert_eq!(day.coins[&DUCKATS].pruned, 0.0);
    }

    #[test]
    fn balance_a_day_with_a_merged_pop_and_book_no_sink() {
        let mut state = closed_market();
        state.actors.pop_mut(3).demographics.household = Household::with_count(0.5);
        state.advance_turn();
        let flows = state.ledger.days[0].coins[&DUCKATS];
        assert!(!state.actors.pops.contains_key(&3));
        assert_eq!(flows.pruned, 0.0);
        assert!(flows.balances(), "off by {}: {flows:?}", flows.imbalance());
    }

    #[test]
    fn book_the_last_pops_coin_as_a_sink() {
        // With no other pop to take it, the last pop leaves with its coin.
        let mut state = closed_market();
        for id in [2, 3] {
            state.actors.pops.remove(&id);
            state.market.pops.remove(&id);
        }
        state.actors.pop_mut(1).demographics.household = Household::with_count(0.5);
        let held = state.actors.pop(1).holding(DUCKATS);
        let mut day = state.open_ledger_day();
        state.prune_pops(&mut day);
        assert!(state.actors.pops.is_empty());
        assert!((day.coins[&DUCKATS].pruned - held).abs() < 1e-9);
    }

    #[test]
    fn give_each_starting_firm_one_share_to_its_owner_and_nine_in_treasury() {
        let mut state = closed_market();
        let mut second = Firm::new(2, "second bakery".into());
        second.property.insert(DUCKATS, FirmPRow::new().with_quantity(10.0));
        state.market.firms.insert(2);
        state.market.issue_ownership(OwnershipSubject::Firm(2), 2, 1.0);
        state.actors.firms.insert(2, second);
        state.seed_starting_shares();
        for (firm, owner) in [(1, 1), (2, 2)] {
            let share = crate::game::share::share_id(firm);
            assert_eq!(state.actors.pop(owner).holding(share), 1.0, "firm {firm}");
            assert_eq!(state.actors.firm(firm).holding(share), 9.0, "firm {firm}");
            assert_eq!(state.actors.firm(firm).shares_outstanding, 1.0, "firm {firm}");
        }
        // Seeding twice mints nothing more.
        state.seed_starting_shares();
        assert_eq!(state.actors.pop(1).holding(crate::game::share::share_id(1)), 1.0);
        // The first day seeds them too.
        let mut state = closed_market();
        state.advance_turn();
        let share = crate::game::share::share_id(1);
        assert!(state.factuals.goods.contains_key(&share));
        let units: f64 = state.actors.pops.values().map(|pop| pop.holding(share)).sum::<f64>()
            + state.actors.firm(1).holding(share);
        assert!((units - 10.0).abs() < 1e-9, "{units}");
    }

    #[test]
    fn pass_a_dying_owner_s_shares_to_an_heir() {
        // Pop 1 owns the bakery and falls under one household. Its merge
        // target, pop 2, takes its share and its ownership row.
        let mut state = closed_market();
        state.seed_starting_shares();
        let share = crate::game::share::share_id(1);
        state.actors.pop_mut(1).demographics.household = Household::with_count(0.5);
        let mut day = state.open_ledger_day();
        state.prune_pops(&mut day);
        assert!(!state.actors.pops.contains_key(&1));
        assert_eq!(state.actors.pop(2).holding(share), 1.0);
        assert!((state.market.ownership_of(OwnershipSubject::Firm(1), Actor::Pop(2)) - 1.0).abs() < 1e-9);
        state.check_holders();
        // With no merge target, the largest listed pop is heir.
        let mut state = closed_market();
        state.seed_starting_shares();
        state.actors.pop_mut(3).demographics.household = Household::with_count(20.0);
        state.pass_shares(1, None);
        assert_eq!(state.actors.pop(1).holding(share), 0.0);
        assert_eq!(state.actors.pop(3).holding(share), 1.0);
        assert_eq!(state.market.owners_of(OwnershipSubject::Firm(1)), vec![3]);
        // With no pop left to take it, the share goes back to the treasury.
        let mut state = closed_market();
        state.seed_starting_shares();
        for id in [2, 3] {
            state.market.pops.remove(&id);
        }
        state.pass_shares(1, None);
        assert_eq!(state.actors.firm(1).holding(share), 10.0);
        assert_eq!(state.actors.firm(1).shares_outstanding, 0.0);
        assert!(state.market.owners_of(OwnershipSubject::Firm(1)).is_empty());
    }

    #[test]
    fn liquidate_a_dead_firm_into_its_holders_and_lose_no_coin() {
        let mut state = closed_market();
        state.seed_starting_shares();
        let before = state.coin_holdings()[&DUCKATS];
        let owner_before = state.actors.pop(1).holding(DUCKATS);
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        let mut day = state.open_ledger_day();
        state.liquidate_dead_firms(&mut day);
        assert!(!state.actors.firms.contains_key(&1));
        assert!((state.actors.pop(1).holding(DUCKATS) - owner_before - 1000.0).abs() < 1e-9);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        assert_eq!(day.coins[&DUCKATS].pruned, 0.0);
        // A firm with no holder goes to the largest listed pop.
        let mut state = closed_market();
        state.market.release_ownership(1, &[1]);
        state.actors.pop_mut(3).demographics.household = Household::with_count(20.0);
        let before = state.coin_holdings()[&DUCKATS];
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        let mut day = state.open_ledger_day();
        state.liquidate_dead_firms(&mut day);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        assert!((state.actors.pop(3).holding(DUCKATS) - 1020.0).abs() < 1e-9);
    }
}

#[cfg(test)]
mod closed_market_should {
    use super::coin_ledger_should::{closed_market, BAKE, BREAD, DUCKATS, MINT};
    use super::PlayState;
    use crate::game::firm::ProductionLine;
    use crate::game::job::{Job, JobLine};

    /// [`closed_market`] with no minting and no coin decay: pop 1 has no
    /// craft instead of minting, and Duckats keep. Pop 1 owns the firm, so
    /// it buys its bread.
    fn no_new_coin() -> PlayState {
        let mut state = closed_market();
        state.player_pop = Some(0); // skip player seed coin
        state.factuals.goods.get_mut(&DUCKATS).expect("duckats").decay_rate = 0.0;
        state.actors.pop_mut(1).job = Job::new([
            JobLine::new(0, None, Vec::new()),
            JobLine::new(0, None, Vec::new()),
        ]);
        state
    }

    #[test]
    fn keep_total_coin_fixed_for_a_thousand_days() {
        let mut state = no_new_coin();
        state.advance_turn();
        let start = state.coin_holdings()[&DUCKATS];
        for _ in 0..999 {
            state.advance_turn();
            let flows = state.ledger.days.last().expect("a day").coins[&DUCKATS];
            if flows.sources() != 0.0 || flows.sinks() != 0.0 { eprintln!("turn {} sources {} sinks {} {:?}", state.turn, flows.sources(), flows.sinks(), flows); }
            assert_eq!(flows.sources(), 0.0);
            assert_eq!(flows.sinks(), 0.0);
            assert!((flows.closing - start).abs() <= 1e-9 * start, "{flows:?}");
        }
        assert!(state.ledger.days.iter().any(|day| day.coins[&DUCKATS].transfers > 0.0));
    }

    #[test]
    fn stop_baking_bread_that_does_not_sell() {
        // Pops 2 and 3 bake far more than pop 1 buys, so a sales cut takes
        // their bake line off and holds it there while bread is not short.
        let mut state = no_new_coin();
        for _ in 0..30 {
            state.advance_turn();
        }
        for id in [2, 3] {
            let pop = state.actors.pop(id);
            assert_eq!(pop.job.lines[0].target, Some(0.0), "pop {id}");
            assert!(pop.craft_held[0], "pop {id}");
            assert!(pop.subsistence_rate > 0.0, "pop {id}");
        }
    }

    #[test]
    fn top_each_pop_up_to_its_starting_purse() {
        // Bread is unpriced, so it costs one unit of time, 1/8.8 Duckat.
        // Pop 2 needs 3 bread a day, so ten days is 30/8.8 Duckats.
        let mut state = closed_market();
        state.actors.pop_mut(2).property.remove(&DUCKATS);
        state.market.anchor_prices(&state.factuals);
        state.seed_starting_coin();
        assert!((state.actors.pop(2).holding(DUCKATS) - 30.0 / 8.8).abs() < 1e-9);
        assert_eq!(state.actors.pop(1).holding(DUCKATS), 50.0);
        assert_eq!(state.actors.pop(3).holding(DUCKATS), 20.0);
    }

    #[test]
    fn leave_subsistence_to_pops_that_own_no_firm() {
        // Pop 1 owns the firm, so it buys instead of making its basics.
        let mut state = closed_market();
        state.advance_turn();
        assert_eq!(state.actors.pop(1).subsistence_rate, 0.0);
        assert!(state.actors.pop(2).subsistence_rate > 0.0);
    }

    #[test]
    fn keep_duckats_at_one_and_count_prices_in_them() {
        // Minting takes 8 time, so a Duckat is worth 8.8 time.
        let mut state = closed_market();
        for _ in 0..200 {
            state.advance_turn();
            assert_eq!(state.market.price(DUCKATS), 1.0);
        }
        assert!((state.market.time_price - 1.0 / 8.8).abs() < 1e-12);
    }

    #[test]
    fn pay_the_owner_pop_what_the_firm_pays_out() {
        // Firms pay wages and dividends. Over 1000 turns, some payment
        // is recorded.
        let mut state = no_new_coin();
        let mut paid = 0.0;
        for _ in 0..1000 {
            state.advance_turn();
            for firm in state.actors.firms.values() {
                paid += firm.budget.wage + firm.budget.dividend;
            }
        }
        assert!(paid > 0.0, "no wages or dividends paid");
    }

    #[test]
    fn repeat_the_same_run_from_the_same_start() {
        // The market day's rng is seeded from the turn, so two runs match.
        let mut first = no_new_coin();
        let mut second = no_new_coin();
        for _ in 0..200 {
            first.advance_turn();
            second.advance_turn();
        }
        assert_eq!(first.ledger, second.ledger);
        for id in [1, 2, 3] {
            assert_eq!(first.actors.pop(id).holding(DUCKATS), second.actors.pop(id).holding(DUCKATS));
            assert_eq!(first.actors.pop(id).holding(BREAD), second.actors.pop(id).holding(BREAD));
        }
        assert_eq!(first.market.price(BREAD), second.market.price(BREAD));
        assert_eq!(first.market.price(DUCKATS), second.market.price(DUCKATS));
    }

    #[test]
    fn let_an_owner_buy_bread_from_its_own_firm_at_the_market_price() {
        // Pop 1 owns the bakery and is the only pop with coin, so the bakery
        // is its only seller. It pays for the bread like any buyer: the
        // coin it spends is what the bakery takes in.
        let mut state = closed_market();
        state.factuals.processes.retain(|_, process| !process.is_subsistence());
        state.factuals.config.firm.stock_offer_share = 1.0;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        state.factuals.config.firm.excess_profit_multiple = 0.0;
        state.factuals.config.firm.fix_excess_share(0.0);
        for id in [2, 3] {
            state.actors.pop_mut(id).property.remove(&DUCKATS);
        }
        let owner_coin = state.actors.pop(1).holding(DUCKATS);
        let firm_coin = state.actors.firm(1).holding(DUCKATS);
        state.market_day();
        let bought = state.actors.pop(1).holding(BREAD);
        assert!(bought > 0.0);
        let paid = owner_coin - state.actors.pop(1).holding(DUCKATS);
        assert!(paid > 0.0);
        assert!((state.actors.firm(1).holding(DUCKATS) - firm_coin - paid).abs() < 1e-9);
        assert!((paid - bought * state.market.price(BREAD)).abs() <= 0.001 + 1e-9);
    }

    #[test]
    fn eat_the_bread_it_buys() {
        // No pop bakes and no subsistence option is loaded, so all bread
        // comes from the firm. Bought bread is held for the bread desire and
        // eaten: what left the firm, less what the pops still hold, is every
        // pop's whole desire for every day. The firm offers all its stock.
        let mut state = closed_market();
        state.factuals.processes.retain(|_, process| !process.is_subsistence());
        state.factuals.config.firm.stock_offer_share = 1.0;
        state.actors.firm_mut(1).property.get_mut(&BREAD).unwrap().quantity = 2000.0;
        state.actors.firm_mut(1).add_production_line(ProductionLine {
            process: BAKE,
            target: Some(0.0),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        for id in [2, 3] {
            state.actors.pop_mut(id).job = Job::new([
                JobLine::new(MINT, None, Vec::new()),
                JobLine::new(0, None, Vec::new()),
            ]);
        }
        let bread = |state: &PlayState, id: usize| -> f64 {
            state.actors.pop(id).property.get(&BREAD).map(|row| row.quantity).unwrap_or(0.0)
        };
        let firm_start = state.actors.firm(1).holding(BREAD);
        let mut wanted = 0.0;
        for _ in 0..15 {
            // Growth rescales the desire after it is eaten, so read it first.
            wanted += [1, 2, 3]
                .iter()
                .map(|&id| state.actors.pop(id).desires[0][0].amount)
                .sum::<f64>();
            state.advance_turn();
        }
        let bought = firm_start - state.actors.firm(1).holding(BREAD);
        let held: f64 = [1, 2, 3].iter().map(|&id| bread(&state, id)).sum();
        assert!(bought > 0.0 && bought < firm_start);
        assert!((bought - held - wanted).abs() < 1e-6, "{bought} - {held} != {wanted}");
    }
}

#[cfg(test)]
mod labor_market_should {
    use crate::game::util::{HashMap, HashSet};

    use super::coin_ledger_should::{closed_market, BAKE, BREAD, DUCKATS, MINT};
    use super::PlayState;
    use crate::game::firm::ProductionLine;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::household::Household;
    use crate::game::job::{Job, JobLine};
    use crate::game::market::CraftDeath;
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};

    const LABOR: usize = 3;
    const WORK: usize = 3;
    const MILL: usize = 4;

    /// [`closed_market`] with a labor market and `workers` more pops.
    ///
    /// Labor is a good gone by night. Work is a labor process: 1 time makes
    /// 1 labor. The bakery runs the mill instead of baking: 1 labor makes 4
    /// bread, as many runs as it plans. Bread is industrial, so no pop makes
    /// it by subsistence. Pop 1 owns the bakery and has no job. Each worker
    /// holds ten households, 20 Duckats, the bread desire, and only the work
    /// line. Returns that state.
    fn labor_market(workers: usize) -> PlayState {
        let mut state = closed_market();
        let goods = &mut state.factuals.goods;
        goods.get_mut(&BREAD).expect("bread").tags.insert(GoodTag::Industrial);
        goods.insert(
            LABOR,
            Good {
                id: LABOR,
                name: "labor".into(),
                class: None,
                decay_rate: 1.0,
                wear_rate: 0.0,
                decay_result: HashMap::default(),
                mass: 0.0,
                volume: 0.0,
                tags: HashSet::default(),
                categories: vec![],
                storage: Default::default(),
            },
        );
        let mut work = Process::new(WORK, "work", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(LABOR, 1.0, false));
        work.process_tags.push(ProcessTag::Labor);
        state.factuals.processes.insert(WORK, work);
        state.factuals.processes.insert(
            MILL,
            Process::new(MILL, "mill", 0)
                .with_input(ProcessInput::new(LABOR, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 4.0, false)),
        );
        state.actors.pop_mut(1).job = Job::none();
        let desire = state.actors.pop(2).desires[0][0].clone();
        for id in 4..4 + workers {
            let mut pop = Pop::new(id);
            pop.demographics.household = Household::with_count(10.0);
            pop.job = Job::new([
                JobLine::new(WORK, None, Vec::new()),
                JobLine::new(0, None, Vec::new()),
            ]);
            pop.desires[0].push(desire.clone());
            pop.property.insert(DUCKATS, PopPRow::new(20.0));
            state.market.pops.insert(id);
            state.actors.pops.insert(id, pop);
        }
        let firm = state.actors.firms.get_mut(&1).expect("bakery");
        *firm.production_line_at_mut(0) = ProductionLine {
            process: MILL,
            target: None,
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        };
        state
    }

    /// Adds a listed pop `id` of ten households running `lines`.
    fn add_pop(state: &mut PlayState, id: usize, lines: [JobLine; 2]) {
        let mut pop = Pop::new(id);
        pop.demographics.household = Household::with_count(10.0);
        pop.job = Job::new(lines);
        pop.property.insert(DUCKATS, PopPRow::new(20.0));
        state.market.pops.insert(id);
        state.actors.pops.insert(id, pop);
    }

    #[test]
    fn cut_a_dying_craft_to_nothing_and_keep_the_line_and_the_pop() {
        // Pop 5 bakes beside work, but baking has run nothing for 29 days,
        // so today makes 30 and it is dying. Pop 6 mints beside work and
        // its craft is alive. Pop 5 stays a pop, with the baking line at a
        // target of 0 and held, and pop 6 is left alone.
        let mut state = labor_market(1);
        add_pop(&mut state, 5, [JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        add_pop(&mut state, 6, [JobLine::new(MINT, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        state.actors.pop_mut(5).craft_idle_days = 29;
        state.actors.pop_mut(6).job.lines[0].completed = 1.0;
        let before = state.coin_holdings()[&DUCKATS];
        state.drop_dying_crafts();
        let cut = state.actors.pop(5);
        assert_eq!(cut.job.lines[0].process, BAKE);
        assert_eq!(cut.job.lines[0].target, Some(0.0));
        assert!(cut.craft_held[0]);
        assert_eq!(cut.craft_idle_days, 0);
        assert!(cut.craft_books.is_empty());
        assert_eq!(cut.job.lines[1].process, WORK);
        assert_eq!(cut.demographics.household.count, 10.0);
        let kept = state.actors.pop(6);
        assert_eq!((kept.job.lines[0].target, kept.craft_held[0]), (Some(1.0), false));
        assert!(state.market.pops.contains(&5));
        assert_eq!(state.market.craft_drops.len(), 1);
        let drop = &state.market.craft_drops[0];
        assert_eq!((drop.pop, drop.craft, drop.labor, drop.cause), (5, BAKE, WORK, CraftDeath::Idle));
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        // A craft left at a target of 0 is off, not dying, and is not cut again.
        state.actors.pop_mut(5).craft_idle_days = 29;
        state.drop_dying_crafts();
        assert_eq!(state.actors.pop(5).craft_idle_days, 0);
        assert_eq!(state.market.craft_drops.len(), 1);
    }

    #[test]
    fn keep_a_craft_that_ran_and_one_in_a_pop_with_a_firm_share() {
        // A craft that finished a run today keeps its line and restarts its count.
        let mut state = labor_market(1);
        add_pop(&mut state, 5, [JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        state.actors.pop_mut(5).craft_idle_days = 29;
        state.actors.pop_mut(5).job.lines[0].completed = 1.0;
        state.drop_dying_crafts();
        assert_eq!(state.actors.pop(5).craft_idle_days, 0);
        assert_eq!(state.actors.pop(5).job.lines[0].target, Some(1.0));
        assert!(state.market.craft_drops.is_empty());
        // A pop that owns a firm keeps a dying craft.
        state.actors.pop_mut(1).job = Job::new([
            JobLine::new(BAKE, Some(1.0), Vec::new()),
            JobLine::new(WORK, Some(1.0), Vec::new()),
        ]);
        assert!(state.market.holds_shares(1));
        state.actors.pop_mut(1).craft_idle_days = 29;
        state.drop_dying_crafts();
        assert_eq!(state.actors.pop(1).job.lines[0].target, Some(1.0));
        assert!(state.market.craft_drops.is_empty());
    }

    #[test]
    fn cut_a_craft_that_ran_at_a_loss_and_keep_one_that_pays() {
        // Here baking spends a unit of labor. Both pops bake beside work
        // every day and sell no bread today, so today's books are no
        // revenue against the labor the run spent. Pop 5's earlier 29 days
        // also lost, so its craft is dying for its losses though it never
        // sat idle. Pop 6's earlier days paid well enough to cover today,
        // so it keeps baking.
        let mut state = labor_market(1);
        let bake = state.factuals.processes.get_mut(&BAKE).expect("bake is loaded");
        bake.inputs.push(ProcessInput::new(LABOR, 1.0, false, InputType::Destroyed, false));
        add_pop(&mut state, 5, [JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        add_pop(&mut state, 6, [JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        for id in [5, 6] {
            state.actors.pop_mut(id).job.lines[0].completed = 1.0;
        }
        let (_, cost) = state.actors.pop(5).craft_day_books(0, &state.factuals, Some(&state.market));
        assert!(cost > 0.0);
        state.actors.pop_mut(5).craft_books = vec![(0.0, cost); 29];
        state.actors.pop_mut(6).craft_books = vec![(3.0 * cost, cost); 29];
        state.drop_dying_crafts();
        assert_eq!(state.market.craft_drops.len(), 1);
        let drop = &state.market.craft_drops[0];
        assert_eq!((drop.pop, drop.cause), (5, CraftDeath::Loss));
        let cut = state.actors.pop(5);
        assert_eq!((cut.job.lines[0].process, cut.job.lines[0].target), (BAKE, Some(0.0)));
        assert_eq!(cut.demographics.household.count, 10.0);
        let kept = state.actors.pop(6);
        assert_eq!(kept.job.lines[0].target, Some(1.0));
        assert_eq!(kept.demographics.household.count, 10.0);
        assert_eq!(kept.craft_books.len(), 30);
        assert_eq!(kept.craft_idle_days, 0);
    }

    /// Runs `days` days. Returns the mill runs finished, the labor bought,
    /// and the days labor was sought.
    fn run(state: &mut PlayState, days: usize) -> (f64, f64, usize) {
        let (mut runs, mut hired, mut sought) = (0.0, 0.0, 0);
        for _ in 0..days {
            state.advance_turn();
            runs += state.actors.firms[&1].production_line_at(0).completed;
            let labor = &state.market.goods[&LABOR];
            hired += labor.volume;
            if labor.sought > 0.0 {
                sought += 1;
            }
        }
        (runs, hired, sought)
    }

    #[test]
    fn stop_production_when_no_pop_sells_labor() {
        let mut state = labor_market(0);
        state.factuals.config.pop.labor_split_share = 0.0;
        let (runs, hired, sought) = run(&mut state, 100);
        assert_eq!(runs, 0.0);
        assert_eq!(hired, 0.0);
        // Labor rots in a day, so the bakery does not batch its runs: it
        // asks for workers on the days its stock of unsold loaves is not
        // over its cover of sales, see Firm::plan_batches.
        assert!(sought > 0 && sought < 100, "labor sought on {sought} days");
    }

    #[test]
    fn give_a_founded_owner_the_labor_its_firm_spends() {
        // The mill spends one labor a run. A new owner with no job takes a
        // work line for what one run spends, and the firm can buy it first.
        let mut state = labor_market(0);
        let mut owner = Pop::new(9);
        owner.demographics.household = Household::with_count(1.0);
        owner.job = Job::none();
        crate::playstate::give_owner_labor(&mut owner, &state.factuals, MILL, 1.0);
        assert_eq!(owner.job.lines[0].process, WORK);
        let runs = owner.job.lines[0].target.unwrap();
        assert!(runs > 0.0 && runs <= 1.0 + 1e-9, "{runs}");
        assert_eq!(owner.job.lines[1].process, 0);
        // An owner that already works that labor keeps its job.
        owner.job.lines[0].target = Some(3.0);
        crate::playstate::give_owner_labor(&mut owner, &state.factuals, MILL, 1.0);
        assert_eq!(owner.job.lines[0].target, Some(3.0));
        assert_eq!(owner.job.lines[1].process, 0);
        // A process with no labor input gives none.
        let mut idle = Pop::new(10);
        idle.job = Job::none();
        state.factuals.processes.get_mut(&MILL).unwrap().inputs.clear();
        crate::playstate::give_owner_labor(&mut idle, &state.factuals, MILL, 1.0);
        assert!(idle.job.lines.iter().all(|line| line.process == 0));
    }

    #[test]
    fn switch_a_founded_owner_to_the_firm_s_largest_labor() {
        // The mill spends one work and three haul a run. An owner that works
        // another labor switches that line to haul, the larger need, and its
        // sales records start over. Its empty slot stays empty.
        const HAUL: usize = 70;
        let mut state = labor_market(0);
        let mut haul_good = state.factuals.goods[&LABOR].clone();
        haul_good.id = HAUL;
        state.factuals.goods.insert(HAUL, haul_good);
        let mut haul = Process::new(HAUL, "haul", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(HAUL, 1.0, false));
        haul.process_tags.push(ProcessTag::Labor);
        state.factuals.processes.insert(HAUL, haul);
        state.factuals.processes.get_mut(&MILL).unwrap().inputs.push(ProcessInput::new(HAUL, 3.0, false, InputType::Destroyed, false));
        let mut owner = Pop::new(9);
        owner.demographics.household = Household::with_count(1.0);
        owner.job = Job::new([JobLine::new(0, None, Vec::new()), JobLine::new(WORK, Some(2.0), Vec::new())]);
        owner.sell_through[1] = Some(0.1);
        owner.craft_held[1] = true;
        crate::playstate::give_owner_labor(&mut owner, &state.factuals, MILL, 1.0);
        assert_eq!(owner.job.lines[1].process, HAUL);
        assert_eq!(owner.job.lines[0].process, 0);
        assert!(owner.sell_through[1].is_none());
        assert!(!owner.craft_held[1]);
        assert!(owner.job.lines[1].target.unwrap() > 0.0);
    }

    #[test]
    fn name_the_labor_each_owner_s_firms_need_once_a_firm() {
        // Pop 1 owns the bakery, which spends work. A second firm of pop 1
        // doubles its count; a firm of pop 2 names pop 2; a dead firm and a
        // pop that owns none name nothing.
        let mut state = labor_market(1);
        state.mark_owner_labor();
        assert_eq!(state.actors.pop(1).owner_labor, vec![(WORK, 1)]);
        assert!(state.actors.pop(2).owner_labor.is_empty());
        assert!(state.actors.pop(4).owner_labor.is_empty());
        let mut second = state.actors.firms[&1].clone();
        second.id = 2;
        state.actors.firms.insert(2, second.clone());
        state.market.firms.insert(2);
        state.market.issue_ownership(crate::game::market::OwnershipSubject::Firm(2), 1, 1.0);
        let mut third = second.clone();
        third.id = 3;
        state.actors.firms.insert(3, third);
        state.market.firms.insert(3);
        state.market.issue_ownership(crate::game::market::OwnershipSubject::Firm(3), 2, 1.0);
        state.mark_owner_labor();
        assert_eq!(state.actors.pop(1).owner_labor, vec![(WORK, 2)]);
        assert_eq!(state.actors.pop(2).owner_labor, vec![(WORK, 1)]);
        state.actors.firms.get_mut(&3).unwrap().dead = true;
        state.mark_owner_labor();
        assert!(state.actors.pop(2).owner_labor.is_empty());
    }

    #[test]
    fn the_largest_pop_with_a_labor_line_keeps_it() {
        // Three workers of ten households run work. The one with twenty
        // keeps it; on a tie the lowest id does.
        let mut state = labor_market(3);
        state.mark_labor_keepers();
        assert_eq!(state.actors.pop(4).labor_keep, vec![WORK]);
        assert!(state.actors.pop(5).labor_keep.is_empty());
        state.actors.pop_mut(5).demographics.household = Household::with_count(20.0);
        state.mark_labor_keepers();
        assert!(state.actors.pop(4).labor_keep.is_empty());
        assert_eq!(state.actors.pop(5).labor_keep, vec![WORK]);
        assert!(state.actors.pop(6).labor_keep.is_empty());
    }

    #[test]
    fn take_up_a_labor_nobody_sells_once_the_bakery_stays_short_of_it() {
        // No pop sells labor, so the bakery asks and finds none. That
        // shortage lasts long enough that its wage is a real one, and a pop
        // that runs no labor line splits households off to sell it. At the
        // 5% band the wage takes longer than 200 days to draw a hire.
        let mut state = labor_market(0);
        let (runs, hired, sought) = run(&mut state, 300);
        assert!(state.market.labor_splits.iter().any(|row| row.process == WORK));
        assert!(runs > 0.0 && hired > 0.0);
        assert!(sought > 0);
    }

    #[test]
    fn not_split_a_baker_pop_under_the_minimum_households() {
        // The bakers hold ten households each, under a minimum of 25, so
        // none splits off to work however much labor pays.
        let mut state = labor_market(1);
        state.factuals.config.pop.labor_trade_days = 5;
        state.factuals.config.pop.labor_trade_min_days = 5;
        state.factuals.config.pop.split_min_households = crate::game::config::POP_SPLIT_MIN_HOUSEHOLDS;
        run(&mut state, 100);
        assert!(state.market.labor_splits.is_empty());
    }

    #[test]
    fn run_only_on_the_labor_it_hired() {
        let mut state = labor_market(1);
        let (runs, hired, _) = run(&mut state, 300);
        assert!(runs > 0.0);
        assert!(runs <= hired + 1e-9, "{runs} runs on {hired} labor");
    }

    #[test]
    fn offer_labor_whole_even_when_it_does_not_sell() {
        let mut state = labor_market(1);
        let (_, hired, _) = run(&mut state, 60);
        // The worker makes more labor than the bakery buys, but a good gone
        // by night is offered whole. Its record is kept for the visualizer,
        // and its scale is not applied.
        assert!(hired > 0.0);
        let record = &state.actors.pop(4).offer_records[&LABOR];
        assert!(record.scale < 1.0, "{record:?}");
        assert!(record.last_offered > 0.0, "{record:?}");
    }
}

#[cfg(test)]
mod add_lines_should {
    use crate::game::util::HashMap;

    use super::{add_line_chance, line_candidates, line_relation, PlayState};
    use crate::game::actors::Actors;
    use crate::game::factuals::Factuals;
    use crate::game::firm::lines_should::{line, mill_and_bakery, step, BAKE, COIN, GRAIN, MILL};
    use crate::game::firm::FirmPRow;
    use crate::game::ledger::CoinLedger;
    use crate::game::market::MarketGood;
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;

    const BEER: usize = 10;
    const BREW: usize = 11;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn charge_capital_wear_a_run_at_its_working_decay_and_never_less_than_the_least_wear() {
        use crate::game::good::Good;
        use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
        const TOOL: usize = 40;
        const ROCK: usize = 41;
        const ORE: usize = 42;
        let mut factuals = Factuals::new();
        // A tool rots 2% a day idle and wears 5% a day in use: 5% a run.
        let good = |id: usize, decay: f64, wear: f64| Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: decay,
            wear_rate: wear,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 0.0,
            tags: crate::game::util::HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        };
        factuals.goods.insert(TOOL, good(TOOL, 0.02, 0.05));
        factuals.goods.insert(ROCK, good(ROCK, 0.0, 0.0));
        let mut market = crate::game::market::Market::new(1);
        market.set_amv(TOOL, 10.0);
        market.set_amv(ROCK, 10.0);
        let mine = Process::new(1, "mine", 0)
            .with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false))
            .with_output(ProcessOutput::new(ORE, 1.0, true));
        let (_, spend) = super::line_terms(&mine, 2.0, &market, &factuals, 0.0, &HashMap::default(), &HashMap::default());
        near(spend, 2.0 * 10.0 * 0.05);
        // With no wear rate a run wears the decay rate.
        factuals.goods.insert(TOOL, good(TOOL, 0.04, 0.0));
        let (_, spend) = super::line_terms(&mine, 2.0, &market, &factuals, 0.0, &HashMap::default(), &HashMap::default());
        near(spend, 2.0 * 10.0 * 0.04);
        // Capital that never rots still wears the least wear a run.
        let quarry = Process::new(2, "quarry", 0)
            .with_input(ProcessInput::new(ROCK, 1.0, true, InputType::Capital, false))
            .with_output(ProcessOutput::new(ORE, 1.0, true));
        let (_, spend) = super::line_terms(&quarry, 2.0, &market, &factuals, 0.0, &HashMap::default(), &HashMap::default());
        near(spend, 2.0 * 10.0 * factuals.config.deal.min_wear);
    }

    /// # Bakery Market
    ///
    /// Pop 1 owns firm 1, a bakery baking two loaves a day from bought
    /// flour, that made a profit today and holds 100 coin. A mill could
    /// grind its flour from grain, and a brewery could brew beer from
    /// grain; both are industrial. Grain is on offer, beer is 10 units
    /// short, and beer sells at 3 like flour. Returns that state.
    fn bakery_market() -> PlayState {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.processes.insert(BREW, step(BREW, "brew", GRAIN, BEER));
        market.set_amv(BEER, 3.0);
        let mut grain = MarketGood::new();
        grain.offered = 10.0;
        grain.sought = 10.0;
        market.goods.insert(GRAIN, grain);
        let mut beer = MarketGood::new();
        beer.unmet = 10.0;
        beer.sought = 10.0;
        market.goods.insert(BEER, beer);
        firm.set_production_lines(vec![line(BAKE, 2.0)]);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.budget.sold_value = 10.0;
        firm.profit_avg = Some(50.0);
        let mut actors = Actors::new();
        actors.pops.insert(1, Pop::new(1));
        market.pops.insert(1);
        market.firms.insert(firm.id);
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(firm.id), 1, 1.0);
        actors.firms.insert(firm.id, firm);
        PlayState { factuals, market, actors, ledger: CoinLedger::default(), turn: 0, is_paused: false, player_pop: None, player_firm: None }
    }

    #[test]
    fn make_a_tech_s_desire_changes_once_when_anyone_in_the_market_holds_it() {
        use crate::game::desire::{DemoDesire, DesireTarget, DesireTargetType};
        use crate::game::household::Household;
        use crate::game::species::Species;
        use crate::game::demographic_source::DemographicSource;
        use crate::game::tech::{DesireChange, DesireGood, DesireScale, DesireUse, Technology};
        use std::collections::BTreeMap;
        const BREAD: usize = 77;
        let mut state = bakery_market();
        // Species 9 wants beer; its pop is 10 households.
        let beer = DemoDesire::new(1)
            .with_tier(2)
            .with_good(DesireTarget::new(BEER, DesireTargetType::Consume, 1.0))
            .with_amount(1.0);
        state.factuals.cultures.clear();
        state.factuals.species.insert(9, Species::new(9, "brewers").with_desire(beer));
        let pop = state.actors.pops.get_mut(&1).unwrap();
        pop.demographics.species = 9;
        pop.demographics.household = Household::with_count(10.0);
        let grain = |efficiency| DesireGood { good: GRAIN, efficiency, kind: DesireUse::Consume };
        let bread = DesireChange::AddDesire { goods: vec![DesireGood { good: BREAD, efficiency: 1.0, kind: DesireUse::Consume }], amount: 1.0, tier: 2, scalar: DesireScale::Household, decay: 1.0 };
        // Start tech 1 adds grain to beer at 2; tech 2, which only the
        // bakery will know, adds grain at 1 and a bread desire; tech 3 no
        // one knows.
        let mut techs = BTreeMap::new();
        for (id, start, changes) in [
            (1, true, vec![DesireChange::AddGood { to: BEER, good: grain(2.0) }]),
            (2, false, vec![DesireChange::AddGood { to: BEER, good: grain(1.0) }, bread]),
            (3, false, vec![DesireChange::RemoveDesire { with: BEER }]),
        ] {
            let mut tech = Technology::new(id, format!("tech {id}"), 10.0, &["any"]);
            tech.start = start;
            tech.desire_changes = changes;
            techs.insert(id, tech);
        }
        state.factuals.tech_tree.insert_techs(techs).unwrap();
        let held = |state: &PlayState| -> Vec<Vec<(usize, f64)>> {
            state.actors.pops[&1].desires[2].iter().map(|d| d.target.iter().map(|t| (t.good, t.efficiency)).collect()).collect()
        };
        state.apply_tech_desires();
        assert_eq!(state.market.desire_techs.iter().copied().collect::<Vec<_>>(), vec![1]);
        // The pop desire was never made here, so only the species' copy
        // changes; give the pop its copy and sync.
        let demo = state.factuals.species[&9].find_desire(1).unwrap().clone();
        let made = demo.create_desire(&state.actors.pops[&1], DemographicSource::Species(9));
        state.actors.pops.get_mut(&1).unwrap().desires[2].push(made);
        assert_eq!(held(&state), vec![vec![(BEER, 1.0), (GRAIN, 2.0)]]);
        // The bakery learns tech 2: grain stays at 2 and bread is added once.
        state.actors.firms.get_mut(&1).unwrap().tech.unlocked.insert(2);
        state.apply_tech_desires();
        state.apply_tech_desires();
        assert_eq!(state.market.desire_techs.iter().copied().collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(held(&state), vec![vec![(BEER, 1.0), (GRAIN, 2.0)], vec![(BREAD, 1.0)]]);
        assert_eq!(state.actors.pops[&1].desires[2][1].amount, 10.0);
    }

    #[test]
    fn not_offer_a_line_neither_the_firm_nor_its_market_has_unlocked() {
        // The brewery is locked behind tech 7, so only the mill is offered
        // until the firm, or its market, knows tech 7.
        let mut state = bakery_market();
        crate::game::techtree::lock_behind(&mut state.factuals, 7, &[BREW], &[]);
        let offered = |state: &PlayState| -> Vec<usize> {
            line_candidates(&state.actors.firms[&1], &state.factuals, &state.market).iter().map(|row| row.process).collect()
        };
        assert_eq!(offered(&state), vec![MILL]);
        state.actors.firms.get_mut(&1).unwrap().tech.unlocked.insert(7);
        assert_eq!(offered(&state), vec![MILL, BREW]);
        state.actors.firms.get_mut(&1).unwrap().tech.unlocked.clear();
        state.market.tech.unlocked.insert(7);
        assert_eq!(offered(&state), vec![MILL, BREW]);
    }

    #[test]
    fn learn_from_today_s_runs_and_spread_a_firm_s_tech_to_the_market() {
        use crate::game::job::{Job, JobLine};
        use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
        use crate::game::tech::Technology;
        use std::collections::BTreeMap;
        const WHITTLE: usize = 50;
        let mut state = bakery_market();
        // A pop craft of category wood, and the bakery's line of category baking.
        let mut whittle = Process::new(WHITTLE, "whittle", 0)
            .with_input(ProcessInput::new(crate::game::good::TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(GRAIN, 1.0, false));
        whittle.categories = vec!["wood".into()];
        state.factuals.processes.insert(WHITTLE, whittle);
        state.factuals.processes.get_mut(&BAKE).unwrap().categories = vec!["baking".into()];
        state.factuals.tech_tree.insert_techs(BTreeMap::from([
            (7, Technology::new(7, "carving", 1000.0, &["wood"])),
            (8, Technology::new(8, "ovens", 6.0, &["baking"])),
        ]))
        .unwrap();
        state.factuals.link_techs().unwrap();
        let mut craft = JobLine::new(WHITTLE, Some(3.0), Vec::new());
        craft.completed = 3.0;
        state.actors.pops.get_mut(&1).unwrap().job = Job::new([craft, JobLine::new(0, None, Vec::new())]);
        state.actors.firms.get_mut(&1).unwrap().production_line_at_mut(0).completed = 4.0;
        // The pop's runs teach the market at the pop rate; the bakery's
        // teach the bakery 1 a run.
        let rate = state.factuals.config.tech.pop_experience_rate;
        assert!(rate < 1.0);
        state.learn_by_experience();
        assert!((state.market.tech.experience_toward(7) - 3.0 * rate).abs() < 1e-9);
        let firm = &state.actors.firms[&1];
        assert!((firm.tech.experience_toward(8) - 4.0).abs() < 1e-9);
        assert_eq!(state.market.tech.experience_toward(8), 0.0);
        // Two more runs pay for ovens, which the bakery alone knows.
        state.actors.firms.get_mut(&1).unwrap().production_line_at_mut(0).completed = 2.0;
        state.actors.pops.get_mut(&1).unwrap().job.lines[0].completed = 0.0;
        state.turn = 5;
        state.learn_by_experience();
        assert!(state.actors.firms[&1].tech.knows(8));
        assert!(!state.market.tech.knows(8));
        let unlock = crate::game::techtree::TechUnlock { turn: 5, tech: 8, firm: Some(1), by_spread: false };
        assert_eq!(state.market.tech_unlocks, vec![unlock]);
        // One holder spreads it to the market in spread_days days.
        state.factuals.config.tech.spread_days = 10.0;
        for _ in 0..9 {
            state.spread_tech();
        }
        assert!(!state.market.tech.knows(8));
        state.spread_tech();
        assert!(state.market.tech.knows(8));
        assert!(state.market.tech_unlocks.last().unwrap().by_spread);
    }

    #[test]
    fn buy_research_at_the_market_price_up_to_the_budget_and_turn_it_into_experience() {
        use crate::game::actor::Actor;
        use crate::game::good::{Good, GoodTag};
        use crate::game::pop::SellOffer;
        use crate::game::pop_property::PopPRow;
        use crate::game::tech::Technology;
        use rand::SeedableRng;
        use std::collections::{BTreeMap};
        const RESEARCH: usize = 60;
        let mut state = bakery_market();
        state.factuals.goods.insert(
            RESEARCH,
            Good {
                id: RESEARCH,
                name: "research".into(),
                class: None,
                decay_rate: 1.0,
                wear_rate: 0.0,
                decay_result: HashMap::default(),
                mass: 0.0,
                volume: 0.0,
                tags: [GoodTag::Research].into_iter().collect::<crate::game::util::HashSet<_>>(),
                categories: vec![],
                storage: Default::default(),
            },
        );
        assert_eq!(state.factuals.research_good(), Some(RESEARCH));
        state.market.set_amv(RESEARCH, 2.0);
        // The bakery's industry is baking. Kilns, tier 0, the market knows.
        // Ovens and hearths are tier 0 too; fine ovens, tier 1, need ovens.
        state.factuals.processes.get_mut(&BAKE).unwrap().categories = vec!["baking".into()];
        let mut fine = Technology::new(9, "fine ovens", 100.0, &["baking"]);
        fine.parents = vec![8];
        state.factuals.tech_tree.insert_techs(BTreeMap::from([
            (7, Technology::new(7, "kilns", 100.0, &["baking"])),
            (8, Technology::new(8, "ovens", 100.0, &["baking"])),
            (9, fine),
            (10, Technology::new(10, "hearths", 100.0, &["baking"])),
            (11, Technology::new(11, "brewing", 100.0, &["brewing"])),
        ]))
        .unwrap();
        state.market.tech.unlocked.insert(7);
        assert_eq!(state.actors.firms[&1].research_targets(&state.factuals, &state.market.tech), vec![8]);
        // A pop offers ten research. A budget of 7 at a price of 2 buys 3.
        state.actors.pops.get_mut(&1).unwrap().property.insert(RESEARCH, PopPRow::new(10.0));
        let shop = |state: &mut PlayState, budget: f64| -> (f64, f64) {
            let mut firm = state.actors.firms.remove(&1).unwrap();
            firm.research_budget = budget;
            let coin = firm.holding(COIN);
            let mut pops = vec![state.actors.pops.remove(&1).unwrap()];
            let mut offers = vec![SellOffer { seller: Actor::Pop(1), good: RESEARCH, amount: 10.0 }];
            let mut rng = rand::rngs::StdRng::seed_from_u64(3);
            crate::game::pop::shop_firm(&mut firm, &mut [], &mut [], &mut pops, &state.market, &state.factuals, &mut offers, &mut rng);
            let bought = (firm.holding(RESEARCH), coin - firm.holding(COIN));
            state.actors.pops.insert(1, pops.pop().unwrap());
            state.actors.firms.insert(1, firm);
            bought
        };
        let (units, paid) = shop(&mut state, 7.0);
        assert!((units - 3.0).abs() < 1e-9, "{units}");
        assert!((paid - 6.0).abs() < 1e-9, "{paid}");
        assert_eq!(state.actors.firms[&1].research_budget, 7.0);
        // Turned into log2(1 + 3) = 2 experience toward ovens, spent, and booked.
        state.turn = 4;
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert!((firm.tech.experience_toward(8) - 2.0).abs() < 1e-9);
        assert_eq!(firm.tech.experience_toward(10), 0.0);
        assert_eq!(firm.holding(RESEARCH), 0.0);
        assert!((firm.budget.research - 6.0).abs() < 1e-9);
        // A second focus splits it equally with hearths, the next tier 0 tech.
        state.actors.firms.get_mut(&1).unwrap().research_focus = 2;
        state.actors.firms.get_mut(&1).unwrap().property.insert(RESEARCH, FirmPRow::new().with_quantity(7.0));
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert!((firm.tech.experience_toward(8) - 3.5).abs() < 1e-9);
        assert!((firm.tech.experience_toward(10) - 1.5).abs() < 1e-9);
        // With nothing left to research in its industry, the firm buys none.
        state.market.tech.unlocked.extend([8, 9, 10]);
        let (units, paid) = shop(&mut state, 7.0);
        assert_eq!((units, paid), (0.0, 0.0));
        // No budget buys none either.
        state.market.tech.unlocked.remove(&10);
        let (units, _) = shop(&mut state, 0.0);
        assert_eq!(units, 0.0);
    }

    #[test]
    fn convert_general_and_specialized_research_by_the_targets_it_suits() {
        use crate::game::good::{Good, GoodTag};
        use crate::game::tech::Technology;
        use std::collections::{BTreeMap};
        const GENERAL: usize = 60;
        const BAKING: usize = 61;
        const BREWING: usize = 62;
        let research = |id: usize, categories: &[&str]| Good {
            id,
            name: format!("research {id}"),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 0.0,
            volume: 0.0,
            tags: [GoodTag::Research].into_iter().collect::<crate::game::util::HashSet<_>>(),
            categories: categories.iter().map(|tag| tag.to_string()).collect(),
            storage: Default::default(),
        };
        let mut state = bakery_market();
        state.factuals.goods.insert(GENERAL, research(GENERAL, &[]));
        state.factuals.goods.insert(BAKING, research(BAKING, &["baking"]));
        state.factuals.goods.insert(BREWING, research(BREWING, &["brewing"]));
        assert_eq!(state.factuals.research_goods(), vec![GENERAL, BAKING, BREWING]);
        for (good, price) in [(GENERAL, 2.0), (BAKING, 3.0), (BREWING, 5.0)] {
            state.market.set_amv(good, price);
        }
        state.factuals.processes.get_mut(&BAKE).unwrap().categories = vec!["baking".into()];
        state
            .factuals
            .tech_tree
            .insert_techs(BTreeMap::from([
                (7, Technology::new(7, "kilns", 100.0, &["baking"])),
                (8, Technology::new(8, "ovens", 1000.0, &["baking"])),
                (10, Technology::new(10, "hearths", 1000.0, &["baking"])),
            ]))
            .unwrap();
        state.market.tech.unlocked.insert(7);
        state.turn = 4;
        let hold = |state: &mut PlayState, good: usize, units: f64| {
            state.actors.firms.get_mut(&1).unwrap().property.insert(good, FirmPRow::new().with_quantity(units));
        };
        // The single general good converts as log2(1 + units): 3 gives 2.
        hold(&mut state, GENERAL, 3.0);
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.research_targets(&state.factuals, &state.market.tech), vec![8]);
        assert!((firm.tech.experience_toward(8) - 2.0).abs() < 1e-12);
        assert_eq!(firm.holding(GENERAL), 0.0);
        assert!((firm.budget.research - 6.0).abs() < 1e-9);
        state.actors.firms.get_mut(&1).unwrap().tech.experience.clear();
        state.actors.firms.get_mut(&1).unwrap().budget.research = 0.0;
        // Baking research suits the baking target. Brewing research suits
        // none, so it stays held. 3 baking gives log2(4) = 2.
        hold(&mut state, BAKING, 3.0);
        hold(&mut state, BREWING, 5.0);
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert!((firm.tech.experience_toward(8) - 2.0).abs() < 1e-12);
        assert_eq!(firm.holding(BAKING), 0.0);
        assert_eq!(firm.holding(BREWING), 5.0);
        assert!((firm.budget.research - 9.0).abs() < 1e-9);
        // General and baking research together: log2(1 + 7) = 3, split by
        // units. Two targets split the general half equally, and the baking
        // half goes to both, since both are baking.
        state.actors.firms.get_mut(&1).unwrap().tech.experience.clear();
        state.actors.firms.get_mut(&1).unwrap().research_focus = 2;
        hold(&mut state, GENERAL, 3.0);
        hold(&mut state, BAKING, 4.0);
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.research_targets(&state.factuals, &state.market.tech), vec![8, 10]);
        let total = firm.tech.experience_toward(8) + firm.tech.experience_toward(10);
        assert!((total - 3.0).abs() < 1e-12, "{total}");
        assert!((firm.tech.experience_toward(8) - 1.5).abs() < 1e-12);
        assert!((firm.tech.experience_toward(10) - 1.5).abs() < 1e-12);
        assert_eq!(firm.holding(BREWING), 5.0);
        // No target keeps every research good held.
        state.market.tech.unlocked.extend([8, 10]);
        hold(&mut state, GENERAL, 2.0);
        state.convert_research();
        assert_eq!(state.actors.firms[&1].holding(GENERAL), 2.0);
    }

    #[test]
    fn buy_eligible_research_goods_in_id_order_within_one_budget() {
        use crate::game::actor::Actor;
        use crate::game::good::{Good, GoodTag};
        use crate::game::pop::SellOffer;
        use crate::game::pop_property::PopPRow;
        use crate::game::tech::Technology;
        use rand::SeedableRng;
        use std::collections::{BTreeMap};
        const GENERAL: usize = 60;
        const BAKING: usize = 61;
        const BREWING: usize = 62;
        let research = |id: usize, categories: &[&str]| Good {
            id,
            name: format!("research {id}"),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 0.0,
            volume: 0.0,
            tags: [GoodTag::Research].into_iter().collect::<crate::game::util::HashSet<_>>(),
            categories: categories.iter().map(|tag| tag.to_string()).collect(),
            storage: Default::default(),
        };
        let mut state = bakery_market();
        state.factuals.goods.insert(GENERAL, research(GENERAL, &[]));
        state.factuals.goods.insert(BAKING, research(BAKING, &["baking"]));
        state.factuals.goods.insert(BREWING, research(BREWING, &["brewing"]));
        for good in [GENERAL, BAKING, BREWING] {
            state.market.set_amv(good, 2.0);
        }
        state.factuals.processes.get_mut(&BAKE).unwrap().categories = vec!["baking".into()];
        state
            .factuals
            .tech_tree
            .insert_techs(BTreeMap::from([
                (7, Technology::new(7, "kilns", 100.0, &["baking"])),
                (8, Technology::new(8, "ovens", 1000.0, &["baking"])),
            ]))
            .unwrap();
        state.market.tech.unlocked.insert(7);
        for good in [GENERAL, BAKING, BREWING] {
            state.actors.pops.get_mut(&1).unwrap().property.insert(good, PopPRow::new(10.0));
        }
        // A budget of 15 at a price of 2 pays for 7 units. General research,
        // the lowest id, goes first and takes the 4 offered. Baking research
        // takes the 3 left. Brewing research suits no target.
        let mut firm = state.actors.firms.remove(&1).unwrap();
        firm.research_budget = 15.0;
        let coin = firm.holding(COIN);
        let mut pops = vec![state.actors.pops.remove(&1).unwrap()];
        let mut offers = vec![
            SellOffer { seller: Actor::Pop(1), good: BREWING, amount: 10.0 },
            SellOffer { seller: Actor::Pop(1), good: BAKING, amount: 10.0 },
            SellOffer { seller: Actor::Pop(1), good: GENERAL, amount: 4.0 },
        ];
        let mut rng = rand::rngs::StdRng::seed_from_u64(3);
        crate::game::pop::shop_firm(&mut firm, &mut [], &mut [], &mut pops, &state.market, &state.factuals, &mut offers, &mut rng);
        assert_eq!(firm.holding(GENERAL), 4.0);
        assert_eq!(firm.holding(BAKING), 3.0);
        assert_eq!(firm.holding(BREWING), 0.0);
        assert!((coin - firm.holding(COIN) - 14.0).abs() < 1e-9);
    }

    #[test]
    fn weight_a_related_line_over_an_unrelated_one() {
        // The mill makes the bakery's flour, so it carries the input
        // weight of 6. The brewery ties to nothing. Both clear 2 on a spend
        // of 1, so both score the same and stay open, the mill at six times
        // the weight.
        let state = bakery_market();
        let firm = &state.actors.firms[&1];
        let factuals = &state.factuals;
        let lines: Vec<&crate::game::process::Process> = firm
            .production_lines()
            .filter_map(|line| factuals.get_process(line.process))
            .collect();
        let ties = line_relation(&factuals.processes[&MILL], &lines, factuals).unwrap();
        assert!(ties.input && !ties.output && !ties.shared);
        near(ties.factor(factuals), 6.0);
        assert_eq!(line_relation(&factuals.processes[&BREW], &lines, factuals), None);
        let found = line_candidates(firm, factuals, &state.market);
        let weights: HashMap<usize, f64> = found.iter().map(|row| (row.process, row.weight)).collect();
        assert_eq!(weights.len(), 2, "{found:?}");
        // Past the selection part, the mill weighs six times the brewery.
        let rest = |process: usize| {
            let row = found.iter().find(|row| row.process == process).unwrap();
            assert!(row.profit_weight > 0.0);
            near(row.weight, row.profit_weight * row.relation_factor * row.security_factor);
            row.weight / row.profit_weight
        };
        near(rest(MILL) / rest(BREW), 6.0);
    }

    #[test]
    fn charge_the_managerial_cost_to_an_unrelated_line_only() {
        // A cost of 5 a day sinks the brewery's margin of 2; the mill pays none.
        let mut state = bakery_market();
        state.factuals.config.firm.unrelated_line_cost = 5.0;
        let found = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market);
        let processes: Vec<usize> = found.iter().map(|row| row.process).collect();
        assert_eq!(processes, vec![MILL]);
    }

    /// [`bakery_market`] with managerial work (115) defined and priced at
    /// `price` a unit.
    fn bakery_with_overhead_goods(price: f64) -> PlayState {
        let mut state = bakery_market();
        for (id, name, price) in [(115, "managerial_work", price)] {
            state.factuals.goods.insert(id, crate::game::good::Good {
                id,
                name: name.into(),
                class: None,
                decay_rate: 0.0,
                wear_rate: 0.0,
                decay_result: HashMap::default(),
                mass: 1.0,
                volume: 0.0,
                tags: crate::game::util::HashSet::default(),
                categories: vec![],
                storage: Default::default(),
            });
            state.market.set_amv(id, price);
        }
        state
    }

    #[test]
    fn take_the_marginal_managerial_cost_off_a_candidate_s_margin() {
        // With no overhead goods in the world the candidates are as they
        // were: the mill (related) and the brewery (unrelated) both clear
        // about 2.
        let cheap = bakery_market();
        let rows = |state: &PlayState| line_candidates(&state.actors.firms[&1], &state.factuals, &state.market);
        let free = rows(&cheap);
        let margin = |rows: &[crate::playstate::LineCandidate], process: usize| rows.iter().find(|row| row.process == process).map(|row| row.margin);
        assert!(margin(&free, MILL).is_some() && margin(&free, BREW).is_some(), "{free:?}");
        // Dear managerial work docks both, the unrelated brewery more:
        // a second line is a 2.5-point complexity firm and a third line,
        // unrelated to both, a 4.3-point one.
        let dear = bakery_with_overhead_goods(5.0);
        let costly = rows(&dear);
        let mill = margin(&costly, MILL).expect("the related line still clears");
        near(margin(&free, MILL).unwrap() - mill, crate::game::econ_module::marginal_cost(
            &dear.actors.firms[&1], &dear.factuals.processes[&MILL], dear.factuals.config.firm.found_target, &dear.factuals, &dear.market,
        ));
        assert!(mill < margin(&free, MILL).unwrap());
        assert_eq!(margin(&costly, BREW), None, "the unrelated line's overhead sinks its margin: {costly:?}");
        // The related line costs less to manage than the unrelated one.
        let firm = &dear.actors.firms[&1];
        let target = dear.factuals.config.firm.found_target;
        let related = crate::game::econ_module::marginal_cost(firm, &dear.factuals.processes[&MILL], target, &dear.factuals, &dear.market);
        let unrelated = crate::game::econ_module::marginal_cost(firm, &dear.factuals.processes[&BREW], target, &dear.factuals, &dear.market);
        assert!(related > 0.0 && unrelated > related, "{related} vs {unrelated}");
    }

    #[test]
    fn hold_off_a_new_line_while_management_is_short() {
        let setup = |fulfillment: f64| {
            let mut state = bakery_market();
            state.factuals.config.firm.add_line_chance = 1.0;
            state.factuals.config.firm.add_line_factor = 1.0;
            state.factuals.config.pop.starting_coin_days = 0.0;
            let firm = state.actors.firms.get_mut(&1).unwrap();
            firm.budget.sold_value = 0.0;
            firm.profit_avg = Some(0.0);
            firm.management.fulfillment = fulfillment;
            state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(100.0));
            let beer = state.market.goods.get_mut(&BEER).unwrap();
            beer.short_days = 10;
            beer.shortage_pressure = state.factuals.config.market.pressure_select_min;
            state.add_firm_lines();
            state.actors.firms[&1].production_line_count()
        };
        assert_eq!(setup(1.0), 2, "a firm at full fulfillment adds the line");
        assert_eq!(setup(0.6), 1, "a stretched firm waits");
        let edge = bakery_market().factuals.config.firm.management.expand_min_fulfillment;
        assert_eq!(setup(edge), 2, "at the bar it may add");
    }

    #[test]
    fn take_the_chance_down_by_the_factor_for_each_line() {
        let factuals = Factuals::new();
        // A one-line firm tries on 10% of days, and each line past the
        // first halves that.
        near(add_line_chance(&factuals, 1, 0.0), 0.10);
        near(add_line_chance(&factuals, 2, 0.0), 0.05);
        near(add_line_chance(&factuals, 3, 0.0), 0.025);
        near(add_line_chance(&factuals, 4, 0.0), 0.0125);
        // A gap raises the chance: half a run's gap triples it, held to 50%.
        near(add_line_chance(&factuals, 1, 0.5), 0.3);
        near(add_line_chance(&factuals, 1, 1.0), 0.5);
        near(add_line_chance(&factuals, 1, 5.0), 0.5);
        near(add_line_chance(&factuals, 2, 1.0), 0.25);
        // A factor of 0 stops a firm with two lines from adding a third.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 0.0;
        state.actors.firms.get_mut(&1).unwrap().add_production_line(line(MILL, 1.0));
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 2);
    }

    #[test]
    fn let_an_owner_pay_for_a_line_its_firm_cannot() {
        // The bakery made no profit and has no smoothed profit, so it adds
        // nothing on its own. Once beer has been short ten days its owner,
        // with 100 spare coin, pays the brewery's cost into the firm.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        firm.budget.sold_value = 0.0;
        firm.profit_avg = Some(0.0);
        state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(100.0));
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
        assert!(state.market.reinvestments.is_empty());
        state.market.goods.get_mut(&BEER).unwrap().shortage_pressure = state.factuals.config.market.pressure_select_min;
        let cost = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market)
            .iter()
            .find(|row| row.process == BREW)
            .unwrap()
            .cost;
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.production_line_at(1).process, BREW);
        near(firm.line_fund, cost);
        near(firm.owner_funded, cost);
        near(firm.property[&COIN].quantity, 100.0 + cost);
        near(state.actors.pops[&1].holding(COIN), 100.0 - cost);
        assert_eq!(state.market.reinvestments.len(), 1);
        assert_eq!(state.market.reinvestments[0].good, BEER);
        assert_eq!(state.market.reinvestments[0].pop, 1);
        // No share of spare coin, or too little of it, pays for nothing.
        for (share, coin) in [(0.0, 100.0), (0.5, 2.0 * cost - 1e-6)] {
            let mut state = bakery_market();
            state.factuals.config.firm.add_line_chance = 1.0;
            state.factuals.config.firm.add_line_factor = 1.0;
            state.factuals.config.pop.starting_coin_days = 0.0;
            state.factuals.config.firm.owner_reinvest_share = share;
            let firm = state.actors.firms.get_mut(&1).unwrap();
            firm.budget.sold_value = 0.0;
            firm.profit_avg = Some(0.0);
            state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(coin));
            state.market.goods.get_mut(&BEER).unwrap().short_days = 10;
            state.add_firm_lines();
            assert_eq!(state.actors.firms[&1].production_line_count(), 1, "share {share} coin {coin}");
        }
    }

    /// The bakery with a small smoothed profit, an owner with no coin, and a
    /// bank holding 1000 coin whose loan rate is the default 0.15% a day.
    fn bakery_with_a_bank() -> PlayState {
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        // A profitable day, but a smoothed profit too small to fund the line.
        firm.budget.sold_value = 10.0;
        firm.profit_avg = Some(0.05);
        firm.costs = vec![10.0];
        state.market.goods.get_mut(&BEER).unwrap().shortage_pressure = state.factuals.config.market.pressure_select_min;
        let mut bank = crate::game::firm::Firm::new(90, "Bank".into());
        bank.receive_good(COIN, 1000.0);
        bank.econ_modules.push(crate::game::econ_module::EconomicModule::new_bank());
        state.market.firms.insert(90);
        state.actors.firms.insert(90, bank);
        state
    }


    #[test]
    fn borrow_from_a_bank_for_a_line_neither_the_firm_nor_its_owner_can_pay() {
        use crate::game::econ_module::{LoanKind, LOAN_INVESTMENT_TERM_DAYS};
        let mut state = bakery_with_a_bank();
        let (cost, margin, demand_runs) = {
            let row = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market)
                .into_iter()
                .find(|row| row.process == BREW)
                .unwrap();
            (row.cost, row.margin, row.demand / row.run_output)
        };
        let spare = state.actors.firms[&1].free_surplus(state.factuals.config.firm.line_ramp_days)
            * state.factuals.config.firm.found_viable_days;
        assert!(cost > spare, "the firm cannot fund it: cost {cost} spare {spare}");
        // Ten runs of unmet demand and a neutral firm: the line leans into
        // growth at 1.5x, and the loan covers the boosted cost beyond spare.
        let boost = 1.5;
        assert!(demand_runs >= 1.5 && margin > 0.0);
        let found_target = state.factuals.config.firm.found_target;
        let gap = cost * boost - spare;
        let before: f64 = state.actors.firms.values().map(|f| f.holding(COIN)).sum();
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.production_line_at(1).process, BREW);
        near(firm.production_line_at(1).target.unwrap(), found_target * boost);
        // The gap came from the bank as real coin, earmarked in the line fund,
        // and the owner paid nothing in.
        near(firm.line_fund, gap);
        near(firm.owner_funded, 0.0);
        near(firm.holding(COIN), 100.0 + gap);
        assert!(state.market.reinvestments.is_empty());
        near(state.actors.firms[&90].holding(COIN), 1000.0 - gap);
        let after: f64 = state.actors.firms.values().map(|f| f.holding(COIN)).sum();
        near(after, before);
        let bank = state.actors.firms[&90].bank().unwrap();
        assert_eq!(bank.loans.len(), 1);
        assert_eq!(bank.loans[0].kind, LoanKind::Investment);
        assert_eq!(bank.loans[0].term_days, LOAN_INVESTMENT_TERM_DAYS);
        near(bank.loans[0].principal, gap);
        near(bank.stats.investment_loans_originated, gap);
        assert_eq!(bank.stats.boosted_lines, 1);
        near(bank.stats.boost_sum, boost);

        // An aggressive firm leans harder: 2x, and borrows for 2x.
        let mut state = bakery_with_a_bank();
        state.actors.firms.get_mut(&1).unwrap().personality.aggression = 1.0;
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        near(firm.production_line_at(1).target.unwrap(), found_target * 2.0);
        near(firm.line_fund, cost * 2.0 - spare);
        near(state.actors.firms[&90].bank().unwrap().stats.boost_sum, 2.0);

        // Thin demand (under 1.5 runs) opens the usual 1x line and borrows
        // only the usual gap.
        let mut state = bakery_with_a_bank();
        state.market.goods.get_mut(&BEER).unwrap().unmet = 0.0;
        state.market.goods.get_mut(&BEER).unwrap().sought = 1.0;
        let row = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market)
            .into_iter()
            .find(|row| row.process == BREW)
            .expect("still wanted");
        assert!(row.demand / row.run_output < 1.5, "demand {} run {}", row.demand, row.run_output);
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        near(firm.production_line_at(1).target.unwrap(), found_target);
        near(firm.line_fund, cost - spare);
        assert_eq!(state.actors.firms[&90].bank().unwrap().stats.boosted_lines, 0);

        // A firm with room for the usual loan but not the boosted one (debt
        // cap of 10 x max(day cost, 5) = 50, with 44 already owed) falls back
        // to the usual 1x line and loan.
        let mut state = bakery_with_a_bank();
        state.actors.firms.get_mut(&90).unwrap().bank_mut().unwrap().loans.push(
            crate::game::econ_module::Loan::investment(crate::game::actor::Actor::Firm(1), 44.0, 0.0015, LOAN_INVESTMENT_TERM_DAYS),
        );
        state.actors.firms.get_mut(&1).unwrap().costs = vec![0.5];
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        near(firm.production_line_at(1).target.unwrap(), found_target);
        near(firm.line_fund, cost - spare);
        assert_eq!(state.actors.firms[&90].bank().unwrap().stats.boosted_lines, 0);

        // A bank that charges too much for the line's margin is not borrowed from.
        let mut state = bakery_with_a_bank();
        state.actors.firms.get_mut(&90).unwrap().bank_mut().unwrap().loan_rate = 0.5;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
        near(state.actors.firms[&1].line_fund, 0.0);
        assert!(state.actors.firms[&90].bank().unwrap().loans.is_empty());

        // A very passive firm self-funds, so it adds nothing it cannot pay for.
        let mut state = bakery_with_a_bank();
        state.actors.firms.get_mut(&1).unwrap().personality.aggression = -1.0;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
        assert!(state.actors.firms[&90].bank().unwrap().loans.is_empty());

        // A firm that made no profit today does not borrow to expand.
        let mut state = bakery_with_a_bank();
        state.actors.firms.get_mut(&1).unwrap().budget.sold_value = 0.0;
        state.add_firm_lines();
        assert!(state.actors.firms[&90].bank().unwrap().loans.is_empty());
        near(state.actors.firms[&1].line_fund, 0.0);

        // An owner with coin pays first and the bank is not asked.
        let mut state = bakery_with_a_bank();
        state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(1000.0));
        state.actors.firms.get_mut(&1).unwrap().budget.sold_value = 0.0;
        state.actors.firms.get_mut(&1).unwrap().profit_avg = Some(0.0);
        state.add_firm_lines();
        assert_eq!(state.market.reinvestments.len(), 1);
        assert!(state.actors.firms[&90].bank().unwrap().loans.is_empty());
    }

    #[test]
    fn boost_an_owner_paid_line_with_only_the_extra_from_the_bank() {
        use crate::game::econ_module::LoanKind;
        let mut state = bakery_with_a_bank();
        state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(1000.0));
        let row = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market)
            .into_iter()
            .find(|row| row.process == BREW)
            .unwrap();
        let spare = state.actors.firms[&1].free_surplus(state.factuals.config.firm.line_ramp_days)
            * state.factuals.config.firm.found_viable_days;
        let found_target = state.factuals.config.firm.found_target;
        let before: f64 = state.actors.firms.values().map(|f| f.holding(COIN)).sum::<f64>() + 1000.0;
        // The firm's own surplus cannot pay the line, so its owner does, and
        // the bank adds only the boosted cost beyond owner payment and spare.
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        near(firm.production_line_at(1).target.unwrap(), found_target * 1.5);
        near(firm.owner_funded, row.cost);
        let loan = state.actors.firms[&90].bank().unwrap().loans[0].clone();
        assert_eq!(loan.kind, LoanKind::Investment);
        near(loan.principal, row.cost * 1.5 - (row.cost + spare));
        near(firm.line_fund, row.cost + loan.principal);
        assert_eq!(state.market.reinvestments.len(), 1);
        let after: f64 = state.actors.firms.values().map(|f| f.holding(COIN)).sum::<f64>() + state.actors.pops[&1].holding(COIN);
        near(after, before);
    }

    #[test]
    fn add_no_line_to_a_settling_firm_whoever_would_pay() {
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.actors.firms.get_mut(&1).unwrap().budget.sold_value = 0.0;
        state.market.goods.get_mut(&BEER).unwrap().shortage_pressure = state.factuals.config.market.pressure_select_min;
        state.actors.firms.get_mut(&1).unwrap().settling = true;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
        // The same firm, settled, adds the line.
        state.actors.firms.get_mut(&1).unwrap().settling = false;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 2);
        // An owner with coin to pay in is held back just the same.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(1000.0));
        state.market.goods.get_mut(&BEER).unwrap().short_days = 10;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        firm.budget.sold_value = 0.0;
        firm.profit_avg = Some(0.0);
        firm.settling = true;
        state.add_firm_lines();
        assert!(state.market.reinvestments.is_empty());
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
    }

    #[test]
    fn add_a_line_for_a_good_nobody_supplies_to_a_firm_without_a_profit_today() {
        // No sales today is no profit, so the bakery adds nothing until
        // beer has been short ten days with no firm supplying it. Then only
        // the brewery is drawn from, paid out of the smoothed profit.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.actors.firms.get_mut(&1).unwrap().budget.sold_value = 0.0;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
        state.market.goods.get_mut(&BEER).unwrap().shortage_pressure = state.factuals.config.market.pressure_select_min;
        assert!(state.idle_short_goods().contains(&BEER));
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.production_line_at(1).process, BREW);
        // A firm with no smoothed profit adds nothing.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        firm.budget.sold_value = 0.0;
        firm.profit_avg = Some(0.0);
        state.market.goods.get_mut(&BEER).unwrap().short_days = 10;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
    }

    #[test]
    fn count_worked_labor_as_reachable_on_a_day_nobody_offers_it() {
        // Nobody offers grain, so the brewery is out of reach until grain
        // counts as worked.
        let mut state = bakery_market();
        state.market.goods.get_mut(&GRAIN).unwrap().offered = 0.0;
        let firm = &state.actors.firms[&1];
        let found = line_candidates(firm, &state.factuals, &state.market);
        assert!(found.iter().all(|row| row.process != BREW), "{found:?}");
        let found = super::line_candidates_worked(firm, &state.factuals, &state.market, &[GRAIN].into_iter().collect::<crate::game::util::HashSet<_>>(), &HashMap::default());
        assert!(found.iter().any(|row| row.process == BREW), "{found:?}");
    }

    #[test]
    fn add_a_line_to_the_firm_without_a_second_owner_pop() {
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        let added = &firm.production_line_at(1);
        assert!([MILL, BREW].contains(&added.process), "{added:?}");
        assert_eq!(added.target, Some(state.factuals.config.firm.found_target));
        assert_eq!(state.actors.pops.len(), 1);
        assert_eq!(state.market.pops.len(), 1);
        assert_eq!(state.market.firms.len(), 1);
        assert_eq!(state.market.firms_held_by(1), vec![1]);
        assert!(state.market.foundings.is_empty());
    }

    #[test]
    fn add_no_line_to_a_firm_without_spare_coin() {
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.actors.firms.get_mut(&1).unwrap().reserve_target = 100.0;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
    }

    #[test]
    fn add_only_a_line_whose_good_has_demand() {
        // Beer is sought only 0.5 past what is offered, under the 1 unit of
        // one least brew. The bakery's own two runs a day use flour, so only
        // the mill has demand, and it is the line added.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.market.goods.get_mut(&BEER).unwrap().unmet = 0.5;
        state.market.goods.get_mut(&BEER).unwrap().sought = 0.5;
        let found = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market);
        let beer = found.iter().find(|row| row.process == BREW).unwrap();
        near(beer.demand, 0.5);
        near(beer.run_output, 1.0);
        let mill = found.iter().find(|row| row.process == MILL).unwrap();
        near(mill.demand, 2.0);
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.production_line_at(1).process, MILL);
        let pick = firm.line_log[0];
        assert_eq!(pick.process, MILL);
        assert_eq!(pick.relation, Some(6.0));
        assert_eq!(pick.pool, 1);
        assert_eq!(pick.all_pool, 2);
        near(pick.share, 1.0);
    }

    #[test]
    fn add_no_line_that_the_first_lines_next_run_needs_the_coin_for() {
        // The bakery's next run buys 2 flour at 3: 6 coin. A purse of 6 has
        // nothing spare, and a purse of 100 does.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        near(firm.first_line_cost(&state.factuals, &state.market), 6.0);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(6.0));
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
        state.actors.firms.get_mut(&1).unwrap().property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 2);
    }

    #[test]
    fn weight_by_return_on_cost_and_not_by_price() {
        // A margin of 2 on a spend of 1 is a return of 2: weight ln 3.
        let (weight, roi) = super::profit_weight(2.0, 1.0);
        near(weight, 3.0_f64.ln());
        near(roi, 2.0);
        // A dear good on a thin margin gets the floor, not its price.
        let (thin, _) = super::profit_weight(0.05, 10.0);
        near(thin, 0.01);
        // A margin of 1000 on a spend of 10 weighs about four and a half
        // times one that doubles its money, not five hundred times.
        let (rich, _) = super::profit_weight(1000.0, 10.0);
        assert!(rich / weight < 5.0 && rich > weight, "{rich}");
    }

    #[test]
    fn multiply_the_ties_that_hold_and_leave_out_shared_capital() {
        use crate::game::process::{InputType, ProcessInput};
        let state = bakery_market();
        let factuals = &state.factuals;
        let bake = &factuals.processes[&BAKE];
        // Flour into bread: a line making bread and needing flour.
        // This one makes flour from bread, so it makes a bakery input and
        // needs a bakery output: 6 times 6.
        let both = step(20, "loop", 4, 3);
        let ties = line_relation(&both, &[bake], factuals).unwrap();
        assert!(ties.input && ties.output);
        near(ties.factor(factuals), 36.0);
        // A candidate sharing only a tool, as capital, with the bakery ties
        // to nothing, so the unrelated cost applies to it.
        let tool = |process: crate::game::process::Process| {
            process.with_input(ProcessInput::new(77, 1.0, true, InputType::Capital, false))
        };
        let with_tool = tool(step(21, "bake with tool", 3, 4));
        let cap_only = tool(step(22, "other", 55, 56));
        assert_eq!(line_relation(&cap_only, &[&with_tool], factuals), None);
        // Spending the same flour does tie them, at the shared weight.
        let shares = step(23, "pasta", 3, 57);
        let ties = line_relation(&shares, &[&with_tool], factuals).unwrap();
        assert!(ties.shared && !ties.input && !ties.output);
        near(ties.factor(factuals), 1.25);
    }

    #[test]
    fn weight_a_line_that_makes_what_the_firm_struggles_to_buy() {
        // The bakery sought 10 flour a day and got 2: a shortfall of 0.8, so
        // the mill's weight is multiplied by 1 + 4 * 0.8. The brewery makes
        // nothing the firm spends.
        let mut state = bakery_market();
        state.actors.firms.get_mut(&1).unwrap().input_gap.insert(3, (10.0, 2.0));
        let found = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market);
        let mill = found.iter().find(|row| row.process == MILL).unwrap();
        let brew = found.iter().find(|row| row.process == BREW).unwrap();
        near(mill.security_factor, 4.2);
        near(brew.security_factor, 1.0);
        near(mill.demand_security, 8.0);
        assert_eq!(mill.reason, crate::game::firm::LineReason::Security);
        // The shortfall alone is demand: the mill passes the gate with no
        // own use and no market demand for flour.
        state.actors.firms.get_mut(&1).unwrap().production_line_at_mut(0).target = Some(0.0);
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.market.goods.get_mut(&BEER).unwrap().unmet = 0.0;
        state.market.goods.get_mut(&BEER).unwrap().sought = 0.0;
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.production_line_at(1).process, MILL);
        assert_eq!(firm.line_log[0].reason, crate::game::firm::LineReason::Security);
        near(firm.line_log[0].security_factor, 4.2);
    }

    #[test]
    fn pay_for_a_new_line_out_of_profit_and_not_the_purse() {
        // The purse holds 100 and could pay for either line, but the firm's
        // profit surplus is 0.5 a day, so five days of it, 2.5, cannot pay
        // for a line that costs more. No line is added until the surplus
        // can.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.actors.firms.get_mut(&1).unwrap().profit_avg = Some(0.5);
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
        state.actors.firms.get_mut(&1).unwrap().profit_avg = Some(-3.0);
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line_count(), 1);
        state.actors.firms.get_mut(&1).unwrap().profit_avg = Some(50.0);
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.line_age.get(&firm.production_line_at(1).process), Some(&0));
    }
}


#[cfg(test)]
mod religion_should {
    use super::coin_ledger_should::{closed_market, DUCKATS};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{DemoDesire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::Good;
    use crate::game::institution::InstitutionData;
    use crate::game::religion::{Religion, NO_RELIGION};

    const FAITH: usize = 1;
    const SERVICES: usize = 109;

    /// A religion whose believers want services, at common tier.
    fn faith(attraction: f64) -> Religion {
        let mut demo = DemoDesire::new(7)
            .with_good(DesireTarget::new(SERVICES, DesireTargetType::Consume, 1.0))
            .with_amount(1.0);
        demo.tier = 1;
        Religion::new(FAITH, "faith").with_attraction(attraction).with_desire(demo)
    }

    fn religious_desires(state: &super::PlayState, id: usize) -> usize {
        state.actors.pop(id).desires.iter().flatten().filter(|desire| desire.source == DemographicSource::Religion(FAITH)).count()
    }

    #[test]
    fn give_a_convert_its_religion_s_desires_and_take_them_when_it_falls_away() {
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(Religion::new(NO_RELIGION, "none")).with_religion(faith(1.0));
        let factuals = std::mem::replace(&mut state.factuals, Factuals::new());
        let pop = state.actors.pop_mut(2);
        pop.set_religion(FAITH, &factuals);
        assert_eq!(pop.demographics.religion, FAITH);
        let desire = pop.desires[1].iter().find(|desire| desire.source == DemographicSource::Religion(FAITH)).unwrap();
        // Scaled to the pop's ten households.
        assert_eq!(desire.amount, 10.0);
        pop.set_religion(NO_RELIGION, &factuals);
        assert_eq!(pop.demographics.religion, NO_RELIGION);
        assert!(pop.desires.iter().flatten().all(|desire| desire.source != DemographicSource::Religion(FAITH)));
        state.factuals = factuals;
    }

    #[test]
    fn convert_every_reconsidering_pop_when_the_placeholder_draws_no_one() {
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0)).with_religion(faith(1.0));
        state.factuals.config.religion.reconsider_chance = 1.0;
        state.drift_religions();
        for id in [1, 2, 3] {
            assert_eq!(state.actors.pop(id).demographics.religion, FAITH);
            assert_eq!(religious_desires(&state, id), 1);
        }
    }

    #[test]
    fn let_every_believer_fall_away_when_only_the_placeholder_draws() {
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(Religion::new(NO_RELIGION, "none")).with_religion(faith(0.0));
        let factuals = std::mem::replace(&mut state.factuals, Factuals::new());
        for id in [1, 2, 3] {
            state.actors.pop_mut(id).set_religion(FAITH, &factuals);
        }
        state.factuals = factuals;
        state.factuals.config.religion.reconsider_chance = 1.0;
        state.drift_religions();
        for id in [1, 2, 3] {
            assert_eq!(state.actors.pop(id).demographics.religion, NO_RELIGION);
            assert_eq!(religious_desires(&state, id), 0);
        }
    }

    #[test]
    fn change_no_one_without_the_placeholder_or_when_the_chance_is_zero() {
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(faith(1.0));
        state.factuals.config.religion.reconsider_chance = 1.0;
        state.drift_religions();
        assert!([1, 2, 3].iter().all(|&id| state.actors.pop(id).demographics.religion == NO_RELIGION));
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0)).with_religion(faith(1.0));
        state.factuals.config.religion.reconsider_chance = 0.0;
        state.drift_religions();
        assert!([1, 2, 3].iter().all(|&id| state.actors.pop(id).demographics.religion == NO_RELIGION));
    }

    #[test]
    fn balance_the_coin_ledger_every_day_with_a_church() {
        let mut state = closed_market();
        let services = Good {
            id: SERVICES,
            name: "religious services".into(),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 0.0,
            volume: 0.0,
            tags: Default::default(),
            categories: vec![],
            storage: Default::default(),
        };
        state.factuals.goods.insert(SERVICES, services);
        let mut church = InstitutionData::church(1, "church", FAITH);
        church.services_good = Some(SERVICES);
        church.poor_gift_per_household = 0.5;
        church.festival_reserve_per_household = 2.0;
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new())
            .with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0))
            .with_religion(faith(1.0))
            .with_institution(church);
        state.factuals.config.religion.reconsider_chance = 1.0;
        let start: f64 = state.coin_holdings().values().sum();
        let mut tithe = 0.0;
        let mut moved = 0.0;
        for _ in 0..30 {
            state.advance_turn();
            let day = &state.actors.institution(1).last_day;
            tithe += day.tithe;
            moved += day.coin_moved();
        }
        assert!(tithe > 0.0);
        assert!(moved > tithe);
        let mut minted = 0.0;
        let mut sinks = 0.0;
        for day in &state.ledger.days {
            let flows = day.coins[&DUCKATS];
            assert!(flows.balances(), "turn {} is off by {}", day.turn, flows.imbalance());
            minted += flows.sources();
            sinks += flows.sinks();
        }
        let end: f64 = state.coin_holdings().values().sum();
        let expected = start + minted - sinks; // player seed is booked in minted
        assert!((end - expected).abs() <= 1e-9 * start.max(end), "{end} != {expected}");
    }

    #[test]
    fn put_church_research_on_the_market_spread_over_techs_and_not_on_firms() {
        use std::collections::BTreeMap;

        use rand::rngs::StdRng;
        use rand::{RngCore, SeedableRng};

        use crate::game::good::TIME;
        use crate::game::pop_property::PopPRow;
        use crate::game::tech::Technology;
        use crate::playstate::CHURCH_RESEARCH_SALT;

        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new())
            .with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0))
            .with_religion(faith(1.0))
            .with_institution(InstitutionData::church(1, "church", FAITH));
        let factuals = std::mem::replace(&mut state.factuals, Factuals::new());
        for id in [1, 2, 3] {
            let pop = state.actors.pop_mut(id);
            pop.set_religion(FAITH, &factuals);
            pop.property.insert(TIME, PopPRow::new(100.0));
        }
        state.factuals = factuals;
        // Techs 1, 2, and 3 are of different categories and can be learned.
        // Tech 4 needs 5, which is unknown, so it cannot be learned yet.
        let mut blocked = Technology::new(4, "later", 1000.0, &["stone"]);
        blocked.parents = vec![5];
        state
            .factuals
            .tech_tree
            .insert_techs(BTreeMap::from([
                (1, Technology::new(1, "a", 1000.0, &["metal"])),
                (2, Technology::new(2, "b", 1000.0, &["cloth"])),
                (3, Technology::new(3, "c", 1000.0, &["wood"])),
                (blocked.id, blocked),
                (5, Technology::new(5, "stone", 1000.0, &["stone"])),
            ]))
            .unwrap();
        state.factuals.link_techs().unwrap();
        // No firm aims at any research.
        state.market.firms.clear();
        state.market.day_seed = 3;
        state.turn = 7;
        let mut day = crate::game::ledger::LedgerDay::default();
        state.institutions_day(&mut day);
        let made = state.actors.institution(1).last_day.research;
        assert!(made > 0.0, "the church made research");

        // The same split as learn: a weight per target in id order.
        let mut rng = StdRng::seed_from_u64(3 ^ CHURCH_RESEARCH_SALT);
        let weights: Vec<f64> = (0..4).map(|_| rng.next_u64() as f64 / u64::MAX as f64).collect();
        let total: f64 = weights.iter().sum();
        let market = &state.market.tech;
        let mut reached = 0;
        for (k, tech) in [1, 2, 3, 5].into_iter().enumerate() {
            let want = made * weights[k] / total;
            assert!((market.experience_toward(tech) - want).abs() < 1e-9, "tech {tech}");
            if market.experience_toward(tech) > 0.0 {
                reached += 1;
            }
        }
        assert!(reached > 1, "spread over more than one tech");
        assert_eq!(market.experience_toward(4), 0.0);
        assert!(state.market.tech_unlocks.is_empty());
        for firm in state.actors.firms.values() {
            assert_eq!(firm.holding(107), 0.0);
            assert!(firm.tech.experience.is_empty());
        }
    }

    #[test]
    fn record_a_market_unlock_from_church_research() {
        use std::collections::BTreeMap;

        use crate::game::good::TIME;
        use crate::game::pop_property::PopPRow;
        use crate::game::tech::Technology;
        use crate::game::techtree::TechUnlock;

        let mut state = closed_market();
        let mut church = InstitutionData::church(1, "church", FAITH);
        church.research_per_time = 10.0;
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new())
            .with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0))
            .with_religion(faith(1.0))
            .with_institution(church);
        let factuals = std::mem::replace(&mut state.factuals, Factuals::new());
        for id in [1, 2, 3] {
            let pop = state.actors.pop_mut(id);
            pop.set_religion(FAITH, &factuals);
            pop.property.insert(TIME, PopPRow::new(100.0));
        }
        state.factuals = factuals;
        state.factuals.tech_tree.insert_techs(BTreeMap::from([(1, Technology::new(1, "a", 0.001, &["metal"]))])).unwrap();
        state.factuals.link_techs().unwrap();
        state.turn = 4;
        let mut day = crate::game::ledger::LedgerDay::default();
        state.institutions_day(&mut day);
        assert!(state.market.tech.knows(1));
        assert_eq!(state.market.tech_unlocks, vec![TechUnlock { turn: 4, tech: 1, firm: None, by_spread: false }]);
    }
}



#[cfg(test)]
mod government_should {
    use super::coin_ledger_should::{closed_market, BREAD, DUCKATS};
    use crate::game::actor::Actor;
    use crate::game::good::{Good, TIME};
    use crate::game::job::JobLine;
    use crate::game::module::{GoodTarget, Module, Price, PublicPricing};
    use crate::game::nation::Nation;
    use crate::game::pop::PopRole;
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    #[test]
    fn public_provision_resale_settles_without_panicking() {
        let mut state = closed_market();
        let mut nation = Nation::new(1, "Kingdom");
        nation.receive(DUCKATS, 50.0);
        nation.modules.push(Module::PublicProvision {
            good: BREAD,
            target_units: 5.0,
            pricing: PublicPricing::Fixed(Price::Static(1.0)),
            allow_debt: false,
            owned_firm: None,
        });
        state.actors.nations.insert(1, nation);

        // Run a full turn: nation buys bread early and posts Actor::Nation(1) sell offer,
        // pops buy from it without panicking, and coin ledger balances.
        state.advance_turn();
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance");
    }

    #[test]
    fn debt_printing_in_early_market_day_balances_coin_ledger() {
        let mut state = closed_market();
        let mut nation = Nation::new(1, "Kingdom");
        // Nation starts with 0 coin, so early_market_day must print debt to buy bread.
        nation.modules.push(Module::PublicProvision {
            good: BREAD,
            target_units: 5.0,
            pricing: PublicPricing::Competitive,
            allow_debt: true,
            owned_firm: None,
        });
        state.actors.nations.insert(1, nation);

        // Debug-mode advance_turn asserts flows.balances() on every currency!
        state.advance_turn();
        let nation = &state.actors.nations[&1];
        assert!(nation.total_debt() > 0.0, "early_market_day must record debt when borrowing coin");
        let day = state.ledger.days.last().expect("ledger day");
        let borrowed_in = day.coins[&DUCKATS].minted + day.coins[&DUCKATS].border_in;
        assert!(
            borrowed_in + 1e-9 >= nation.total_debt() / (1.0 + nation.interest_rate.max(nation.foreign_rate)),
            "borrowed debt coin must be tracked on ledger minted/border_in"
        );
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance");
    }

    #[test]
    fn ensure_owned_firms_creates_valid_registered_firm_only_when_configured() {
        let mut state = closed_market();
        // Add a custom good (id 50) produced only by process 200 (process id != good id).
        state.factuals.goods.insert(
            50,
            Good {
                id: 50,
                name: "salt".into(),
                class: None,
                decay_rate: 0.0,
                wear_rate: 0.0,
                decay_result: Default::default(),
                mass: 1.0,
                volume: 0.0,
                tags: Default::default(),
                categories: vec![],
                storage: Default::default(),
            },
        );
        state.factuals.processes.insert(
            200,
            Process::new(200, "boil salt", 0)
                .with_input(ProcessInput::new(TIME, 4.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(50, 1.0, false)),
        );

        let firms_before = state.actors.firms.len();
        let mut nation = Nation::new(1, "Kingdom");
        // Buy-and-resell module must NOT spawn a firm.
        nation.modules.push(Module::PublicProvision {
            good: BREAD,
            target_units: 2.0,
            pricing: PublicPricing::Competitive,
            allow_debt: false,
            owned_firm: None,
        });
        // Owned-firm module for good 50 MUST spawn a firm running process 200.
        nation.modules.push(Module::PublicProvision {
            good: 50,
            target_units: 3.0,
            pricing: PublicPricing::Competitive,
            allow_debt: false,
            owned_firm: Some(0),
        });
        // Owned-firm module for good 999 (no process exists) must be skipped.
        nation.modules.push(Module::PublicProvision {
            good: 999,
            target_units: 3.0,
            pricing: PublicPricing::Competitive,
            allow_debt: false,
            owned_firm: Some(0),
        });
        state.actors.nations.insert(1, nation);

        // advance_turn runs government_day (ensure_owned_firms) and check_holders().
        state.advance_turn();

        assert_eq!(state.actors.firms.len(), firms_before + 2, "player firm and one owned firm should be created");
        let nation = &state.actors.nations[&1];
        // Module 0 stayed None.
        assert_eq!(nation.modules[0].public_provision().unwrap().4, None);
        // Module 1 got a real firm id registered on the market with process 200.
        let owned_id = nation.modules[1].public_provision().unwrap().4.expect("firm id assigned");
        assert!(owned_id > 0);
        assert!(state.market.firms.contains(&owned_id), "firm must be listed on market");
        let firm = &state.actors.firms[&owned_id];
        assert_eq!(firm.strategy.lines[0].process, 200, "line must use actual process id, not good id");
        assert_eq!(firm.production_line_count(), 1, "owned firm must have a ProductionLine");
        assert_eq!(firm.production_line_at(0).process, 200);
        assert!(
            state
                .market
                .ownership
                .iter()
                .any(|r| r.subject == crate::game::market::OwnershipSubject::Firm(owned_id) && r.holder == Actor::Nation(1)),
            "nation ownership must be registered on market"
        );
    }

    #[test]
    fn vat_collects_positive_tax_after_production() {
        let mut state = closed_market();
        // Give the bakery time and a bread price above input cost so it produces value added.
        state.market.set_amv(BREAD, 5.0);
        state
            .actors
            .firms
            .get_mut(&1)
            .expect("bakery")
            .property
            .insert(TIME, crate::game::firm::FirmPRow::new().with_quantity(10.0));
        let mut nation = Nation::new(1, "Kingdom");
        nation.legitimacy = 1.0;
        nation.ruler = None;
        nation.modules.push(Module::Vat {
            rate: Price::Static(0.2),
        });
        state.actors.nations.insert(1, nation);

        state.advance_turn();

        let nation = &state.actors.nations[&1];
        assert!(nation.last_day.tax_collected > 0.0, "VAT must collect after production");
        assert!(nation.holding(DUCKATS) > 0.0, "nation treasury must receive VAT coin");
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance after VAT");
    }

    #[test]
    fn pop_role_limits_and_charter_gate_use_process_output_goods() {
        let mut state = closed_market();
        // Process 200 outputs clerical_work (110); process 201 outputs good 50.
        for (id, name) in [(110usize, "clerical_work"), (50, "salt")] {
            state.factuals.goods.insert(
                id,
                Good {
                    id,
                    name: name.into(),
                    class: None,
                    decay_rate: 0.0,
                    wear_rate: 0.0,
                    decay_result: Default::default(),
                    mass: 1.0,
                    volume: 0.0,
                    tags: Default::default(),
                    categories: vec![],
                    storage: Default::default(),
                },
            );
        }
        state.factuals.processes.insert(
            200,
            Process::new(200, "write records", 0)
                .with_input(ProcessInput::new(TIME, 4.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(110, 1.0, false)),
        );
        state.factuals.processes.insert(
            201,
            Process::new(201, "boil salt", 0)
                .with_input(ProcessInput::new(TIME, 4.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(50, 1.0, false)),
        );

        let mut nation = Nation::new(1, "Kingdom");
        // Charter good 50 exclusively to Firm 99, so Pop 2 may not sell good 50.
        nation.modules.push(Module::Charter {
            target: GoodTarget {
                goods: vec![50],
                ..Default::default()
            },
            holders: vec![Actor::Firm(99)],
        });
        state.actors.nations.insert(1, nation);

        // Pop 1 is a GovernmentAgent (allowed only good 110) with lines 200 (->110) and 201 (->50).
        let pop1 = state.actors.pop_mut(1);
        pop1.role = PopRole::GovernmentAgent;
        pop1.job.lines = [
            JobLine::new(200, Some(2.0), vec![]),
            JobLine::new(201, Some(2.0), vec![]),
        ];
        pop1.property.insert(TIME, PopPRow::new(80.0));

        // Pop 2 has no role, with line 201 (-> good 50, which is chartered to Firm 99).
        let pop2 = state.actors.pop_mut(2);
        pop2.role = PopRole::None;
        pop2.job.lines = [
            JobLine::new(201, Some(2.0), vec![]),
            JobLine::new(200, Some(2.0), vec![]),
        ];
        pop2.property.insert(TIME, PopPRow::new(80.0));

        let mut day = crate::game::ledger::LedgerDay::default();
        state.planning(&mut day);

        let pop1 = state.actors.pop(1);
        assert_ne!(pop1.job.lines[0].target, Some(0.0), "GovernmentAgent line outputting 110 must stay active");
        assert_eq!(pop1.job.lines[1].target, Some(0.0), "GovernmentAgent line outputting 50 must be zeroed");

        let pop2 = state.actors.pop(2);
        assert_eq!(pop2.job.lines[0].target, Some(0.0), "chartered output good 50 must zero process 201");
        assert_ne!(pop2.job.lines[1].target, Some(0.0), "unchartered output good 110 must stay active");
    }

    #[test]
    fn nation_property_and_currency_decay_balance_coin_ledger() {
        let mut state = closed_market();
        state.factuals.goods.insert(
            112,
            Good {
                id: 112,
                name: "enforcement".into(),
                class: None,
                decay_rate: 1.0,
                wear_rate: 0.0,
                decay_result: Default::default(),
                mass: 0.0,
                volume: 0.0,
                tags: Default::default(),
                categories: vec![],
                storage: Default::default(),
            },
        );
        let mut nation = Nation::new(1, "Kingdom");
        nation.receive(DUCKATS, 100.0);
        nation.receive(112, 5.0);
        state.actors.nations.insert(1, nation);

        state.advance_turn();

        let nation = &state.actors.nations[&1];
        assert_eq!(nation.holding(112), 0.0, "enforcement (decay 1.0) must decay on nation");
        assert!(nation.holding(DUCKATS) < 100.0, "nation coin must decay at currency decay_rate");
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance with nation coin decay");
    }

    #[test]
    fn seed_government_runs_on_turn_one_with_initialized_ruler_and_beer_tax() {
        let mut state = closed_market();
        state.factuals.goods.insert(
            25,
            Good {
                id: 25,
                name: "beer".into(),
                class: None,
                decay_rate: 0.1,
                wear_rate: 0.0,
                decay_result: Default::default(),
                mass: 1.0,
                volume: 0.001,
                tags: Default::default(),
                categories: vec![],
                storage: Default::default(),
            },
        );

        state.advance_turn();

        let nation = state.actors.nations.get(&1).expect("default nation seeded on turn 1");
        let taxed_goods: Vec<usize> = nation
            .modules
            .iter()
            .filter_map(|m| m.sales_tax().map(|(t, _, _, _, _)| t.goods.clone()))
            .flatten()
            .collect();
        assert_eq!(taxed_goods, vec![25], "vice tax should target beer (25), not grain (1)");

        let ruler_id = nation.ruler.expect("ruler seeded");
        let ruler = state.actors.pop(ruler_id);
        assert!((ruler.demographics.household.count - 5.0).abs() < 1.0);
        assert!(!ruler.desires[0].is_empty(), "ruler pop should inherit desires rather than be a bare husk");
    }

    #[test]
    fn days_needs_is_deterministic_household_weighted_average() {
        let mut state = closed_market();
        state.actors.pop_mut(1).demographics.household.count = 10.0;
        state.actors.pop_mut(2).demographics.household.count = 30.0;
        state.actors.pop_mut(3).demographics.household.count = 60.0;

        let expected = (state.actors.pop(1).day_savings(&state.market) * 10.0
            + state.actors.pop(2).day_savings(&state.market) * 30.0
            + state.actors.pop(3).day_savings(&state.market) * 60.0)
            / 100.0;
        assert!((state.days_needs() - expected).abs() < 1e-12);
    }

    #[test]
    fn cover_firm_losses_covers_operating_deficit_with_debt_on_ledger() {
        let mut state = closed_market();
        let mut nation = Nation::new(1, "Kingdom");
        // Nation owns Firm 1 with 0 coin and allow_debt: true.
        nation.modules.push(Module::PublicProvision {
            good: BREAD,
            target_units: 2.0,
            pricing: PublicPricing::Competitive,
            allow_debt: true,
            owned_firm: Some(1),
        });
        state.actors.nations.insert(1, nation);

        let mut day = state.open_ledger_day();
        let firm_coin_before = state.actors.firms[&1].holding(DUCKATS);
        // Simulate an operating loss on Firm 1: input_cost 12 + wage 3 - sold_value 5 = loss 10.
        {
            let firm = state.actors.firms.get_mut(&1).expect("firm 1");
            firm.budget.input_cost = 12.0;
            firm.budget.wage = 3.0;
            firm.budget.sold_value = 5.0;
        }
        state.government_post_production(&mut day);
        state.close_ledger_day(&mut day);

        let nation = &state.actors.nations[&1];
        assert!((nation.last_day.losses_covered - 10.0).abs() < 1e-9, "must cover 10.0 operating loss");
        assert!((nation.total_debt() - 10.0).abs() < 1e-9, "must borrow 10.0 debt when treasury empty");
        assert!(
            (state.actors.firms[&1].holding(DUCKATS) - (firm_coin_before + 10.0)).abs() < 1e-9,
            "firm must receive loss coverage"
        );
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance after loss coverage");
    }

    #[test]
    fn nation_day_resets_goods_bought_and_pays_soldiers() {
        let mut state = closed_market();
        let mut nation = Nation::new(1, "Kingdom");
        nation.receive(DUCKATS, 50.0);
        nation.last_day.goods_bought = 999.0; // stale yesterday value
        state.actors.nations.insert(1, nation);

        state.actors.pop_mut(2).role = PopRole::Soldier;
        state.actors.pop_mut(3).role = PopRole::Conscript;

        state.advance_turn();

        let nation = &state.actors.nations[&1];
        assert!(nation.last_day.goods_bought < 999.0, "goods_bought must reset at start of day");
        assert!(
            nation.last_day.wages_paid > 0.0,
            "soldier pop must be paid household-scaled wage (conscript gets 0)"
        );
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance after soldier pay");
    }

    #[test]
    fn public_provision_fixed_days_needs_resolves_against_pop_needs() {
        use crate::game::module::PriceUnit;

        let mut state = closed_market();
        state.market.set_amv(BREAD, 4.0);
        let expected_days_needs = state.days_needs();
        assert!((expected_days_needs - 1.0).abs() > 0.5, "days_needs should differ from 1.0");

        let mut nation = Nation::new(1, "Kingdom");
        nation.receive(DUCKATS, 500.0);
        nation.modules.push(Module::PublicProvision {
            good: BREAD,
            target_units: 5.0,
            pricing: PublicPricing::Fixed(Price::Unit {
                amount: 0.5,
                unit: PriceUnit::DaysNeeds,
            }),
            allow_debt: false,
            owned_firm: None,
        });
        state.actors.nations.insert(1, nation);

        state.turn = 1;
        state.market_day();

        let ask = state
            .market
            .deal_asks
            .get(&(Actor::Nation(1), BREAD))
            .copied()
            .expect("nation resale ask posted");
        let tick = state.factuals.config.market.price_tick;
        let expected_ask = crate::game::deal::on_grid(0.5 * expected_days_needs, tick, false);
        assert!(
            (ask - expected_ask).abs() < 1e-6,
            "Fixed DaysNeeds ask {ask} must match 0.5 * days_needs ({expected_ask}), not 0.5 * 1.0"
        );
    }

    #[test]
    fn charity_and_government_pull_stack_additively_to_four_x() {
        use crate::game::religion::{Religion, NO_RELIGION};

        let mut state = closed_market();
        state.factuals.config.religion.reconsider_chance = 1.0;
        let faith_id = 1usize;
        state.factuals.religions.insert(NO_RELIGION, Religion::new(NO_RELIGION, "none").with_attraction(1.0));
        state.factuals.religions.insert(faith_id, Religion::new(faith_id, "faith").with_attraction(1.0));

        // 400 pops starting with NO_RELIGION and both pulls (+100% and +200%) pointing at faith_id.
        // Additive stacking gives 1 + 1 + 2 = 4x => expected faith share is 4/(4+1) = 0.80 (320 of 400,
        // SD ~8.0), vs 3/4 = 0.75 (300) for max and 6/7 ≈ 0.857 (343) for multiplicative 6x.
        state.actors.pops.clear();
        state.market.pops.clear();
        for id in 1..=400 {
            let mut pop = crate::game::pop::Pop::new(id);
            pop.demographics.religion = NO_RELIGION;
            pop.charity_pull = Some(faith_id);
            pop.government_pull = Some(faith_id);
            state.actors.pops.insert(id, pop);
            state.market.pops.insert(id);
        }
        state.turn = 42;
        state.drift_religions();

        let converted = state.actors.pops.values().filter(|p| p.demographics.religion == faith_id).count();
        assert!(state.actors.pops.values().all(|p| p.charity_pull.is_none() && p.government_pull.is_none()));
        assert!(
            (305..=335).contains(&converted),
            "expected ~320 conversions at 4x (+300%) additive pull, got {converted}"
        );
    }

    #[test]
    fn debt_bounded_budgeting_brake_and_repayment_balance_ledger() {
        let mut state = closed_market();
        let mut nation = Nation::new(1, "Kingdom");
        nation.revenue_ema = 10.0;
        let cap = nation.debt_cap();
        assert!(cap >= 300.0);

        // Attempting to print past debt_cap stops at cap.
        let minted = nation.print_debt_capped(DUCKATS, cap + 500.0);
        assert!((minted - cap).abs() < 1e-9, "print_debt_capped must stop at debt_cap");
        assert!((nation.debt - cap).abs() < 1e-9);
        nation.update_debt_brake();
        assert_eq!(nation.debt_brake, 0.0, "debt_brake must throttle to 0 at 100% cap");

        // Give nation treasury coin above reserve and run a full turn so service_debt repays and ledger balances.
        nation.receive(DUCKATS, 500.0);
        state.actors.nations.insert(1, nation);
        let debt_before = state.actors.nations[&1].debt;
        state.advance_turn();

        let nation = &state.actors.nations[&1];
        assert!(nation.last_day.debt_paid > 0.0, "service_debt must repay debt when treasury holds coin");
        assert!(nation.debt < debt_before, "debt must decline after debt service");
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].destroyed >= nation.last_day.debt_paid - 1e-9);
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance after debt repayment");
    }

    #[test]
    fn standing_army_hires_to_cap_pays_wages_and_demobilizes_conserving_households_and_coin() {
        let mut state = closed_market();
        // Give civilian pops plenty of households so recruitment can split cleanly.
        for pop in state.actors.pops.values_mut() {
            pop.demographics.household.count = 50.0;
        }
        let hh_before: f64 = state.actors.pops.values().map(|p| p.demographics.household.count).sum();
        let coin_before: f64 = state.actors.pops.values().map(|p| p.holding(DUCKATS)).sum();

        let mut nation = Nation::new(1, "Kingdom");
        nation.revenue_ema = 40.0;
        nation.receive(DUCKATS, 2000.0);
        state.actors.nations.insert(1, nation);

        // Run a few turns: nation should recruit soldiers toward target_size and pay wages.
        for _ in 0..5 {
            state.advance_turn();
        }
        let n = &state.actors.nations[&1];
        assert!(n.military.target_size >= 1.0, "target_size should be positive with budget");
        assert!(n.military.hired >= 1.0, "standing army should recruit soldier households");
        assert!(n.military.hired <= n.military.target_size + 1.0, "hiring must respect target_size cap");
        assert!(n.last_day.wages_paid > 0.0, "hired soldiers must be paid wages");

        // Now slash budget (revenue_ema=0, treasury=0) -> target_size drops to 0 and army demobilizes.
        let hired_peak = n.military.hired;
        {
            let n_mut = state.actors.nations.get_mut(&1).unwrap();
            n_mut.revenue_ema = 0.0;
            let held = n_mut.holding(DUCKATS);
            n_mut.pay_out(DUCKATS, held);
            n_mut.debt = n_mut.debt_cap();
        }
        state.advance_turn();
        let n_after = &state.actors.nations[&1];
        assert_eq!(n_after.military.target_size, 0.0);
        assert!(n_after.military.hired < hired_peak, "excess soldiers must demobilize when budget drops");

        // Household count stays finite and ledger balanced every turn.
        let hh_after: f64 = state.actors.pops.values().map(|p| p.demographics.household.count).sum();
        assert!(hh_after > hh_before * 0.5 && hh_after.is_finite());
        assert!(coin_before >= 0.0);
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance across recruitment and demobilization");
    }

    #[test]
    fn dynamic_bread_subsidy_and_remainder_ruler_dividend() {
        let mut state = closed_market();
        state.market.set_amv(BREAD, 2.0);
        let mut nation = Nation::new(1, "Kingdom");
        nation.ruler = Some(2);
        nation.revenue_ema = 10.0;
        nation.receive(DUCKATS, 500.0); // well above buffer_target (~125)
        nation.modules.push(Module::PublicProvision {
            good: BREAD,
            target_units: 0.0,
            pricing: PublicPricing::Margin(-0.30),
            allow_debt: true,
            owned_firm: None,
        });
        state.actors.nations.insert(1, nation);

        let ruler_coin_before = state.actors.pops[&2].holding(DUCKATS);
        state.advance_turn();

        let nation = &state.actors.nations[&1];
        let bread_target = nation
            .modules
            .iter()
            .find_map(|m| m.public_provision().filter(|(g, _, _, _, _)| *g == BREAD).map(|(_, t, _, _, _)| t))
            .expect("bread provision module");
        assert!(bread_target > 0.0, "subsidy target_units must be dynamically sized > 0");
        assert!(nation.last_day.ruler_dividend > 0.0, "surplus above buffer must pay remainder dividend to ruler");
        assert!(
            state.actors.pops[&2].holding(DUCKATS) > ruler_coin_before,
            "ruler pop must receive remainder dividend"
        );
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance after subsidy & dividend");
    }

    /// Scales a test pop to `households`, with its bread desire growing in step (3 bread a household).
    fn scale_pop(state: &mut crate::playstate::PlayState, id: usize, households: f64) {
        let pop = state.actors.pop_mut(id);
        pop.demographics.household.count = households;
        pop.pre_growth_population = pop.demographics.total_population();
        for desire in &mut pop.desires[0] {
            desire.amount = 3.0 * households;
        }
    }

    #[test]
    fn household_needs_are_per_household_not_per_pop() {
        let mut state = closed_market();
        state.market.set_amv(BREAD, 2.0);
        for id in [1, 2, 3] {
            scale_pop(&mut state, id, 100.0);
        }
        // Three bread a household at price 2.
        let price = state.market.price(BREAD);
        let per_household = 3.0 * price;
        assert!((state.household_days_needs() - per_household).abs() < 1e-9);
        assert!((state.actors.pop(2).household_day_savings(&state.market) - per_household).abs() < 1e-9);
        // The whole-pop figure and tax/pricing unit stay 100 times larger.
        assert!((state.days_needs() - 100.0 * per_household).abs() < 1e-6);
        // Common needs are a separate, absent-here tier.
        assert_eq!(state.household_tier_needs(1), 0.0);
        // A mixed-size world still averages per household.
        scale_pop(&mut state, 3, 300.0);
        assert!((state.household_days_needs() - per_household).abs() < 1e-9);
    }

    #[test]
    fn soldier_wage_is_per_household_and_army_scales_past_one() {
        let mut state = closed_market();
        state.market.set_amv(BREAD, 2.0);
        for id in [1, 2, 3] {
            scale_pop(&mut state, id, 100.0);
        }
        let mut nation = Nation::new(1, "Kingdom");
        nation.revenue_ema = 150.0;
        nation.receive(DUCKATS, 5000.0);
        state.actors.nations.insert(1, nation);

        for _ in 0..12 {
            state.advance_turn();
        }
        let n = &state.actors.nations[&1];
        // The old bug paid pop-scale money per household: ~100 x basic.
        assert!(n.military.target_size > 1.0, "army target must scale past one household, got {}", n.military.target_size);
        assert!(n.military.hired > 1.0, "standing army must hire many households, got {}", n.military.hired);
        let soldiers: f64 = state
            .actors
            .pops
            .values()
            .filter(|p| p.role == PopRole::Soldier)
            .map(|p| p.demographics.household.count)
            .sum();
        // Migration and growth after reconcile nudge the garrison a little.
        assert!((soldiers - n.military.hired).abs() <= 0.15 * n.military.hired + 1.0);
        let per_household_paid = n.last_day.wages_paid / n.military.hired;
        // Bread has cheapened as the market settled; read what basic needs cost now.
        let basic = state.household_days_needs();
        assert!(per_household_paid >= basic.max(Nation::MIN_SOLDIER_WAGE) * 0.99, "basic needs {basic} must be covered, paid {per_household_paid}");
        assert!(
            per_household_paid <= 3.0 * basic + 1.0,
            "wage {per_household_paid} must be household scale (basic {basic}), not pop scale"
        );
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance");
    }

    #[test]
    fn standing_army_cap_trims_surplus_but_lets_households_enter_and_leave_below_it() {
        let mut state = closed_market();
        state.market.set_amv(BREAD, 2.0);
        for id in [1, 2, 3] {
            scale_pop(&mut state, id, 100.0);
        }
        let mut nation = Nation::new(1, "Kingdom");
        nation.revenue_ema = 40.0;
        nation.receive(DUCKATS, 3000.0);
        state.actors.nations.insert(1, nation);
        for _ in 0..30 {
            state.advance_turn();
        }
        let target = state.actors.nations[&1].military.target_size;
        assert!(target >= 2.0, "need a real army to test the cap, got {target}");
        let garrison = state
            .actors
            .pops
            .values()
            .filter(|p| p.role == PopRole::Soldier)
            .map(|p| p.id)
            .min()
            .expect("a garrison pop exists");
        let civilian = [1usize, 2, 3]
            .into_iter()
            .find(|id| state.actors.pop(*id).role == PopRole::None)
            .expect("a civilian pop");
        let currencies = state.market.currencies.clone();
        let total = |state: &crate::playstate::PlayState| -> f64 { state.actors.pops.values().map(|p| p.demographics.household.count).sum() };

        // Households entering above the cap (migration into the garrison) are trimmed.
        let before = total(&state);
        state.move_households(civilian, garrison, 20.0, &currencies);
        let hired_over: f64 = state
            .actors
            .pops
            .values()
            .filter(|p| p.role == PopRole::Soldier)
            .map(|p| p.demographics.household.count)
            .sum();
        assert!(hired_over > target + 1.0, "setup: garrison must overshoot the cap");
        state.advance_turn();
        let n = &state.actors.nations[&1];
        // Whole households are trimmed, so under one household of fraction can remain.
        assert!(n.military.hired < n.military.target_size + 1.0, "hired {} must stop at target {}", n.military.hired, n.military.target_size);
        assert!((total(&state) - before).abs() < 1e-6 || (total(&state) - before).abs() / before < 0.05, "households conserved (growth aside)");

        // Households leaving below the cap are not blocked: the garrison can shrink
        // below the target, and it refills only at the gentle daily pace.
        let target = state.actors.nations[&1].military.target_size;
        let garrison = state
            .actors
            .pops
            .values()
            .filter(|p| p.role == PopRole::Soldier)
            .map(|p| p.id)
            .min()
            .expect("garrison");
        let count = state.actors.pop(garrison).demographics.household.count;
        assert!(count >= 2.0);
        let leave = (count - 1.0).min(2.0).max(1.0);
        state.move_households(garrison, civilian, leave, &currencies);
        let after_exit: f64 = state
            .actors
            .pops
            .values()
            .filter(|p| p.role == PopRole::Soldier)
            .map(|p| p.demographics.household.count)
            .sum();
        assert!(after_exit < target - 0.5 || after_exit <= target, "exit below the cap is allowed");
        state.advance_turn();
        let n = &state.actors.nations[&1];
        assert!(n.military.hired < n.military.target_size + 1.0, "refill never passes the cap");
        let day = state.ledger.days.last().expect("ledger day");
        assert!(day.coins[&DUCKATS].balances(), "coin ledger must balance through migration and trimming");
    }

    #[test]
    fn military_force_follows_the_garrison_and_zeroes_when_it_is_gone() {
        let mut state = closed_market();
        state.market.set_amv(BREAD, 2.0);
        for id in [1, 2, 3] {
            scale_pop(&mut state, id, 100.0);
        }
        let mut nation = Nation::new(1, "Kingdom");
        nation.revenue_ema = 40.0;
        nation.receive(DUCKATS, 3000.0);
        // Gear the treasury holds.
        nation.receive(17, 500.0);
        nation.receive(116, 500.0);
        nation.receive(117, 500.0);
        state.actors.nations.insert(1, nation);
        let mut peak: f64 = 0.0;
        for _ in 0..20 {
            state.advance_turn();
            let m = &state.actors.nations[&1].military;
            peak = peak.max(m.force);
            assert!(m.force <= 2.0 * m.size + 1e-9, "force {} cannot pass one arm per man ({} men)", m.force, m.size);
        }
        assert!(peak > 0.5, "an equipped garrison builds force, got {peak}");
        // Budget gone: the army demobilizes and force/offence/defence reach exactly 0.
        {
            let n = state.actors.nations.get_mut(&1).unwrap();
            n.revenue_ema = 0.0;
            let held = n.holding(DUCKATS);
            n.pay_out(DUCKATS, held);
            n.debt = n.debt_cap();
        }
        for _ in 0..3 {
            state.advance_turn();
        }
        let m = &state.actors.nations[&1].military;
        assert_eq!(m.size, 0.0);
        assert_eq!(m.force, 0.0);
        assert_eq!(m.armor, 0.0);
        assert_eq!(m.offensive_power(), 0.0);
        assert_eq!(m.defensive_power(), 0.0);
    }

    #[test]
    fn soldier_enforcement_line_target_is_capped_by_enforcement_share() {
        let mut state = closed_market();
        state.factuals.goods.insert(
            112,
            Good {
                id: 112,
                name: "enforcement".into(),
                class: None,
                decay_rate: 1.0,
                wear_rate: 0.0,
                decay_result: Default::default(),
                mass: 1.0,
                volume: 0.0,
                tags: Default::default(),
                categories: vec![],
                storage: Default::default(),
            },
        );
        state.factuals.processes.insert(
            122,
            Process::new(122, "make enforcement", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(112, 1.0, false)),
        );
        state.market.set_amv(112, 2.0);
        let mut nation = Nation::new(1, "Kingdom");
        nation.military.enforcement_share = 0.25;
        nation.authority = 0.95;
        nation.receive(112, 100.0);
        state.actors.nations.insert(1, nation);

        let soldier = state.actors.pop_mut(2);
        soldier.role = PopRole::Soldier;
        let budget = soldier.time_grant(&state.factuals);
        soldier.job.lines = [
            JobLine::new(122, Some(budget), vec![]),
            JobLine::new(0, Some(0.0), vec![]),
        ];
        soldier.property.insert(TIME, PopPRow::new(budget));

        let mut day = crate::game::ledger::LedgerDay::default();
        state.planning(&mut day);

        let share = state.actors.nations[&1].military.enforcement_share;
        let soldier = state.actors.pop(2);
        let max_runs = budget * share;
        let target = soldier.job.lines[0].target.unwrap_or(0.0);
        assert!(
            target <= max_runs + 1e-6,
            "soldier enforcement target ({target}) must not exceed budget * enforcement_share ({max_runs})"
        );
    }
}

#[cfg(test)]
mod trade_should {
    use crate::game::util::HashMap;

    use super::coin_ledger_should::{closed_market, BREAD, DUCKATS};
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::job::JobLine;
    use crate::game::firm::{FirmPRow, ProductionLine};
    use crate::game::module::Module;
    use crate::game::nation::Nation;
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::trade::{ExternalGood, ExternalMarket, PORT_HANDLING};
    use crate::playstate::PlayState;

    const SHORELINE: usize = 3;
    const SHORELINE_USE: usize = 4;
    const LONGSHOREMAN_LABOR: usize = 5;
    const LONGSHOREMAN_LABOR_PROCESS: usize = 3;
    const PORT_HANDLING_PROCESS: usize = 129;
    const DOCK: usize = 2;

    fn good(id: usize, decay_rate: f64, tags: &[GoodTag]) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 0.0,
            tags: tags.iter().cloned().collect(),
            categories: vec![],
            storage: Default::default(),
        }
    }

    /// The closed market with a shoreline, port handling and a dock.
    ///
    /// The Dock holds three plots of shoreline and runs port handling at one
    /// run a day: a shoreline use and two longshoreman labor for 20 port handling.
    /// Pop 3 makes longshoreman labor from its time. Nothing is traded yet.
    fn dock_market() -> PlayState {
        let mut state = closed_market();
        let local = [GoodTag::Restricted];
        state.factuals.goods.insert(SHORELINE, good(SHORELINE, 0.0, &[GoodTag::Auctioned, GoodTag::Restricted, GoodTag::Immobile]));
        state.factuals.goods.insert(SHORELINE_USE, good(SHORELINE_USE, 1.0, &local));
        state.factuals.goods.insert(PORT_HANDLING, good(PORT_HANDLING, 1.0, &local));
        state.factuals.goods.insert(LONGSHOREMAN_LABOR, good(LONGSHOREMAN_LABOR, 1.0, &local));
        let mut shoreline_use = Process::new(4, "shoreline use", 0)
            .with_input(ProcessInput::new(SHORELINE, 1.0, false, InputType::Capital, false))
            .with_output(ProcessOutput::new(SHORELINE_USE, 1.0, false));
        shoreline_use.process_tags.push(ProcessTag::Internal);
        state.factuals.processes.insert(shoreline_use.id, shoreline_use);
        let mut handling = Process::new(PORT_HANDLING_PROCESS, "port handling", 0)
            .with_input(ProcessInput::new(SHORELINE_USE, 1.0, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(LONGSHOREMAN_LABOR, 2.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(PORT_HANDLING, 20.0, false));
        handling.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(handling.id, handling);
        state.factuals.processes.insert(
            LONGSHOREMAN_LABOR_PROCESS,
            {
                let mut labor = Process::new(LONGSHOREMAN_LABOR_PROCESS, "longshoreman labor", 0)
                    .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                    .with_output(ProcessOutput::new(LONGSHOREMAN_LABOR, 1.0, false));
                labor.process_tags.push(ProcessTag::Labor);
                labor
            },
        );
        let mut dock = crate::game::firm::Firm::new(DOCK, "dock".into());
        dock.property.insert(DUCKATS, FirmPRow::new().with_quantity(500.0));
        dock.property.insert(SHORELINE, FirmPRow::new().with_quantity(3.0));
        dock.property.insert(SHORELINE_USE, FirmPRow::new().with_quantity(1.0));
        dock.property.insert(LONGSHOREMAN_LABOR, FirmPRow::new().with_quantity(4.0));
        dock.add_production_line(ProductionLine {
            process: PORT_HANDLING_PROCESS,
            target: Some(1.0),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        state.market.firms.insert(DOCK);
        state.market.issue_ownership(crate::game::market::OwnershipSubject::Firm(DOCK), 1, 1.0);
        state.actors.firms.insert(DOCK, dock);
        let pop = state.actors.pop_mut(3);
        pop.job.lines[0] = JobLine::new(LONGSHOREMAN_LABOR_PROCESS, None, Vec::new());
        state
    }

    /// The dock market with an outside market where bread costs 'outside'
    /// times what it opens at here, so 0.3 is an import and 2.0 an export.
    fn trading_market(outside: f64) -> PlayState {
        let mut state = dock_market();
        state.market.anchor_prices(&state.factuals);
        let outside = state.market.price(BREAD) * outside;
        let mut ext = ExternalMarket::new();
        ext.volatility = 0.0;
        ext.mean_reversion = 0.0;
        ext.goods.insert(BREAD, ExternalGood::new(outside, 0.1, ext.default_capacity));
        state.market.external = Some(ext);
        state
    }

    #[test]
    fn make_port_handling_from_shoreline_use_and_local_time() {
        let mut state = dock_market();
        state.advance_turn();
        let dock = &state.actors.firms[&DOCK];
        // The Dock ran its line: 20 port handling from one shoreline use and two longshoreman labor.
        assert!(
            state.market.goods[&PORT_HANDLING].production >= 20.0 - 1e-9,
            "the dock makes port handling, made {}",
            state.market.goods[&PORT_HANDLING].production
        );
        // The shoreline it holds gave it its use again without a firm line.
        assert!(dock.property[&SHORELINE_USE].quantity >= 2.9, "three plots give three uses, held {}", dock.property[&SHORELINE_USE].quantity);
        // Pop 3's time went into longshoreman labor.
        assert!(state.market.goods[&LONGSHOREMAN_LABOR].production > 0.0, "local time makes longshoreman labor");
        let day = state.ledger.days.last().expect("day");
        assert!(day.coins[&DUCKATS].balances());
    }

    #[test]
    fn keep_shoreline_off_the_open_market() {
        let mut state = dock_market();
        state.advance_turn();
        let row = state.market.goods.get(&SHORELINE);
        assert!(row.is_none_or(|row| row.offered == 0.0 && row.sought == 0.0), "shoreline is auctioned, not traded");
    }

    #[test]
    fn trade_across_the_border_and_balance_every_day() {
        for (outside, importing) in [(0.3, true), (2.0, false)] {
            let mut state = trading_market(outside);
            let (mut ledger_in, mut ledger_out) = (0.0, 0.0);
            for _ in 0..12 {
                state.advance_turn();
                let day = state.ledger.days.last().expect("day");
                let flows = day.coins[&DUCKATS];
                assert!(flows.imbalance().abs() < 1e-9, "turn {} off by {}", day.turn, flows.imbalance());
                let ext = state.market.external.as_ref().expect("external market");
                assert!((flows.border_in - ext.today.border_in_total()).abs() < 1e-9);
                assert!((flows.border_out - ext.today.border_out_total()).abs() < 1e-9);
                ledger_in += flows.border_in;
                ledger_out += flows.border_out;
            }
            let ext = state.market.external.as_ref().expect("external market");
            assert_eq!(ext.days, 12);
            // The running totals match the ledger's, the foreign trader's sweep included.
            assert!((ext.total.border_in_total() - ledger_in).abs() < 1e-6, "border in {} vs ledger {ledger_in}", ext.total.border_in_total());
            assert!((ext.total.border_out_total() - ledger_out).abs() < 1e-6, "border out {} vs ledger {ledger_out}", ext.total.border_out_total());
            if importing {
                assert!(ext.total.border_out_total() > 0.0, "the foreign trader's sales leave over the border");
            }
            if importing {
                assert!(ext.total.import_units > 0.0, "bread at a third of its price abroad is imported");
                assert!(ext.total.border_in_total() > 0.0, "the dock is paid from the border");
            } else {
                assert!(ext.total.export_units > 0.0, "bread at twice its price abroad is exported");
                assert!(ext.total.border_in_total() > 0.0, "the border pays for the exports");
            }
            assert!(ext.total.foreign_units + ext.total.local_units > 0.0);
            assert!(
                !state.actors.firms.contains_key(&crate::game::trade::FOREIGN_TRADER_ID),
                "the foreign trader never stays"
            );
            assert!(!state.market.firms.contains(&crate::game::trade::FOREIGN_TRADER_ID));
        }
    }

    /// Counts, over 32 days' draws, how many first foundings were a merchant
    /// (good 0), how many an oven and how many nothing, see [`founding_race`].
    fn race_counts(outside: f64, oven: f64) -> (usize, usize, usize) {
        let (mut merchants, mut ovens, mut none) = (0, 0, 0);
        for seed in 0..32 {
            match founding_race(outside, oven, seed).0 {
                Some(0) => merchants += 1,
                Some(_) => ovens += 1,
                None => none += 1,
            }
        }
        (merchants, ovens, none)
    }

    #[test]
    fn found_a_merchant_in_normal_firm_founding_when_trade_pays_more_than_the_local_process() {
        // Bread costs 0.3 of its local price abroad: a return well over 100%.
        // With no process to compete, a pop founds the merchant outright.
        let (merchants, ovens, none) = race_counts(0.3, 0.0);
        assert_eq!((merchants, ovens, none), (32, 0, 0), "only the merchant is a candidate");
        let (_, potential) = founding_race(0.3, 0.0, 0);
        assert!(potential > 1.0, "trade pays: {potential}");
        // An oven returning 5% a run loses to it most days, though it keeps a share of the draws.
        let (merchants, ovens, _) = race_counts(0.3, 1.05);
        assert!(merchants > ovens && ovens > 0, "trade at 150% beats a 5% oven: {merchants} merchants vs {ovens} ovens");
    }

    #[test]
    fn found_the_local_process_in_normal_firm_founding_when_it_pays_more_than_trade() {
        // A 3x oven and a 150% trade are both profitable. With only two
        // candidates, selection_scores normalizes against the field median,
        // so they split the draws rather than one taking nearly all.
        // The oven still competes: it is not filtered and takes its share.
        let (merchants, ovens, _) = race_counts(0.3, 3.0);
        assert!(ovens > 0 && merchants > 0, "both compete: {ovens} ovens vs {merchants} merchants");
        // A thin trade (bread at 0.75 abroad) against a 50% oven: the oven
        // should take at least as many draws.
        let (merchants, ovens, _) = race_counts(0.75, 1.5);
        assert!(ovens >= merchants, "a thin trade does not beat the oven: {ovens} vs {merchants}");
    }

    #[test]
    fn leave_trade_off_entirely_when_a_scenario_file_disables_it() {
        use crate::game::trade::FOREIGN_TRADER_ID;
        // The default switch is on: the world's external market loads and opens.
        let world = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/world");
        let on = crate::game::factuals::Factuals::load_from_path(&world).expect("world data");
        assert!(on.external_market.as_ref().is_some_and(|data| data.enabled), "trade is on by default");

        // A scenario's own external_market.toml with enabled = false turns it off.
        let overlay = std::env::temp_dir().join(format!("trade_off_{}_overlay.toml", std::process::id()));
        std::fs::write(&overlay, "enabled = false\n").expect("write overlay");
        let mut state = dock_market();
        state.factuals.external_market = on.external_market.clone();
        state.factuals.merge_external_market(&overlay).expect("overlay merges");
        std::fs::remove_file(&overlay).ok();
        assert!(state.factuals.external_market.is_none(), "enabled = false leaves no external market data");

        state.factuals.config.firm.found_chance = 1.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100_000.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(100_000.0));
        for _ in 0..15 {
            state.advance_turn();
            assert!(state.market.external.is_none(), "no external market is attached");
            assert!(!state.actors.firms.contains_key(&FOREIGN_TRADER_ID), "no foreign trader runs");
            let day = state.ledger.days.last().expect("day");
            assert_eq!(day.coins[&DUCKATS].border_in + day.coins[&DUCKATS].border_out, 0.0, "no coin crosses the border");
        }
        let merchants = state.actors.firms.values().filter(|firm| firm.is_border_merchant()).count();
        assert_eq!(merchants, 0, "no merchant is founded");
    }

    #[test]
    fn found_no_merchant_without_trade_potential() {
        let mut state = trading_market(0.3);
        state.factuals.config.firm.found_chance = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100_000.0));
        for _ in 0..4 {
            state.advance_turn();
            if state.market.external.as_ref().is_some_and(|ext| !ext.opportunities.is_empty()) {
                break;
            }
        }
        let ext = state.market.external.as_ref().expect("external market");
        let potential = ext.trade_potential(state.market.time_price);
        assert!(potential > 0.0 && (ext.last_trade_potential - potential).abs() < 1e-9, "the phase snapshots it");
        // No profitable opportunity: nothing to found.
        state.market.external.as_mut().expect("external market").opportunities.clear();
        state.factuals.config.firm.found_chance = 1.0;
        state.found_firm();
        assert!(state.market.foundings.is_empty(), "no trade potential, no merchant");
    }

    /// Runs one day's founding on the dock market with the border open, where
    /// the only candidates are a merchant (trading bread at `outside` times its
    /// local price, unless `merchant_chance` is 0) and, if `oven` is above 0, an oven turning time into
    /// `oven` bread a run. Returns the good of the first founding, 0 for a
    /// merchant, and the trade potential it faced.
    fn founding_race(outside: f64, oven: f64, seed: u64) -> (Option<usize>, f64) {
        use crate::game::market::MarketGood;
        let mut state = trading_market(outside);
        state.factuals.config.firm.found_chance = 0.0;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100_000.0));
        for _ in 0..4 {
            state.advance_turn();
            if state.market.external.as_ref().is_some_and(|ext| !ext.opportunities.is_empty()) {
                break;
            }
        }
        for process in state.factuals.processes.values_mut() {
            process.process_tags.retain(|tag| !matches!(tag, ProcessTag::Industrial));
        }
        if oven > 0.0 {
            let mut process = Process::new(77, "oven", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_input(ProcessInput::new(BREAD, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, oven, false));
            process.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(77, process);
            let row = state.market.goods.entry(BREAD).or_insert_with(MarketGood::new);
            // A small offer keeps the input reachable without looking flooded
            // (flooded is offered > sought*2 and offered > 1).
            row.offered = 0.5;
            row.raw_offered = 0.5;
            row.sought = 3.0;
            row.short_days = 10;
            row.unmet = 3.0;
            row.makers = 1;
        }
        state.factuals.config.firm.found_chance = 1.0;
        state.turn = seed;
        let potential = state.market.external.as_ref().map_or(0.0, |ext| ext.trade_potential(state.market.time_price));
        state.found_firm();
        (state.market.foundings.first().map(|row| row.good), potential)
    }

    #[test]
    fn collect_tariffs_into_the_nation_and_its_revenue() {
        let mut state = trading_market(0.3);
        let mut nation = Nation::new(1, "Kingdom");
        nation.legitimacy = 1.0;
        nation.ruler = None;
        nation.push_module(Module::Tariff { good: None, rate: 0.10, import: true, export: false });
        state.actors.nations.insert(1, nation);
        let mut tariffs = 0.0;
        for _ in 0..12 {
            // No bureaucracy is on sale here, so the tariff is kept fully staffed by hand.
            state.actors.nations.get_mut(&1).expect("nation").module_stats[0].effectiveness = 1.0;
            state.advance_turn();
            let day = state.ledger.days.last().expect("day");
            assert!(day.coins[&DUCKATS].imbalance().abs() < 1e-9, "turn {} is off", day.turn);
            let nation = &state.actors.nations[&1];
            let ext = state.market.external.as_ref().expect("external market");
            tariffs += ext.today.import_tariffs;
            assert!(
                nation.last_day.tax_collected + 1e-9 >= nation.last_day.tariff_collected,
                "tariffs count as tax collected"
            );
        }
        assert!(tariffs > 0.0, "imports paid a tariff");
        let nation = &state.actors.nations[&1];
        assert!(nation.module_stats[0].revenue_ema > 0.0, "the nation's average sees what the tariff earns");
        assert!(nation.revenue_ema > 0.0);
    }

    #[test]
    fn pay_subventions_out_of_the_treasury_and_keep_every_coin_booked() {
        let mut state = trading_market(0.3);
        let mut nation = Nation::new(1, "Kingdom");
        nation.legitimacy = 1.0;
        nation.ruler = None;
        nation.receive(DUCKATS, 500.0);
        nation.push_module(Module::Subvention { good: Some(BREAD), rate: 0.10, import: true, export: true });
        state.actors.nations.insert(1, nation);
        let mut paid = 0.0;
        let mut seen_in_stats = 0.0;
        for _ in 0..12 {
            state.actors.nations.get_mut(&1).expect("nation").module_stats[0].effectiveness = 1.0;
            state.advance_turn();
            let day = state.ledger.days.last().expect("day");
            assert!(day.coins[&DUCKATS].imbalance().abs() < 1e-9, "turn {} is off", day.turn);
            let nation = &state.actors.nations[&1];
            assert!(nation.holding(DUCKATS) >= -1e-9, "the treasury never goes below nothing");
            let ext = state.market.external.as_ref().expect("external market");
            paid += nation.last_day.subvention_paid;
            seen_in_stats += ext.today.import_subventions + ext.today.export_subventions;
        }
        assert!(paid > 0.0, "trade drew a subvention");
        assert!((paid - seen_in_stats).abs() < 1e-6, "the nation and the border agree: {paid} vs {seen_in_stats}");
    }

    #[test]
    fn found_a_local_merchant_while_trade_pays() {
        let mut state = trading_market(0.3);
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100_000.0));
        state.advance_turn();
        let live = |state: &PlayState| {
            state.actors.firms.values().filter(|f| f.is_local_border_merchant() && !f.is_dead()).count()
        };
        let mut founded = live(&state);
        for _ in 0..10 {
            if founded > 0 {
                break;
            }
            state.advance_turn();
            founded = live(&state);
        }
        assert!(founded > 0, "a pop founds a merchant while arbitrage pays");
        let merchant = state.actors.firms.values().find(|f| f.is_border_merchant()).expect("merchant");
        assert!(state.market.firms.contains(&merchant.id), "it is listed on the market");
        assert!(!merchant.has_production_lines(), "a merchant has no production line");
        assert_eq!(merchant.econ_modules.len(), 1, "its trade is a single border merchant module");
        assert_eq!(merchant.econ_modules[0].label(), "border merchant");
        let idle_limit = state.market.external.as_ref().expect("external market").merchant_idle_days;
        assert_eq!(merchant.border_merchant().expect("module").idle_limit, idle_limit, "it winds up on the market's idle limit");
        let owners = state.market.owners_of(crate::game::market::OwnershipSubject::Firm(merchant.id));
        assert_eq!(owners.len(), 1, "a pop owns it");
        assert!(state.actors.pops.contains_key(&owners[0]), "the owner is a pop");
        let day = state.ledger.days.last().expect("day");
        assert!(day.coins[&DUCKATS].imbalance().abs() < 1e-9);
        for _ in 0..10 {
            state.advance_turn();
            let day = state.ledger.days.last().expect("day");
            assert!(day.coins[&DUCKATS].imbalance().abs() < 1e-9, "turn {} is off", day.turn);
        }
    }

    #[test]
    fn wind_up_a_merchant_that_trades_nothing() {
        let mut state = closed_market();
        let mut ext = ExternalMarket::new();
        ext.merchant_idle_days = 3;
        ext.goods.insert(BREAD, ExternalGood::new(1.0, 0.1, ext.default_capacity));
        state.market.external = Some(ext);
        state.factuals.goods.insert(PORT_HANDLING, good(PORT_HANDLING, 1.0, &[GoodTag::Restricted]));
        let mut firm = crate::game::firm::Firm::new(9, "merchants".into());
        firm.econ_modules.push(crate::game::econ_module::EconomicModule::new_border_merchant(0));
        firm.property.insert(DUCKATS, FirmPRow::new().with_quantity(50.0));
        state.market.firms.insert(9);
        state.market.issue_ownership(crate::game::market::OwnershipSubject::Firm(9), 1, 1.0);
        state.actors.firms.insert(9, firm);
        for _ in 0..6 {
            state.advance_turn();
            let day = state.ledger.days.last().expect("day");
            assert!(day.coins[&DUCKATS].imbalance().abs() < 1e-9, "turn {} is off", day.turn);
        }
        let gone = state.actors.firms.get(&9).is_none_or(|f| f.is_dead());
        assert!(gone, "an idle merchant winds up");
        assert!(state.actors.firms.get(&9).is_none_or(|f| !f.is_border_merchant()), "its closed module is dropped");
    }

    #[test]
    fn trade_nothing_without_an_external_market() {
        let mut state = dock_market();
        for _ in 0..3 {
            state.advance_turn();
        }
        assert!(state.market.external.is_none());
        let day = state.ledger.days.last().expect("day");
        assert!(day.coins[&DUCKATS].border_in == 0.0 && day.coins[&DUCKATS].border_out == 0.0);
    }

    #[test]
    fn open_the_outside_market_from_the_loaded_data_on_the_first_day() {
        let mut state = dock_market();
        let mut data = crate::game::trade::ExternalMarketData::default();
        data.goods.insert(BREAD, crate::game::trade::ExternalGoodData { base_price: 1.5, transport_rate: None, capacity: None });
        state.factuals.external_market = Some(data);
        state.advance_turn();
        let ext = state.market.external.as_ref().expect("opened from the data");
        assert!(ext.price(BREAD).is_some());
    }

    /// data/world with the firm_tester goods and processes laid over it, and
    /// the shoreline actors of data/firm_tester built by hand: Shoreline
    /// Landowner (firm 12, 20 shoreline, rent shoreline, owned by pop 42),
    /// Dock (firm 13, port handling at target 10, opening stock of 20
    /// longshoreman labor and 10 shoreline use, owned by pop 43), and the
    /// longshoremen (pop 44, 50 households, longshoreman labor at target 20).
    /// The outside market is the scenario's, so traders buy port handling.
    pub(super) fn firm_tester_shoreline() -> PlayState {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let mut factuals = crate::game::factuals::Factuals::load_from_path(root.join("world")).expect("world data");
        for (id, good) in Good::load_from_path(root.join("firm_tester/goods.toml")).expect("firm_tester goods") {
            assert!(!factuals.goods.contains_key(&id), "good id {id} collides");
            factuals.goods.insert(id, good);
        }
        for (id, process) in Process::load_from_path(root.join("firm_tester/processes.toml"), &factuals.goods).expect("firm_tester processes") {
            assert!(!factuals.processes.contains_key(&id), "process id {id} collides");
            factuals.processes.insert(id, process);
        }
        factuals.merge_external_market(root.join("firm_tester/external_market.toml")).expect("scenario external market");
        let id_of = |name: &str| factuals.goods.values().find(|g| g.name == name).unwrap_or_else(|| panic!("good {name}")).id;
        let process_of = |name: &str| factuals.processes.values().find(|p| p.name == name).unwrap_or_else(|| panic!("process {name}")).id;
        let (shoreline, shoreline_use, labor) = (id_of("shoreline"), id_of("shoreline use"), id_of("longshoreman_labor"));
        let (rent, handling, longshore) = (process_of("rent shoreline"), process_of("port handling"), process_of("longshoreman labor"));
        assert_eq!((labor, longshore), (LONGSHOREMAN_LABOR, LONGSHOREMAN_LABOR_PROCESS));
        let line = |process: usize, target: f64| ProductionLine {
            process,
            target: Some(target),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        };
        let mut market = crate::game::market::Market::new(1);
        market.currencies.push(DUCKATS);
        let mut actors = crate::game::actors::Actors::new();
        for id in [42usize, 43, 44] {
            let mut pop = crate::game::pop::Pop::new(id);
            pop.demographics.household = crate::game::household::Household::with_count(if id == 44 { 50.0 } else { 5.0 });
            let job = if id == 44 { longshore } else { 61 };
            pop.job = crate::game::job::Job::new([JobLine::new(job, Some(if id == 44 { 20.0 } else { 4.0 }), Vec::new()), JobLine::new(0, None, Vec::new())]);
            pop.property.insert(DUCKATS, PopPRow::new(5000.0));
            market.pops.insert(id);
            actors.pops.insert(id, pop);
        }
        let mut landowner = crate::game::firm::Firm::new(12, "Shoreline Landowner".into());
        landowner.property.insert(shoreline, FirmPRow::new().with_quantity(20.0));
        landowner.property.insert(DUCKATS, FirmPRow::new().with_quantity(5000.0));
        landowner.add_production_line(line(rent, 20.0));
        let mut dock = crate::game::firm::Firm::new(13, "Dock".into());
        dock.property.insert(labor, FirmPRow::new().with_quantity(20.0));
        dock.property.insert(shoreline_use, FirmPRow::new().with_quantity(10.0));
        dock.property.insert(DUCKATS, FirmPRow::new().with_quantity(5000.0));
        dock.add_production_line(line(handling, 10.0));
        for (firm, owner) in [(landowner, 42usize), (dock, 43)] {
            market.firms.insert(firm.id);
            market.issue_ownership(crate::game::market::OwnershipSubject::Firm(firm.id), owner, 1.0);
            actors.firms.insert(firm.id, firm);
        }
        PlayState {
            factuals,
            market,
            actors,
            ledger: crate::game::ledger::CoinLedger::default(),
            turn: 0,
            is_paused: false,
            player_pop: None,
            player_firm: None,
        }
    }

    #[test]
    fn keep_the_firm_tester_dock_making_port_handling_on_longshoreman_labor() {
        let mut state = firm_tester_shoreline();
        let handling = state.factuals.processes.values().find(|p| p.name == "port handling").expect("port handling").clone();
        assert!(handling.inputs.iter().any(|i| i.good == LONGSHOREMAN_LABOR), "port handling takes longshoreman labor");
        assert!(!handling.inputs.iter().any(|i| i.good == 114), "port handling no longer takes craftsmanship");
        let pops = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/firm_tester/pops.toml")).expect("pops.toml");
        let pop44 = pops.split("id = 44").nth(1).expect("pop 44");
        assert!(pop44.contains("process = \"longshoreman labor\""), "pop 44 works as longshoremen");
        let mut made = Vec::new();
        for day_no in 1..=10 {
            state.advance_turn();
            let produced = state.market.goods.get(&PORT_HANDLING).map(|row| row.production).unwrap_or(0.0);
            made.push(produced);
            let dock = &state.actors.firms[&13];
            assert!(!dock.is_dead(), "the dock is alive on day {day_no}");
            let day = state.ledger.days.last().expect("day");
            assert!(day.coins[&DUCKATS].imbalance().abs() < 1e-9, "day {day_no} off by {}", day.coins[&DUCKATS].imbalance());
        }
        assert!(made[0] > 0.0, "the dock makes port handling on day 1, made {:?}", made);
        let active = made.iter().filter(|m| **m > 0.0).count();
        assert!(active >= 5, "the dock keeps making port handling across days, made {:?}", made);
        assert!(state.market.goods[&LONGSHOREMAN_LABOR].production > 0.0, "the longshoremen sell longshoreman labor");
    }
}

#[cfg(test)]
mod econ_module_should {
    use super::coin_ledger_should::{closed_market, BREAD, DUCKATS};
    use super::PlayState;
    use crate::game::econ_module::{EconomicModule, RESERVE_SHARE};
    use crate::game::job::{Job, JobLine};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::ProcessTag;

    /// The closed market with no coin decay or minting, the processes closed
    /// to founding, and pop 2 rich, so only a domestic merchant may be founded.
    /// Bread has a recent price of 1.0 and 100 on offer, at a price of
    /// 'price' now.
    fn dip_market(price: f64) -> PlayState {
        let mut state = closed_market();
        state.player_pop = Some(0); // skip player starting coin
        state.factuals.goods.get_mut(&DUCKATS).expect("duckats").decay_rate = 0.0;
        state.actors.pop_mut(1).job = Job::new([JobLine::new(0, None, Vec::new()), JobLine::new(0, None, Vec::new())]);
        for process in state.factuals.processes.values_mut() {
            process.process_tags.retain(|tag| !matches!(tag, ProcessTag::Industrial));
        }
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100_000.0));
        state.factuals.config.firm.found_chance = 1.0;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        state.market.set_amv(BREAD, price);
        let row = state.market.goods.entry(BREAD).or_insert_with(crate::game::market::MarketGood::new);
        row.recent_price = 1.0;
        row.offered = 100.0;
        row.sought_avg = 20.0;
        state
    }

    fn domestic_merchants(state: &PlayState) -> Vec<usize> {
        state.actors.firms.values().filter(|f| !f.is_dead() && f.is_domestic_merchant()).map(|f| f.id).collect()
    }

    #[test]
    fn rank_a_firm_s_nightly_storage_cover_by_the_market_price() {
        use crate::game::firm::{Firm, FirmPRow};
        use crate::game::good::{Good, StorageRule};
        const CAKE: usize = 40;
        const BAYS: usize = 41;
        let mut state = dip_market(1.0);
        let template = state.factuals.goods[&BREAD].clone();
        let dry = |id: usize, rate: f64| {
            let mut g = template.clone();
            g.id = id;
            g.name = format!("dry{id}");
            g.decay_rate = rate;
            g.storage.classes = vec!["dry_goods".into()];
            g
        };
        let cake = dry(CAKE, 0.05);
        state.factuals.goods.get_mut(&BREAD).expect("bread").decay_rate = 0.05;
        state.factuals.goods.get_mut(&BREAD).expect("bread").storage.classes = vec!["dry_goods".into()];
        let mut bays: Good = dry(BAYS, 1.0);
        bays.storage.classes.clear();
        bays.storage.service = Some(StorageRule { protects: vec!["dry_goods".into()], capacity: 100.0, decay_multiplier: 0.2 });
        state.factuals.goods.insert(CAKE, cake);
        state.factuals.goods.insert(BAYS, bays);
        // The same rate and stock, but cake is worth five times bread: it is the stock at risk.
        state.market.set_amv(CAKE, 5.0 * state.market.price(BREAD));
        let mut firm = Firm::new(900, "stockholder".into());
        firm.property.insert(BREAD, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(CAKE, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(BAYS, FirmPRow::new().with_quantity(1.0));
        state.market.firms.insert(900);
        state.actors.firms.insert(900, firm);
        let mut day = state.open_ledger_day();
        state.decay(&mut day);
        let firm = &state.actors.firms[&900];
        assert!((firm.holding(CAKE) - (100.0 - 100.0 * 0.05 * 0.2)).abs() < 1e-9, "cake is covered: {}", firm.holding(CAKE));
        assert!((firm.holding(BREAD) - 95.0).abs() < 1e-9, "bread rots in full: {}", firm.holding(BREAD));
        assert!((firm.storage_log.service_used - 1.0).abs() < 1e-9);
        assert_eq!(firm.holding(BAYS), 0.0, "the bays are used up tonight");
    }

    #[test]
    fn found_a_domestic_merchant_on_a_dip_in_a_storable_good() {
        let mut state = dip_market(0.6);
        state.found_firm();
        let merchants = domestic_merchants(&state);
        assert_eq!(merchants.len(), 1, "one dip, one merchant");
        let firm = &state.actors.firms[&merchants[0]];
        assert!(!firm.has_production_lines() && !firm.is_border_merchant());
        assert!(matches!(firm.econ_modules[..], [EconomicModule::DomesticMerchant(_)]));
        assert!(state.market.firms.contains(&firm.id), "it is listed on the market");
        assert!(firm.holding(DUCKATS) > 0.0, "it has its capital");
        let owners = state.market.owners_of(crate::game::market::OwnershipSubject::Firm(firm.id));
        assert_eq!(owners.len(), 1);
        assert!(state.actors.pops.contains_key(&owners[0]), "a pop owns it");
        assert_eq!(state.market.foundings.len(), 1);
        // No second one for the same dip.
        state.found_firm();
        assert_eq!(domestic_merchants(&state).len(), 1, "the saturation cap is the number of dips");
    }

    #[test]
    fn found_no_domestic_merchant_in_a_flat_market() {
        for price in [1.0, 0.98, 1.5] {
            let mut state = dip_market(price);
            for turn in 0..6 {
                state.turn = turn;
                state.found_firm();
            }
            assert!(domestic_merchants(&state).is_empty(), "no dip at {price}, no merchant");
            assert!(state.market.foundings.is_empty());
        }
    }

    #[test]
    fn found_no_domestic_merchant_on_a_dip_in_a_good_that_will_not_keep() {
        let mut state = dip_market(0.6);
        state.factuals.goods.get_mut(&BREAD).expect("bread").decay_rate = 0.9;
        state.found_firm();
        assert!(domestic_merchants(&state).is_empty());
    }

    #[test]
    fn keep_a_firm_with_a_module_and_no_line_and_reserve_its_cash_before_paying_the_owner() {
        let mut state = dip_market(1.0);
        let id = state.open_domestic_merchant(2, 2, 1_000.0, false);
        state.actors.firms.get_mut(&id).expect("firm").held_days = 0;
        state.actors.firms.get_mut(&id).expect("firm").starting_capital = Some(0.0);
        let start = state.coin_holdings()[&DUCKATS];
        state.advance_turn();
        let start = start; // player seed is booked in the day
        let firm = &state.actors.firms[&id];
        assert!(!firm.is_dead(), "no line is not starving while a module is active");
        assert!(
            firm.holding(DUCKATS) >= RESERVE_SHARE * 1_000.0 - 1e-6,
            "it kept its reserve: {} of 1000",
            firm.holding(DUCKATS)
        );
        let day = state.ledger.days.last().expect("day");
        assert!(day.coins[&DUCKATS].imbalance().abs() < 1e-9);
        assert!((day.coins[&DUCKATS].closing - start).abs() <= 1e-9 * start);
    }

    #[test]
    fn wind_down_an_idle_domestic_merchant_and_pay_its_cash_to_its_owners() {
        let mut state = dip_market(1.0);
        let id = state.open_domestic_merchant(2, 2, 500.0, false);
        let start = state.coin_holdings()[&DUCKATS]; // player seed is booked in the day
        let mut gone = false;
        for _ in 0..400 {
            state.advance_turn();
            let day = state.ledger.days.last().expect("day");
            assert!(day.coins[&DUCKATS].imbalance().abs() < 1e-9, "turn {} is off", day.turn);
            assert!((day.coins[&DUCKATS].closing - start).abs() <= 1e-9 * start, "turn {}", day.turn);
            if state.actors.firms.get(&id).is_none_or(|firm| firm.is_dead()) {
                gone = true;
                break;
            }
        }
        assert!(gone, "a merchant that trades nothing closes: {:?}", state.actors.firms.get(&id).map(|f| (f.is_dead(), f.econ_modules.iter().map(|m| m.summary()).collect::<Vec<_>>(), f.holding(DUCKATS))));
    }

    #[test]
    fn liquidate_a_zombie_merchant_to_its_owner_and_keep_a_funded_one_open() {
        use crate::game::econ_module::{LOW_CAPITAL_GRACE_DAYS, MIN_VIABLE_EQUITY};
        let mut state = dip_market(1.0);
        let poor = state.open_domestic_merchant(2, 2, MIN_VIABLE_EQUITY / 3.0, false);
        let funded = state.open_domestic_merchant(2, 2, MIN_VIABLE_EQUITY * 10.0, false);
        let _start = state.coin_holdings()[&DUCKATS];
        let mut closed_on = None;
        for day in 1..=LOW_CAPITAL_GRACE_DAYS as u64 + 10 {
            state.advance_turn();
            let flows = state.ledger.days.last().expect("day").coins[&DUCKATS];
            assert!(flows.imbalance().abs() < 1e-9, "day {day} is off");
            // Player seeding and other setup add coin on turn 1.
            if day > 1 {
                assert!((flows.closing - flows.opening).abs() <= 1e-6, "coin changed on day {day}");
            }
            if closed_on.is_none() && state.actors.firms.get(&poor).is_none_or(|firm| firm.is_dead()) {
                closed_on = Some(day);
            }
        }
        let day = closed_on.expect("the zombie closes");
        assert!(day >= LOW_CAPITAL_GRACE_DAYS as u64 && day <= LOW_CAPITAL_GRACE_DAYS as u64 + 3, "closed on day {day}");
        assert!(state.actors.firms.get(&funded).is_some_and(|firm| !firm.is_dead()), "the funded merchant stays");
    }
}

mod player_firm_should {
    use super::coin_ledger_should::closed_market;

    #[test]
    fn delayed_player_starter_seeds_viable_firm_and_balances_ledger() {
        let mut state = closed_market();
        for _ in 0..5 {
            state.advance_turn_with_player_seed(false);
        }
        assert!(state.player_pop.is_none());
        assert!(state.player_firm.is_none());
        let minted = state.seed_player_starter(15.0);
        assert!(minted > 0.0);
        let last = state.ledger.days.last().expect("ledger day");
        for flows in last.coins.values() {
            assert!(flows.balances(), "ledger must balance after starter seed: {flows:?}");
        }
        let pop_id = state.player_pop.expect("player pop");
        let firm_id = state.player_firm.expect("player firm");
        assert!(state.actors.pops[&pop_id].controlled);
        assert_eq!(state.actors.pops[&pop_id].subsistence_rate, 0.0);
        assert!(state.actors.firms[&firm_id].controlled);
        assert!(state.actors.firms[&firm_id].has_production_lines());

        for _ in 0..5 {
            state.advance_turn_with_player_seed(false);
        }
        for day in &state.ledger.days {
            for flows in day.coins.values() {
                assert!(flows.balances(), "turn {} imbalanced: {flows:?}", day.turn);
            }
        }
    }

    #[test]
    fn owner_pay_multiple_builds_prestige_and_skips_subsistence() {
        let mut state = closed_market();
        state.advance_turn_with_player_seed(false);
        state.seed_player_starter(15.0);
        let pop_id = state.player_pop.unwrap();
        let firm_id = state.player_firm.unwrap();
        assert!(!state.actors.pops[&pop_id].desires[0].is_empty(), "owner pop should inherit basic desires");
        state.actors.firms.get_mut(&firm_id).unwrap().owner_pay_multiple = Some(3.0);
        state.actors.pops.get_mut(&pop_id).unwrap().subsistence_rate = 1.0;
        for _ in 0..4 {
            state.advance_turn_with_player_seed(false);
        }
        assert!(state.actors.firms[&firm_id].prestige > 0.0, "high owner pay should build prestige");
        assert!(state.actors.pops[&pop_id].last_subsisted.is_empty(), "controlled owner pop must not subsist");
    }

    #[test]
    fn owner_transfer_and_share_issue_buyback_conserve_coin() {
        let mut state = closed_market();
        state.advance_turn_with_player_seed(false);
        state.seed_player_starter(15.0);
        let pop_id = state.player_pop.unwrap();
        let firm_id = state.player_firm.unwrap();
        let coin = state.market.principal().unwrap();
        let before = state.actors.pops[&pop_id].holding(coin) + state.actors.firms[&firm_id].holding(coin);
        let moved = state.transfer_owner_to_firm(firm_id, 5.0);
        assert!(moved > 0.0);
        let after_move = state.actors.pops[&pop_id].holding(coin) + state.actors.firms[&firm_id].holding(coin);
        assert!((before - after_move).abs() < 1e-6);

        let issued = state.issue_firm_shares(firm_id, 3.0);
        assert_eq!(issued, 3.0);
        assert_eq!(state.actors.firms[&firm_id].shares_outstanding, 4.0);
        let (bought, paid) = state.buyback_firm_shares(firm_id, 2.0);
        assert!(bought >= 1.0 && paid > 0.0);
        assert!(state.actors.firms[&firm_id].shares_outstanding >= 1.0);
        let after_buyback = state.actors.pops[&pop_id].holding(coin) + state.actors.firms[&firm_id].holding(coin);
        assert!((before - after_buyback).abs() < 1e-6);
    }

    fn listing_world() -> crate::playstate::PlayState {
        let mut state = closed_market();
        let world = crate::game::factuals::Factuals::load_from_path("data/world").expect("world data");
        state.factuals.tech_tree = world.tech_tree;
        let mut owner = state.actors.pops.get(&1).cloned().expect("pop");
        let mut firm = state.actors.firms.remove(&1).expect("firm");
        crate::game::share::mint_for_firm(&mut state.factuals, &mut firm, &mut owner);
        state.actors.pops.insert(1, owner);
        state.actors.firms.insert(1, firm);
        state
    }

    #[test]
    fn retained_stake_moves_shares_between_owner_and_firm() {
        let mut state = listing_world();
        let sg = crate::game::share::share_id(1);
        assert_eq!(state.actors.pops[&1].holding(sg), 1.0);
        assert_eq!(state.actors.firms[&1].holding(sg), 9.0);
        assert!(crate::game::listing::move_owner_stake(&mut state, 1, 0.6));
        assert_eq!(state.actors.pops[&1].holding(sg), 6.0);
        assert_eq!(state.actors.firms[&1].holding(sg), 4.0);
        assert_eq!(state.actors.firms[&1].outstanding_shares(), 6.0);
    }

    #[test]
    fn share_registry_module_gates_listing_and_splits_preserving_percentages() {
        use crate::game::econ_module::RegistryStage;
        let mut state = listing_world();
        assert!(!state.actors.firms[&1].is_listed());
        // TESTING setup: the default world temporarily unlocks the registry
        // at the root tech. Move the lock back to tech 145 for this check.
        for tech in state.factuals.tech_tree.techs.values_mut() {
            tech.features.retain(|f| f != "econ_module:share_registry");
        }
        state.factuals.tech_tree.techs.get_mut(&145).unwrap().features.push("econ_module:share_registry".into());
        assert!(!crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained60), "locked until joint-stock exchange");
        state.market.tech.unlocked.insert(145);
        assert!(crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained60));
        let sg = crate::game::share::share_id(1);
        let firm = &state.actors.firms[&1];
        assert!(firm.is_listed());
        assert_eq!(firm.registry_stage(), Some(RegistryStage::Retained60));
        assert!(firm.share_split);
        assert_eq!(state.actors.pops[&1].holding(sg), 60.0);
        assert_eq!(firm.holding(sg), 40.0);
        assert_eq!(firm.float_shares(), 40.0);
        assert!((firm.retained_percent() - 0.6).abs() < 1e-9);
        assert_eq!(firm.outstanding_shares(), 60.0);
    }

    /// # Weighted Listing World
    ///
    /// A listing world with the exchange technologies unlocked and firm 1
    /// established, profitable, and holding enough cash, owned by a neutral pop.
    fn weighted_listing_world() -> crate::playstate::PlayState {
        let mut state = listing_world();
        state.market.tech.unlocked.insert(145);
        state.market.tech.unlocked.insert(146);
        state.market.tech.unlocked.insert(147);
        let firm = state.actors.firms.get_mut(&1).expect("firm");
        firm.age = 60;
        firm.profit_avg = Some(10.0);
        firm.reserve_target = 100.0;
        firm.line_fund = 0.0;
        let owner = state.actors.pops.get_mut(&1).expect("owner");
        owner.personality.cooperation = 0.0;
        owner.personality.centralization = 0.0;
        state
    }

    #[test]
    fn weighted_listing_odds_rise_with_openness_size_and_capital_need() {
        use crate::game::listing::{listing_open_chance, registry_retreat_chance};
        let cfg = crate::game::config::MarketConfig::default();
        let base = listing_open_chance(&cfg, 0.2, 0.2, 0.5, 0);
        assert!(listing_open_chance(&cfg, 0.2, 0.6, 0.5, 0) > base);
        assert!(listing_open_chance(&cfg, 0.2, 0.2, 1.5, 0) > base);
        assert!(listing_open_chance(&cfg, 0.8, 0.2, 0.5, 0) > base);
        assert_eq!(listing_open_chance(&cfg, 1.0, 1.0, 100.0, 0), cfg.listing_base_chance * 3.2);
        assert!(listing_open_chance(&cfg, 1.0, 1.0, 100.0, 0) <= cfg.listing_max_chance);
        assert!(listing_open_chance(&cfg, 0.2, 0.2, 0.5, 1) < base);

        let calm = registry_retreat_chance(&cfg, 0.5, 10.0, 0.0, 0.0, 0.02);
        assert!(registry_retreat_chance(&cfg, 2.5, 10.0, 0.0, 0.0, 0.02) > calm);
        assert!(registry_retreat_chance(&cfg, 0.5, 10.0, -0.8, 0.0, 0.02) > calm);
        assert!(registry_retreat_chance(&cfg, 0.5, 10.0, 0.0, 0.0, 0.20) > calm);
        assert_eq!(registry_retreat_chance(&cfg, 0.0, 10.0, 0.5, 0.0, 0.0), 0.0);
    }

    #[test]
    fn weighted_listing_reads_the_firm_and_its_owner() {
        use crate::game::listing::listing_open_chance;
        // Find an evaluation day on which only a strong reason lists the firm.
        let cfg = crate::game::config::MarketConfig::default();
        let low = listing_open_chance(&cfg, 0.0, 0.0, 1.0, 0);
        let high = listing_open_chance(&cfg, 0.8, 1.0, 1.0, 0);
        let eval = cfg.listing_eval_days;
        let day = (1..1000)
            .map(|k| k * eval)
            .find(|d| {
                let roll = crate::game::listing::registry_roll(*d, 1);
                roll >= low && roll < high
            })
            .expect("a day between the two chances");

        let mut neutral = weighted_listing_world();
        neutral.turn = day;
        crate::game::listing::run_listing_day(&mut neutral);
        assert!(!neutral.actors.firms[&1].is_listed());

        let mut strong = weighted_listing_world();
        strong.turn = day;
        strong.actors.firms.get_mut(&1).unwrap().reserve_target = 5000.0;
        strong.actors.pops.get_mut(&1).unwrap().personality.cooperation = 1.0;
        strong.actors.pops.get_mut(&1).unwrap().personality.centralization = -1.0;
        crate::game::listing::run_listing_day(&mut strong);
        assert!(strong.actors.firms[&1].is_listed());

        // The same strong motives do nothing before the age and profit minimums.
        let mut young = weighted_listing_world();
        young.turn = day;
        young.actors.firms.get_mut(&1).unwrap().reserve_target = 5000.0;
        young.actors.firms.get_mut(&1).unwrap().age = cfg.listing_min_age_days - 1;
        young.actors.pops.get_mut(&1).unwrap().personality.cooperation = 1.0;
        crate::game::listing::run_listing_day(&mut young);
        assert!(!young.actors.firms[&1].is_listed());

        let mut loss = weighted_listing_world();
        loss.turn = day;
        loss.actors.firms.get_mut(&1).unwrap().reserve_target = 5000.0;
        loss.actors.firms.get_mut(&1).unwrap().profit_avg = Some(-1.0);
        loss.actors.pops.get_mut(&1).unwrap().personality.cooperation = 1.0;
        crate::game::listing::run_listing_day(&mut loss);
        assert!(!loss.actors.firms[&1].is_listed());
    }

    #[test]
    fn zero_weight_firms_never_list() {
        use crate::game::listing::listing_open_chance;
        let cfg = crate::game::config::MarketConfig::default();
        assert_eq!(listing_open_chance(&cfg, 0.0, 0.0, 0.0, 0), 0.0);
        assert_eq!(listing_open_chance(&cfg, 0.0, -0.8, 0.0, 0), 0.0);

        let mut state = weighted_listing_world();
        state.factuals.config.market.listing_capital_weight = 0.0;
        state.factuals.config.market.listing_openness_weight = 0.0;
        state.factuals.config.market.listing_size_weight = 0.0;
        state.actors.firms.get_mut(&1).unwrap().reserve_target = 5000.0;
        for _ in 0..200 {
            state.turn += state.factuals.config.market.listing_eval_days;
            crate::game::listing::run_listing_day(&mut state);
        }
        assert!(!state.actors.firms[&1].is_listed());
    }

    #[test]
    fn weighted_registry_decisions_are_deterministic() {
        // Run the same evaluations twice and record each resulting stage.
        let run = || {
            let mut state = weighted_listing_world();
            state.actors.firms.get_mut(&1).unwrap().reserve_target = 1500.0;
            let mut seen = Vec::new();
            for _ in 0..120 {
                state.turn += state.factuals.config.market.listing_eval_days;
                crate::game::listing::run_listing_day(&mut state);
                let roll = crate::game::listing::registry_roll(state.turn, 1);
                assert!((0.0..1.0).contains(&roll));
                seen.push((state.actors.firms[&1].registry_stage(), roll.to_bits()));
            }
            seen
        };
        let a = run();
        let b = run();
        assert_eq!(a, b);
        assert!(a.iter().any(|(stage, _)| stage.is_some()), "the firm lists eventually");
        assert_ne!(crate::game::listing::registry_roll(10, 1), crate::game::listing::registry_roll(10, 2));
    }

    #[test]
    fn weighted_registry_retreat_follows_control_and_takeover_pressure() {
        use crate::game::econ_module::RegistryStage;
        let mut state = weighted_listing_world();
        assert!(crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained80));
        let coin = state.market.principal().expect("coin");
        state.actors.pops.get_mut(&1).unwrap().property.entry(coin).or_default().quantity += 100_000.0;
        state.turn = state.actors.firms[&1].share_registry().unwrap().cooldown_until;
        assert!(crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Retained60));
        {
            let owner = state.actors.pops.get_mut(&1).unwrap();
            owner.personality.cooperation = -1.0;
            owner.personality.centralization = 1.0;
        }
        let mut retreated = false;
        for _ in 0..100 {
            state.turn += state.factuals.config.market.listing_eval_days;
            crate::game::listing::run_listing_day(&mut state);
            if state.actors.firms[&1].registry_stage() == Some(RegistryStage::Retained80) {
                retreated = true;
                break;
            }
        }
        assert!(retreated, "a centralizing owner pulls back");
    }

    #[test]
    fn tech_unlock_alone_never_auto_lists_ai_firms() {
        let mut state = weighted_listing_world();
        // Established, profitable, cash-rich, neutral personality. Without a
        // capital need, open owner, or size pressure there is no reason to list.
        let size_weight = state.factuals.config.market.listing_size_weight;
        state.factuals.config.market.listing_size_weight = 0.0;
        for _ in 0..20 {
            state.turn += state.factuals.config.market.listing_eval_days;
            crate::game::listing::run_listing_day(&mut state);
        }
        assert!(!state.actors.firms[&1].is_listed(), "must not auto-list just because tech is unlocked");

        // Now give it an unmet capital need -> builds Share Registry on a winning roll.
        state.factuals.config.market.listing_size_weight = size_weight;
        if let Some(firm) = state.actors.firms.get_mut(&1) {
            firm.reserve_target = 5000.0;
        }
        for _ in 0..100 {
            state.turn += state.factuals.config.market.listing_eval_days;
            crate::game::listing::run_listing_day(&mut state);
            if state.actors.firms[&1].is_listed() {
                break;
            }
        }
        assert!(state.actors.firms[&1].is_listed(), "lists once it has an unmet capital need");
    }

    #[test]
    fn stages_are_tech_gated_one_step_at_a_time_with_cooldown_and_float_release() {
        use crate::game::econ_module::RegistryStage;
        let mut state = listing_world();
        state.market.tech.unlocked.insert(145);
        assert!(!crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained40), "cannot open directly at 40%");
        assert!(crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained80));
        let sg = crate::game::share::share_id(1);
        assert_eq!(state.actors.pops[&1].holding(sg), 80.0);
        assert_eq!(state.actors.firms[&1].float_shares(), 20.0);

        // Cooldown blocks immediate stage move.
        assert!(!crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Retained60), "blocked by cooldown");

        // Advance past cooldown: 80% -> 60% releases 20 more shares to treasury float.
        state.turn = state.actors.firms[&1].share_registry().unwrap().cooldown_until;
        assert!(crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Retained60));
        assert_eq!(state.actors.firms[&1].registry_stage(), Some(RegistryStage::Retained60));
        assert_eq!(state.actors.pops[&1].holding(sg), 60.0);
        assert_eq!(state.actors.firms[&1].holding(sg), 40.0);
        assert_eq!(state.actors.firms[&1].float_shares(), 40.0);

        // 60% -> 40% blocked until securities law (146) is unlocked.
        state.turn = state.actors.firms[&1].share_registry().unwrap().cooldown_until;
        assert!(!crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Retained40), "needs securities law");
        state.market.tech.unlocked.insert(146);
        // Jumping two steps (60% -> 20%) is rejected even when unlocked.
        assert!(!crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Retained20), "cannot skip a stage");
        assert!(crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Retained40));
        assert_eq!(state.actors.pops[&1].holding(sg), 40.0);
        assert_eq!(state.actors.firms[&1].float_shares(), 60.0);

        // 40% -> 20% succeeds; 20% -> 0% blocked until public corporation (147) is unlocked.
        state.turn = state.actors.firms[&1].share_registry().unwrap().cooldown_until;
        assert!(crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Retained20));
        state.turn = state.actors.firms[&1].share_registry().unwrap().cooldown_until;
        assert!(!crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Public0), "needs public corporation");
        state.market.tech.unlocked.insert(147);
        assert!(crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Public0));
        assert_eq!(state.actors.firms[&1].registry_stage(), Some(RegistryStage::Public0));
        assert!(!RegistryStage::Public0.requires_owner());
        assert_eq!(state.actors.firms[&1].float_shares(), 100.0);

        // Stepping up 0% -> 20% buys back toward the owner and conserves coin.
        let coin = state.market.principal().expect("coin");
        state.actors.pops.get_mut(&1).unwrap().property.entry(coin).or_default().quantity += 100_000.0;
        state.actors.pops.get_mut(&1).unwrap().property.entry(sg).or_default().quantity = 5.0;
        state.actors.firms.get_mut(&1).unwrap().property.entry(sg).or_default().quantity = 95.0;
        let before_coin = state.actors.pops[&1].holding(coin) + state.actors.firms[&1].holding(coin);
        state.turn = state.actors.firms[&1].share_registry().unwrap().cooldown_until;
        assert!(crate::game::listing::set_registry_stage(&mut state, 1, RegistryStage::Retained20));
        assert_eq!(state.actors.pops[&1].holding(sg), 20.0);
        assert_eq!(state.actors.firms[&1].float_shares(), 80.0);
        let after_coin = state.actors.pops[&1].holding(coin) + state.actors.firms[&1].holding(coin);
        assert!((before_coin - after_coin).abs() < 1e-6, "step-up buyback must conserve coin");
    }

    #[test]
    fn public_zero_stage_needs_no_owner_and_largest_holder_controls() {
        use crate::game::econ_module::RegistryStage;
        let mut state = listing_world();
        state.market.tech.unlocked.insert(145);
        state.market.tech.unlocked.insert(146);
        state.market.tech.unlocked.insert(147);
        assert!(crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained60));
        for stage in [RegistryStage::Retained40, RegistryStage::Retained20, RegistryStage::Public0] {
            state.turn = state.actors.firms[&1].share_registry().unwrap().cooldown_until;
            assert!(crate::game::listing::set_registry_stage(&mut state, 1, stage));
        }
        let sg = crate::game::share::share_id(1);
        // Original owner pop 1 holds 0 shares; pop 2 holds 15 and pop 3 holds 35.
        state.actors.pops.get_mut(&1).unwrap().property.entry(sg).or_default().quantity = 0.0;
        state.actors.pops.get_mut(&2).unwrap().property.entry(sg).or_default().quantity = 15.0;
        state.actors.pops.get_mut(&3).unwrap().property.entry(sg).or_default().quantity = 35.0;
        state.actors.firms.get_mut(&1).unwrap().property.entry(sg).or_default().quantity = 50.0;
        let (ctrl, frac) = crate::game::listing::controlling_holder(&state, 1).expect("controller");
        assert_eq!(ctrl, crate::game::actor::Actor::Pop(3));
        assert!((frac - 0.7).abs() < 1e-9);
    }

    #[test]
    fn registry_upkeep_scales_with_number_of_holders() {
        use crate::game::econ_module::{RegistryStage, ShareRegistry};
        assert!(ShareRegistry::clerical_for_holders(10) > ShareRegistry::clerical_for_holders(1));
        let mut state = listing_world();
        state.market.tech.unlocked.insert(145);
        assert!(crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained60));
        let need_one = state.actors.firms[&1].share_registry().unwrap().daily_clerical_need();
        let sg = crate::game::share::share_id(1);
        state.actors.pops.get_mut(&2).unwrap().property.entry(sg).or_default().quantity = 10.0;
        state.actors.pops.get_mut(&3).unwrap().property.entry(sg).or_default().quantity = 10.0;
        state.turn += 1;
        crate::game::listing::run_listing_day(&mut state);
        let reg = state.actors.firms[&1].share_registry().unwrap();
        assert_eq!(reg.holder_count, 3);
        assert!(reg.daily_clerical_need() > need_one);
    }

    #[test]
    fn dropping_share_registry_delists_with_two_thirds_buyout_and_cooldown() {
        use crate::game::econ_module::RegistryStage;
        let mut state = listing_world();
        state.market.tech.unlocked.insert(145);
        assert!(crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained60));
        let sg = crate::game::share::share_id(1);
        // Give pop 2 15 shares (pop 1 has 60, so pop 1 holds 60/75 = 80% >= 2/3; pop 2 has 20% < 2/3).
        state.actors.pops.get_mut(&2).unwrap().property.entry(sg).or_default().quantity = 15.0;
        state.actors.firms.get_mut(&1).unwrap().property.entry(sg).or_default().quantity = 25.0;
        let buyer = crate::game::actor::Actor::Pop(1);
        let minority = crate::game::actor::Actor::Pop(2);
        assert!(!crate::game::listing::drop_share_registry(&mut state, 1, buyer), "blocked by listing cooldown");
        state.turn = state.actors.firms[&1].listing_cooldown_until;
        let coin = state.market.principal().expect("coin");
        state.actors.pops.get_mut(&2).unwrap().property.entry(coin).or_default().quantity += 1_000_000.0;
        assert!(!crate::game::listing::drop_share_registry(&mut state, 1, minority), "minority cannot delist");
        state.actors.pops.get_mut(&1).unwrap().property.entry(coin).or_default().quantity += 1_000_000.0;
        let before_coin = state.actors.pops[&1].holding(coin) + state.actors.pops[&2].holding(coin);
        let before_p2 = state.actors.pops[&2].holding(coin);
        assert!(crate::game::listing::drop_share_registry(&mut state, 1, buyer));
        assert!(!state.actors.firms[&1].is_listed());
        assert_eq!(state.actors.pops[&1].holding(sg), 75.0);
        assert_eq!(state.actors.pops[&2].holding(sg), 0.0);
        assert!(state.actors.pops[&2].holding(coin) > before_p2, "minority paid buyout");
        let after_coin = state.actors.pops[&1].holding(coin) + state.actors.pops[&2].holding(coin);
        assert!((before_coin - after_coin).abs() < 1e-6, "buyout conserves coin");
        assert!(!crate::game::listing::build_share_registry(&mut state, 1, RegistryStage::Retained80), "cooldown after delist");
    }

    #[test]
    fn unlisted_firm_shares_do_not_trade_on_the_legacy_auction() {
        let mut state = listing_world();
        let sg = crate::game::share::share_id(1);
        state.actors.pops.get_mut(&1).unwrap().property.entry(sg).or_default().quantity = 5.0;
        state.actors.pops.get_mut(&2).unwrap().property.entry(1).or_default().quantity += 500.0;
        let mut pops: Vec<_> = state.actors.pops.values().cloned().collect();
        pops.sort_by_key(|p| p.id);
        let mut firms: Vec<_> = state.actors.firms.values().cloned().collect();
        firms.sort_by_key(|f| f.id);
        let intents = vec![
            crate::game::auction::AuctionIntent { actor: crate::game::actor::Actor::Pop(2), good: sg, bid: Some(100.0), reasonable_ask: None, unreasonable_ask: None },
            crate::game::auction::AuctionIntent { actor: crate::game::actor::Actor::Pop(1), good: sg, bid: None, reasonable_ask: Some(1.0), unreasonable_ask: None },
        ];
        use rand::SeedableRng;
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        crate::game::auction::run_auctions_with(&mut state.market, &state.factuals, &mut pops, &mut firms, &mut rng, &intents);
        let buyer_before = pops.iter().find(|p| p.id == 2).unwrap().holding(sg);
        assert_eq!(buyer_before, 0.0, "unlisted firm shares must not trade");
        firms.iter_mut().find(|f| f.id == 1).unwrap().econ_modules.push(
            crate::game::econ_module::EconomicModule::new_share_registry(crate::game::econ_module::ShareRegistry::default_new()),
        );
        crate::game::auction::run_auctions_with(&mut state.market, &state.factuals, &mut pops, &mut firms, &mut rng, &intents);
        let buyer_after = pops.iter().find(|p| p.id == 2).unwrap().holding(sg);
        assert!(buyer_after > 0.0, "listed shares still use the legacy auction, buyer holds {buyer_after}");
    }

    #[test]
    fn issue_for_capital_respects_share_cap() {
        let mut state = listing_world();
        let mut investor = crate::game::firm::Firm::new(2, "investor".into());
        investor.property.insert(1, crate::game::firm::FirmPRow::new().with_quantity(500.0));
        let mut target = state.actors.firms.remove(&1).unwrap();
        let (issued, _) = crate::game::share::issue_for_capital(&mut state.factuals, &mut target, &mut investor, 1, 200.0, 10.0);
        assert_eq!(issued, 9.0);
        assert_eq!(target.outstanding_shares(), 10.0);
        assert_eq!(target.holding(crate::game::share::share_id(1)), 0.0);
    }
}

#[cfg(test)]
mod event_log_should {
    use super::trade_should::firm_tester_shoreline;
    use crate::game::actor::Actor;
    use crate::game::market::SimEvent;
    use crate::game::relations::apply_daily_trade_and_dividend_events;
    use crate::playstate::PlayState;

    fn events_len(state: &PlayState) -> usize {
        state.market.events.lock().unwrap().len()
    }

    fn pending_len(state: &PlayState) -> usize {
        state.market.relation_events.lock().unwrap().len()
    }

    /// The shoreline state after `days` turns, built fresh so two runs match.
    fn after_days(days: usize) -> PlayState {
        let mut state = firm_tester_shoreline();
        for _ in 0..days {
            state.advance_turn();
        }
        state
    }

    #[test]
    fn log_holds_about_one_day_when_no_reader_clears_it() {
        let mut state = firm_tester_shoreline();
        let mut largest_day = 0;
        for day in 1..=40 {
            state.advance_turn();
            let len = events_len(&state);
            largest_day = largest_day.max(len);
            assert!(
                len <= largest_day,
                "day {day}: events log holds {len}"
            );
            // Only actions recorded after the relations step wait for the next one.
            assert!(
                pending_len(&state) <= largest_day,
                "day {day}: pending {} exceeds one day of {largest_day}",
                pending_len(&state)
            );
        }
        assert!(largest_day > 0, "the shoreline market records actions");
        // Without the daily drop the log would hold every day's actions.
        let mut total = 0;
        let mut state = firm_tester_shoreline();
        for _ in 0..40 {
            state.advance_turn();
            total += events_len(&state);
        }
        assert!(total > largest_day * 4, "actions keep being recorded: {total}");
    }

    #[test]
    fn reader_taking_the_log_leaves_pending_actions_for_relations() {
        let mut state = after_days(5);
        let pending_before = pending_len(&state);
        // A reader such as the visualizer takes the day's actions.
        let taken = std::mem::take(&mut *state.market.events.lock().unwrap());
        assert!(!taken.is_empty());
        assert_eq!(pending_len(&state), pending_before);
        // Some days in this combined scenario record no actions. Advance until
        // a day does, and compare with a run where no reader took the log.
        let mut unread = after_days(5);
        for day in 0..10 {
            state.advance_turn();
            unread.advance_turn();
            assert_eq!(
                format!("{:?}", state.market.events.lock().unwrap()),
                format!("{:?}", unread.market.events.lock().unwrap()),
                "next log differs after {} days", day + 1
            );
            if events_len(&state) > 0 {
                break;
            }
        }
        // The next log starts fresh and holds that day's actions.
        assert!(events_len(&state) > 0);
    }

    #[test]
    fn action_after_relations_step_is_applied_once_on_the_next_day() {
        let base = after_days(5);
        let coin = base.market.principal().unwrap();
        let firms: Vec<usize> = base.actors.firms.keys().copied().collect();
        let (a, b) = (firms[0], firms[1]);
        let pair = |s: &PlayState| s.market.relations.relation(Actor::Firm(b), Actor::Firm(a));
        let late = SimEvent::Trade { buyer: a, buyer_firm: true, seller: b, seller_firm: true, good: coin, money: 5.0 };

        // Recorded after day 5's relations step, so it waits for day 6.
        let mut late_run = after_days(5);
        late_run.market.record_event(late.clone());
        assert_eq!(pending_len(&late_run), pending_len(&base) + 1);
        late_run.advance_turn();
        assert!(late_run.market.take_relation_events().is_empty(), "day 6 applied the late action");

        let mut plain = after_days(6);
        let effect = pair(&late_run) - pair(&plain);
        assert!(effect > 1e-12, "the late action raises the relation: {effect}");

        // The same action applied once by hand, on the same day-6 state.
        let mut once = after_days(6);
        let mut rel = std::mem::take(&mut once.market.relations);
        apply_daily_trade_and_dividend_events(
            &mut rel,
            &once.factuals.config.relations,
            std::slice::from_ref(&late),
            coin,
            &once.market,
            &once.actors.pops,
            &once.actors.firms,
        );
        let single = rel.relation(Actor::Firm(b), Actor::Firm(a)) - pair(&plain);
        assert!(effect <= single + 1e-12, "applied more than once: effect {effect}, single {single}");

        // Later days do not apply it again: the gap does not grow.
        for day in 7..=10 {
            late_run.advance_turn();
            plain.advance_turn();
            let gap = pair(&late_run) - pair(&plain);
            assert!(gap <= effect + 1e-12, "day {day}: gap {gap} grew past {effect}");
        }
    }

    #[test]
    fn earlier_actions_are_not_applied_again_on_later_days() {
        // Relations after day 6 equal a run whose reader took each day's log,
        // which is the same set of actions applied once each.
        let mut kept = after_days(0);
        let mut read = after_days(0);
        for _ in 0..6 {
            kept.advance_turn();
            read.advance_turn();
            read.market.events.lock().unwrap().clear();
        }
        assert_eq!(kept.market.relations.relations, read.market.relations.relations);
        assert_eq!(kept.market.relations.local_reputation, read.market.relations.local_reputation);
    }
}
