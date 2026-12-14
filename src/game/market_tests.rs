#[cfg(test)]
mod growth_should {
    use std::collections::HashMap;

    use crate::game::market::{Market, PopExit};
    use crate::game::household::Household;
    use crate::game::pop::Pop;

    fn member(id: usize, count: f64, cap: Option<f64>) -> Pop {
        let mut pop = Pop::new(id);
        pop.demographics.household = Household::with_count(count);
        pop.population_cap = cap;
        pop
    }

    #[test]
    fn over_the_ceiling_scales_capped_pops_by_one_factor() {
        let mut market = Market::new(1);
        market.pops.insert(1);
        market.pops.insert(2);
        market.pops.insert(3);
        let mut pops = HashMap::from([
            (1, member(1, 12.0, Some(30.0))),
            (2, member(2, 8.0, Some(50.0))),
            (3, member(3, 4.0, None)),
        ]);
        market.rebalance_capped(&mut pops);
        assert!((pops[&1].demographics.household.count - 9.6).abs() < 1e-12);
        assert!((pops[&2].demographics.household.count - 6.4).abs() < 1e-12);
        assert!((pops[&3].demographics.household.count - 4.0).abs() < 1e-12);
        let people = pops[&1].demographics.total_population() + pops[&2].demographics.total_population();
        assert!((people - 80.0).abs() < 1e-9);
    }

    #[test]
    fn under_the_ceiling_leaves_counts_alone() {
        let mut market = Market::new(1);
        market.pops.insert(1);
        let mut pops = HashMap::from([(1, member(1, 2.0, Some(40.0)))]);
        market.rebalance_capped(&mut pops);
        assert_eq!(pops[&1].demographics.household.count, 2.0);
    }

    #[test]
    fn under_one_household_is_recorded_and_unlisted() {
        let mut market = Market::new(1);
        market.pops.insert(1);
        market.pops.insert(2);
        let pops = HashMap::from([
            (1, member(1, 0.4, None)),
            (2, member(2, 1.0, None)),
        ]);
        market.prune_under_one(&pops);
        assert!(!market.pops.contains(&1));
        assert!(market.pops.contains(&2));
        assert_eq!(market.pop_removals().len(), 1);
        assert_eq!(market.pop_removals()[0].id, 1);
        assert_eq!(market.pop_removals()[0].why, PopExit::UnderOneHousehold);
        assert!(pops.contains_key(&1));
    }
}

#[cfg(test)]
mod orders_should {
    use std::collections::{HashMap, HashSet};

    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use crate::game::market::{Market, MarketGood};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow, ProductionLine};
    use crate::game::good::{Good, GoodTag};
    use crate::game::pop::{Pop, ShopBook};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    const GRAIN: usize = 1;
    const BREAD: usize = 3;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn plain(id: usize) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 0.0,
            tags: HashSet::new(),
            categories: vec![],
        }
    }

    fn bread_desire(amount: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(BREAD, DesireTargetType::Consume, 1.0)],
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 1.0,
        }
    }

    #[test]
    fn bids_offers_and_trades_replace_yesterday() {
        // Four satisfaction rounds up by 2%, so the bid is five loaves.
        // Six were posted. Yesterday's book, including its volume, is replaced
        // by today's bid, the posted offer, and the five loaves exchanged.
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(BREAD, plain(BREAD));
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market.goods.insert(
            BREAD,
            MarketGood {
                volume: 2.0,
                sought: 9.0,
                offered: 9.0,
                salability: 0.25,
                ..MarketGood::new()
            },
        );
        market.goods.insert(8, MarketGood::new().with_salability(0.7));
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(10.0));
        buyer.desires[0].push(bread_desire(4.0));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut firms: Vec<Firm> = Vec::new();
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(
            &factuals,
            &mut pops,
            &mut firms,
            &mut rng,
        );
        near(market.goods[&BREAD].sought, 5.0);
        near(market.goods[&BREAD].offered, 6.0);
        near(market.goods[&BREAD].volume, 5.0);
        // Six posted and five sold. The stored 0.25 averages with that sell-through.
        near(market.goods[&BREAD].salability, (0.25 + 5.0 / 6.0) / 2.0);
        near(market.goods[&GRAIN].offered, 10.0);
        near(market.goods[&GRAIN].sought, 0.0);
        near(market.goods[&GRAIN].volume, 0.0);
        // Grain was posted and none sold. A new row starts at 1, then averages with 0.
        near(market.goods[&GRAIN].salability, 0.5);
        // Nobody posted good 8, so its salability stays.
        near(market.goods[&8].offered, 0.0);
        near(market.goods[&8].salability, 0.7);
    }

    /// A market of grain as coin and bread, with the sellers' stock set by `held`.
    fn bread_market(held: &[f64]) -> (Factuals, Market, Vec<Pop>) {
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(BREAD, plain(BREAD));
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        let mut pops = Vec::new();
        for (at, &units) in held.iter().enumerate() {
            let mut seller = Pop::new(at + 2);
            seller.property.insert(BREAD, PopPRow::new(units));
            pops.push(seller);
        }
        (factuals, market, pops)
    }

    #[test]
    fn count_only_whole_buy_steps_as_offered() {
        // Pop 2 holds 2.7 loaves, pop 3 holds 0.6 and pop 4 holds 1.0. Only
        // 2 and 1 are offered: 3. The 3.3 listed before the cut is kept
        // as the raw figure, and what was cut stays with its holder.
        let (factuals, mut market, mut pops) = bread_market(&[2.7, 0.6, 1.0]);
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut [], &mut rng);
        near(market.goods[&BREAD].offered, 3.0);
        near(market.goods[&BREAD].pop_offered, 3.0);
        near(market.goods[&BREAD].raw_offered, 4.3);
        near(pops[0].property[&BREAD].quantity, 2.7);
        near(pops[1].property[&BREAD].quantity, 0.6);
    }

    #[test]
    fn leave_a_holder_of_only_a_fraction_out_of_the_market() {
        // A pop with 0.6 of bread posts no offer and no ask, and the good is
        // not buyable.
        let (mut factuals, mut market, mut pops) = bread_market(&[0.6]);
        factuals.config.deal.enabled = true;
        market.set_amv(BREAD, 1.0);
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut [], &mut rng);
        assert!(market.goods.get(&BREAD).map_or(true, |row| row.offered == 0.0 && !row.deal.buyable));
        assert!(!market.deal_asks.contains_key(&(crate::game::actor::Actor::Pop(2), BREAD)));
        near(pops[0].property[&BREAD].quantity, 0.6);
    }

    #[test]
    fn cut_each_offer_to_the_grid_of_its_good() {
        // A whole good is cut to whole units and a currency to its own thousandth
        // step. An offer left with nothing is dropped.
        let (mut factuals, market, _) = bread_market(&[]);
        factuals.goods.get_mut(&GRAIN).unwrap().tags.insert(crate::game::good::GoodTag::Money);
        let seller = crate::game::actor::Actor::Pop(2);
        let mut offers = vec![
            crate::game::pop::SellOffer { seller, good: BREAD, amount: 2.7 },
            crate::game::pop::SellOffer { seller, good: GRAIN, amount: 10.3806 },
            crate::game::pop::SellOffer { seller, good: 9, amount: 0.99 },
        ];
        market.whole_offers(&factuals, &mut offers);
        assert_eq!(offers.len(), 2);
        near(offers[0].amount, 2.0);
        near(offers[1].amount, 10.38);
    }

    #[test]
    fn leave_an_untradeable_good_as_listed_and_cut_an_auctioned_one() {
        // A skill is tagged untradeable: its 0.4 and 2.7 stay as listed. An
        // auctioned good is cut like any other, and 0.6 of it is dropped.
        let (mut factuals, market, _) = bread_market(&[]);
        let skill = 20;
        let land = 21;
        factuals.goods.insert(skill, plain(skill));
        factuals.goods.insert(land, plain(land));
        factuals.goods.get_mut(&skill).unwrap().tags.insert(crate::game::good::GoodTag::Untradeable);
        factuals.goods.get_mut(&land).unwrap().tags.insert(crate::game::good::GoodTag::Auctioned);
        let seller = crate::game::actor::Actor::Pop(2);
        let mut offers = vec![
            crate::game::pop::SellOffer { seller, good: skill, amount: 0.4 },
            crate::game::pop::SellOffer { seller, good: skill, amount: 2.7 },
            crate::game::pop::SellOffer { seller, good: land, amount: 2.7 },
            crate::game::pop::SellOffer { seller, good: land, amount: 0.6 },
            crate::game::pop::SellOffer { seller, good: BREAD, amount: 2.7 },
        ];
        market.whole_offers(&factuals, &mut offers);
        assert_eq!(offers.len(), 4);
        near(offers[0].amount, 0.4);
        near(offers[1].amount, 2.7);
        assert_eq!((offers[2].good, offers[2].amount), (land, 2.0));
        assert_eq!((offers[3].good, offers[3].amount), (BREAD, 2.0));
    }

    #[test]
    fn keep_an_untradeable_good_out_of_the_book() {
        // A pop holds 2 of a skill and 2.6 of bread. The skill is never
        // posted: it has no row, no offered units and no buyable supply, and
        // the pop keeps all of it. The bread is posted as 2 whole loaves.
        let (mut factuals, mut market, mut pops) = bread_market(&[2.6]);
        let skill = 20;
        factuals.goods.insert(skill, plain(skill));
        factuals.goods.get_mut(&skill).unwrap().tags.insert(crate::game::good::GoodTag::Untradeable);
        pops[0].property.insert(skill, PopPRow::new(2.0));
        factuals.config.deal.enabled = true;
        market.set_amv(skill, 1.0);
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut [], &mut rng);
        assert!(market.goods.get(&skill).map_or(true, |row| row.offered == 0.0 && row.raw_offered == 0.0));
        assert!(market.goods.get(&skill).map_or(true, |row| !row.deal.buyable));
        near(market.goods[&BREAD].offered, 2.0);
        near(pops[0].property[&skill].quantity, 2.0);
    }

    #[test]
    fn leave_an_untradeable_good_out_of_the_hard_split() {
        // A pop needs coin and posts 4 bread at 1 each. Its skills would add
        // value to its offers if they were posted, which would shrink the
        // hard share of the bread. Only the bread is posted, so the whole
        // need falls on it.
        let (mut factuals, mut market, mut pops) = bread_market(&[4.0]);
        let skill = 20;
        factuals.goods.insert(skill, plain(skill));
        factuals.goods.get_mut(&skill).unwrap().tags.insert(crate::game::good::GoodTag::Untradeable);
        pops[0].property.insert(skill, PopPRow::new(400.0));
        market.set_amv(skill, 100.0);
        factuals.config.deal.enabled = true;
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut [], &mut rng);
        assert!(market.goods.get(&skill).map_or(true, |row| row.soft_offered == 0.0 && row.offered == 0.0));
        near(pops[0].property[&skill].quantity, 400.0);
    }

    #[test]
    fn call_a_good_short_when_sought_passes_the_whole_units_offered() {
        // Two pops hold 2.6 loaves each: 5.2 listed, 4 whole. A buyer seeking
        // five finds the good short, which the raw 5.2 would have hidden.
        let (factuals, mut market, mut pops) = bread_market(&[2.6, 2.6]);
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(100.0));
        buyer.desires[0].push(bread_desire(4.0));
        pops.push(buyer);
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut [], &mut rng);
        near(market.goods[&BREAD].sought, 5.0);
        near(market.goods[&BREAD].offered, 4.0);
        assert_eq!(market.goods[&BREAD].short_days, 1);
    }

    #[test]
    fn average_unmet_demand_over_the_window() {
        // Over a window of 4, a day with 8 sought past what traded moves the
        // average a quarter of the way, and a met day moves it back a quarter.
        let mut market = Market::new(1);
        let offered = HashMap::from([(GRAIN, 2.0)]);
        let mut book = ShopBook::default();
        book.sought.insert(GRAIN, 10.0);
        book.volume.insert(GRAIN, 2.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 4.0, (0.95, 0.0));
        near(market.goods[&GRAIN].unmet, 2.0);
        book.sought.insert(GRAIN, 2.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 4.0, (0.95, 0.0));
        near(market.goods[&GRAIN].unmet, 1.5);
    }

    #[test]
    fn count_short_days_and_reset_them_on_a_day_that_is_not_short() {
        let mut market = Market::new(1);
        let offered = HashMap::from([(GRAIN, 2.0)]);
        let mut book = ShopBook::default();
        book.sought.insert(GRAIN, 5.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 1.0, (0.95, 0.0));
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 1.0, (0.95, 0.0));
        assert_eq!(market.goods[&GRAIN].short_days, 2);
        // Sought equal to offered is not short.
        book.sought.insert(GRAIN, 2.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 1.0, (0.95, 0.0));
        assert_eq!(market.goods[&GRAIN].short_days, 0);
    }

    #[test]
    fn salability_counts_coins_listed_after_the_post() {
        // Ten grain were posted. Coins paid in listed six more on the sellers,
        // and twelve were bought. The share is 12 over the 16 offered.
        let mut market = Market::new(1);
        market.goods.insert(GRAIN, MarketGood::new().with_salability(0.5));
        let offered = HashMap::from([(GRAIN, 10.0)]);
        let mut book = ShopBook::default();
        book.volume.insert(GRAIN, 12.0);
        book.raised.insert(GRAIN, 6.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 1.0, (0.95, 0.0));
        near(market.goods[&GRAIN].offered, 10.0);
        near(market.goods[&GRAIN].volume, 12.0);
        near(market.goods[&GRAIN].salability, (0.5 + 12.0 / 16.0) / 2.0);
    }

    #[test]
    fn a_firm_buys_the_gap_and_then_runs_it() {
        // No transport good, so the haul is free. The firm holds five grain
        // and asks for two runs. The pop holds five of the input. The firm
        // buys the two it needs, then one more from the buy pad, pays three
        // grain, and the run turns two of them into eight output.
        const INPUT: usize = 4;
        const OUTPUT: usize = 5;
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(INPUT, plain(INPUT));
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 4.0, true)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        let mut seller = Pop::new(2);
        seller.property.insert(INPUT, PopPRow::new(5.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(5.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(2.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(
            &factuals,
            &mut pops,
            &mut firms,
            &mut rng,
        );
        near(firms[0].property[&INPUT].quantity, 3.0);
        near(firms[0].property[&INPUT].reserve, 3.0);
        near(firms[0].property[&GRAIN].quantity, 2.0);
        near(pops[0].property[&INPUT].quantity, 2.0);
        near(pops[0].property[&INPUT].sold, 3.0);
        near(pops[0].property[&GRAIN].quantity, 3.0);
        near(market.goods[&INPUT].offered, 5.0);
        near(market.goods[&INPUT].sought, 3.0);
        near(market.goods[&INPUT].volume, 3.0);
        assert_eq!(market.goods.get(&GRAIN).map(|row| row.offered).unwrap_or(0.0), 0.0);
        firms[0].produce(&factuals, Some(&market));
        near(firms[0].budget.input_cost, 2.0);
        near(firms[0].budget.output_value, 8.0);
        near(firms[0].production_line[0].attempted, 2.0);
        near(firms[0].production_line[0].completed, 2.0);
        near(firms[0].property[&INPUT].quantity, 1.0);
        near(firms[0].property[&INPUT].consumed, 2.0);
        near(firms[0].property[&OUTPUT].quantity, 8.0);
        near(firms[0].property[&OUTPUT].produced, 8.0);
        near(firms[0].property[&OUTPUT].fresh, 8.0);
    }

    #[test]
    fn a_firm_bids_only_what_its_coins_pay_for() {
        // The firm asks for two runs and the pad, three of the input at one
        // grain each, but holds one grain. Its bid is the one it can pay.
        const INPUT: usize = 4;
        const OUTPUT: usize = 5;
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(INPUT, plain(INPUT));
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 4.0, true)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        let mut seller = Pop::new(2);
        seller.property.insert(INPUT, PopPRow::new(5.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(1.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(2.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        near(market.goods[&INPUT].sought, 1.0);
        near(market.goods[&INPUT].volume, 1.0);
        near(firms[0].property[&INPUT].quantity, 1.0);
        assert_eq!(market.goods[&INPUT].short_days, 0);
    }

    /// # Haul Market
    ///
    /// A firm that needs 20 of a cheap, heavy input bought on the coin grid.
    ///
    /// Grain is the weightless tender. The input weighs 1 and costs 0.1.
    /// Cargo covers 1 bulk a unit and costs 0.1. The seller holds 30 of the
    /// input and `cargo` cargo. The firm holds 100 grain. Returns the
    /// factuals, market, seller, and firm.
    fn haul_market(cargo: f64) -> (Factuals, Market, Pop, Firm) {
        const INPUT: usize = 4;
        const OUTPUT: usize = 5;
        const CARGO: usize = 6;
        let mut factuals = Factuals::new();
        let mut coin = plain(GRAIN);
        coin.mass = 0.0;
        factuals.goods.insert(GRAIN, coin);
        let mut input = plain(INPUT);
        input.tags.insert(GoodTag::Money);
        factuals.goods.insert(INPUT, input);
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        let mut haul = plain(CARGO);
        haul.mass = 0.0;
        haul.decay_rate = 1.0;
        haul.tags.insert(GoodTag::Transport(1.0));
        factuals.goods.insert(CARGO, haul);
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 20.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 5.0, false)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market.set_amv(INPUT, 0.1);
        market.set_amv(CARGO, 0.1);
        let mut seller = Pop::new(2);
        seller.property.insert(INPUT, PopPRow::new(30.0));
        if cargo > 0.0 {
            seller.property.insert(CARGO, PopPRow::new(cargo));
        }
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(100.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        (factuals, market, seller, firm)
    }

    #[test]
    fn a_firm_buys_transport_to_haul_a_cheap_input_on_the_coin_grid() {
        // One coin-grid step of the input bills under a coin step, so the
        // haul, not the purse, is what stops the first meeting.
        let (factuals, mut market, seller, firm) = haul_market(30.0);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        assert!(firms[0].property[&4].quantity + 1e-9 >= 20.0, "{}", firms[0].property[&4].quantity);
        assert!(market.goods[&6].volume > 0.0);
    }

    #[test]
    fn a_firm_short_of_haul_seeks_transport_nobody_offers() {
        let (factuals, mut market, seller, firm) = haul_market(0.0);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        assert!(market.goods[&6].sought > 0.0);
        assert_eq!(market.goods[&6].offered, 0.0);
    }

    #[test]
    fn a_buy_pad_does_not_spend_the_next_inputs_coin() {
        // Two required inputs cost one grain each. The purse holds two.
        // The pad asks for a spare unit only after both needs are covered.
        const INPUT_A: usize = 4;
        const INPUT_B: usize = 6;
        const OUTPUT: usize = 5;
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(INPUT_A, plain(INPUT_A));
        factuals.goods.insert(INPUT_B, plain(INPUT_B));
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT_A, 1.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(INPUT_B, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 1.0, true)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        let mut seller = Pop::new(2);
        seller.property.insert(INPUT_A, PopPRow::new(5.0));
        seller.property.insert(INPUT_B, PopPRow::new(5.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(2.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(
            &factuals,
            &mut pops,
            &mut firms,
            &mut rng,
        );
        near(firms[0].property[&INPUT_A].quantity, 1.0);
        near(firms[0].property[&INPUT_B].quantity, 1.0);
        near(firms[0].property[&GRAIN].quantity, 0.0);
    }


    /// # Tool Shop
    ///
    /// A shop whose recipe spends one labor and uses one tool a run.
    ///
    /// Grain is the tender. Labor rots in a day, the tool lasts, and both
    /// cost 1. Labor is listed first in the recipe. The seller holds
    /// `tools` tools and 5 labor. The firm holds `coin` grain and
    /// `held` tools and plans one run. Returns the factuals, market, seller,
    /// and firm.
    fn tool_shop(tools: f64, coin: f64, held: f64) -> (Factuals, Market, Pop, Firm) {
        const LABOR: usize = 4;
        const TOOL: usize = 6;
        const OUTPUT: usize = 5;
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        let mut labor = plain(LABOR);
        labor.decay_rate = 1.0;
        factuals.goods.insert(LABOR, labor);
        factuals.goods.insert(TOOL, plain(TOOL));
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        factuals.processes.insert(
            1,
            Process::new(1, "shop", 0)
                .with_input(ProcessInput::new(LABOR, 1.0, false, InputType::Destroyed, false))
                .with_input(ProcessInput::new(TOOL, 1.0, false, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 4.0, false)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market.set_amv(LABOR, 1.0);
        market.set_amv(TOOL, 1.0);
        let mut seller = Pop::new(2);
        seller.property.insert(LABOR, PopPRow::new(5.0));
        if tools > 0.0 {
            seller.property.insert(TOOL, PopPRow::new(tools));
        }
        let mut firm = Firm::new(1, "shop".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(coin));
        if held > 0.0 {
            firm.property.insert(TOOL, FirmPRow::new().with_quantity(held));
        }
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        (factuals, market, seller, firm)
    }

    #[test]
    fn a_firm_buys_its_tool_before_the_labor_a_run_spends() {
        // One grain buys one unit. Labor comes first in the recipe, but the
        // tool lasts, so the grain buys the tool and no labor.
        let (factuals, mut market, seller, firm) = tool_shop(5.0, 1.0, 0.0);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        near(firms[0].property[&6].quantity, 1.0);
        assert!(firms[0].property.get(&4).is_none_or(|row| row.quantity == 0.0));
    }

    #[test]
    fn a_firm_without_its_tool_buys_none_of_what_the_run_spends() {
        // Nobody sells the tool, so the run cannot happen and the firm seeks
        // no labor for it, though it could pay.
        let (factuals, mut market, seller, firm) = tool_shop(0.0, 10.0, 0.0);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        near(market.goods[&6].sought, 1.0);
        assert_eq!(market.goods.get(&4).map_or(0.0, |row| row.sought), 0.0);
        assert!(firms[0].property.get(&4).is_none_or(|row| row.quantity == 0.0));
        // With the tool on hand it buys the labor.
        let (factuals, mut market, seller, firm) = tool_shop(0.0, 10.0, 1.0);
        let mut pops = [seller];
        let mut firms = [firm];
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        assert!(firms[0].property[&4].quantity >= 1.0);
    }

    #[test]
    fn a_firm_buys_labor_only_for_the_runs_its_tools_cover() {
        // Three runs need a tool each and the firm holds one, with nobody
        // selling tools. It buys labor for the one covered run and its pad,
        // not for the two runs that lack a tool.
        let (factuals, mut market, seller, mut firm) = tool_shop(0.0, 20.0, 1.0);
        firm.production_line[0].target = Some(3.0);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        let labor = firms[0].property.get(&4).map_or(0.0, |row| row.quantity);
        assert!((1.0..3.0).contains(&labor), "labor {labor}");
    }

    /// The tool shop with its tool made optional, doubling the output, and
    /// listed on the line.
    fn optional_tool_shop(tools: f64, coin: f64, held: f64) -> (Factuals, Market, Pop, Firm) {
        use crate::game::process::InputEffect;
        let (mut factuals, market, seller, mut firm) = tool_shop(tools, coin, held);
        factuals.processes.insert(
            1,
            Process::new(1, "shop", 0)
                .with_input(ProcessInput::new(4, 1.0, false, InputType::Destroyed, false))
                .with_input(ProcessInput::new(6, 1.0, false, InputType::Capital, true).with_optional(InputEffect::Output(1.0)))
                .with_output(ProcessOutput::new(5, 4.0, false)),
        );
        firm.production_line[0].inputs = crate::game::firm::optional_goods(&factuals.processes[&1]);
        (factuals, market, seller, firm)
    }

    #[test]
    fn a_firm_buys_an_optional_tool_first_but_runs_without_one() {
        // The optional tool lasts, so one grain buys it before the labor.
        let (factuals, mut market, seller, firm) = optional_tool_shop(5.0, 1.0, 0.0);
        assert_eq!(firm.production_line[0].inputs, vec![6]);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        near(firms[0].property[&6].quantity, 1.0);
        // With no tool for sale the run is not gated, so it buys its labor.
        let (factuals, mut market, seller, firm) = optional_tool_shop(0.0, 10.0, 0.0);
        let mut pops = [seller];
        let mut firms = [firm];
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        assert!(firms[0].property.get(&4).is_some_and(|row| row.quantity >= 1.0));
    }

    #[test]
    fn a_firm_holding_its_tool_buffer_seeks_no_more_tools() {
        // The firm holds two tools for a run that uses one. Even never
        // finding tools, a buffer of half the need is under a whole tool, so
        // it seeks none. With a need of four, the buffer adds two tools.
        let (factuals, mut market, seller, mut firm) = tool_shop(5.0, 10.0, 2.0);
        firm.deal.bid_fill.insert(6, 0.0);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        assert_eq!(market.goods.get(&6).map_or(0.0, |row| row.sought), 0.0);
        near(firms[0].property[&6].quantity, 2.0);
        let (factuals, mut market, seller, mut firm) = tool_shop(10.0, 20.0, 4.0);
        firm.production_line[0].target = Some(4.0);
        firm.deal.bid_fill.insert(6, 0.0);
        let mut pops = [seller];
        let mut firms = [firm];
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        near(firms[0].property[&6].quantity, 6.0);
    }

    #[test]
    fn keep_a_larger_buffer_of_a_short_and_lasting_input() {
        // With the defaults the pad is 0.01 and a good never found adds half
        // its need, scaled by how much of it lasts 20 days.
        let mut factuals = Factuals::new();
        factuals.goods.insert(4, plain(4));
        let mut rots = plain(5);
        rots.decay_rate = 1.0;
        factuals.goods.insert(5, rots);
        let mut keeps = plain(6);
        keeps.decay_rate = 0.05;
        factuals.goods.insert(6, keeps);
        let share = crate::game::pop::input_buffer_share;
        near(share(&factuals, 4, Some(0.0)), 0.51);
        near(share(&factuals, 4, Some(0.6)), 0.01 + 0.5 * 0.4);
        near(share(&factuals, 4, Some(1.0)), 0.01);
        near(share(&factuals, 4, None), 0.01);
        near(share(&factuals, 5, Some(0.0)), 0.01);
        near(share(&factuals, 6, Some(0.0)), 0.01 + 0.5 * 0.95f64.powf(20.0));
        // A missing good does not last.
        near(share(&factuals, 99, Some(0.0)), 0.01);
    }
    #[test]
    fn a_firm_sale_records_the_price_it_sold_at() {
        // Bread is 3. The firm made six yesterday, lists them, and the
        // buyer takes some. The budget is the units sold times that price.
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(BREAD, plain(BREAD));
        factuals.processes.insert(
            1,
            Process::new(1, "bake", 0).with_output(ProcessOutput::new(BREAD, 1.0, true)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market.set_amv(BREAD, 3.0);
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(20.0));
        buyer.desires[0].push(bread_desire(4.0));
        let mut firm = Firm::new(1, "bakery".into());
        firm.property.insert(
            BREAD,
            FirmPRow {
                quantity: 6.0,
                made: 6.0,
                ..FirmPRow::default()
            },
        );
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(0.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut pops = [buyer];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(
            &factuals,
            &mut pops,
            &mut firms,
            &mut rng,
        );
        let sold = firms[0].property[&BREAD].sold;
        assert!(sold > 0.0);
        near(firms[0].budget.sold_value, sold * 3.0);
        near(firms[0].budget.wage, 0.0);
        near(firms[0].budget.dividend, 0.0);
    }
}

#[cfg(test)]
mod record_keeping_should {
    use std::collections::HashMap;

    use crate::game::market::Market;
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow};
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    #[test]
    fn member_flows_replace_the_day_and_skip_non_members() {
        let mut market = Market::new(1);
        market.pops.insert(1);
        market.firms.insert(3);
        market.goods.insert(
            1,
            crate::game::market::MarketGood {
                salability: 0.25,
                availability: 0.0,
                offered: 6.0,
                sought: 0.0,
                production: 99.0,
                consumption: 99.0,
                stock: 4.0,
                volume: 2.0,
                decayed: 99.0,
                paid: 0.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.goods.insert(9, crate::game::market::MarketGood {
            production: 3.0,
            stock: 2.0,
            ..crate::game::market::MarketGood::new()
        });


        let mut pop = Pop::new(1);
        pop.property.insert(
            1,
            PopPRow::new(7.0)
                .with_produced(4.0)
                .with_consumed(1.0)
                .with_spent(2.0)
                .with_lost(0.5),
        );
        pop.property.get_mut(&1).unwrap().subsisted = 3.0;
        pop.property.insert(2, PopPRow::new(5.0).with_produced(5.0));
        let mut other = Pop::new(2);
        other.property.insert(1, PopPRow::new(1.0).with_produced(9.0));
        let mut firm = Firm::new(3, "shop".into());
        firm.property.insert(
            1,
            FirmPRow {
                produced: 8.0,
                consumed: 1.5,
                spent: 0.25,
                lost: 0.25,
                quantity: 3.0,
                ..FirmPRow::default()
            },
        );
        let mut elsewhere = Firm::new(4, "other".into());
        elsewhere.property.insert(
            1,
            FirmPRow {
                produced: 100.0,
                consumed: 100.0,
                ..FirmPRow::default()
            },
        );
        let pops = HashMap::from([(1, pop), (2, other)]);
        let firms = HashMap::from([(3, firm), (4, elsewhere)]);
        market.record_keeping(&Factuals::new(), &pops, &firms);

        let good = &market.goods[&1];
        near(good.production, 12.0);
        near(good.consumption, 4.75);
        near(good.decayed, 0.75);
        near(good.stock, 4.0);
        near(good.offered, 6.0);
        near(good.volume, 2.0);
        near(good.salability, 0.25);
        near(market.goods[&2].production, 5.0);
        near(market.goods[&2].consumption, 0.0);
        near(market.goods[&9].production, 0.0);
        near(market.goods[&9].stock, 2.0);
        // Only pops count here: pop 1 made three by subsistence and ate one.
        near(good.subsisted, 3.0);
        near(good.eaten, 1.0);
        // Offered six, sought none. The morning value of 1 falls by the capped step.
        near(market.stored_amv(1).unwrap(), 0.95);
        assert!(market.stored_amv(2).is_none());
    }
}

#[cfg(test)]
mod move_prices_should {
    use crate::game::market::Market;
    use crate::game::factuals::Factuals;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    /// Factuals with a price tick of 0.001, so a test reads a one-thousandth grid.
    fn cent_tick() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.market.price_tick = 0.001;
        factuals
    }

    /// Factuals whose price step is never slowed and not rounded, so a test reads the full step.
    fn flat() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.market.price_stab_weight = 0.0;
        factuals.config.market.price_tick = 0.0;
        factuals
    }

    fn method(id: usize, inputs: Vec<ProcessInput>, output: usize, amount: f64) -> Process {
        let mut process = Process::new(id, format!("p{id}"), 0);
        for input in inputs {
            process = process.with_input(input);
        }
        process.with_output(ProcessOutput::new(output, amount, false))
    }

    fn input(good: usize, amount: f64, optional: bool) -> ProcessInput {
        ProcessInput::new(good, amount, false, InputType::Destroyed, optional)
    }

    #[test]
    fn a_cleared_good_moves_one_tick_in_the_direction_of_its_gap() {
        // Everything traded leaves almost nothing over: 100 sought against
        // 101 offered, 100 traded leaves 1 of 100, a share of 0.01. The
        // move is far under a tick, and rounds to one tick down.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            crate::game::market::MarketGood { sought: 100.0, offered: 101.0, volume: 100.0, ..crate::game::market::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        near(market.stored_amv(5).unwrap(), 0.999);
        // The same gap the other way rises one tick.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            crate::game::market::MarketGood { sought: 101.0, offered: 100.0, volume: 100.0, ..crate::game::market::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        near(market.stored_amv(5).unwrap(), 1.001);
        // Perfectly balanced holds where it is.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            crate::game::market::MarketGood { sought: 100.0, offered: 100.0, volume: 100.0, ..crate::game::market::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        near(market.stored_amv(5).unwrap(), 1.0);
    }

    /// [`flat`] with bids and asks on.
    fn dealing() -> Factuals {
        let mut factuals = flat();
        factuals.config.deal.enabled = true;
        factuals
    }

    #[test]
    fn damp_the_core_move_on_a_day_with_buyable_supply_and_no_trade() {
        // Short, 10 sought of 5 offered, nothing traded: the core rises 5%.
        // With buyable supply posted a quarter of that is kept: 1.0125.
        let short = |buyable: bool| {
            let mut market = Market::new(1);
            market.set_amv(5, 1.0);
            let mut row = crate::game::market::MarketGood { sought: 10.0, offered: 5.0, ..crate::game::market::MarketGood::new() };
            row.deal.buyable = buyable;
            market.goods.insert(5, row);
            market
        };
        let mut whole = short(false);
        whole.move_prices(&dealing());
        near(whole.stored_amv(5).unwrap(), 1.05);
        assert!(!whole.goods[&5].deal.damped);
        let mut damped = short(true);
        damped.move_prices(&dealing());
        near(damped.stored_amv(5).unwrap(), 1.0125);
        assert!(damped.goods[&5].deal.damped);
        // The share comes from the config, and 1 damps nothing.
        let mut factuals = dealing();
        factuals.config.market.no_trade_damp = 0.5;
        let mut half = short(true);
        half.move_prices(&factuals);
        near(half.stored_amv(5).unwrap(), 1.025);
        factuals.config.market.no_trade_damp = 1.0;
        let mut none = short(true);
        none.move_prices(&factuals);
        near(none.stored_amv(5).unwrap(), 1.05);
    }

    #[test]
    fn damp_a_fall_the_same_way_and_leave_a_day_that_traded_whole() {
        // 3 sought of 100 offered, unsold and nothing traded: the whole step
        // is the unsold fall; damped it is a quarter.
        let unsold = |buyable: bool, volume: f64| {
            let mut market = Market::new(1);
            market.set_amv(5, 1.0);
            let mut row = crate::game::market::MarketGood { sought: 0.0, offered: 100.0, volume, ..crate::game::market::MarketGood::new() };
            row.deal.buyable = buyable;
            market.goods.insert(5, row);
            market
        };
        let mut whole = unsold(false, 0.0);
        whole.move_prices(&dealing());
        let fall = 1.0 - whole.stored_amv(5).unwrap();
        assert!(fall > 0.0);
        let mut damped = unsold(true, 0.0);
        damped.move_prices(&dealing());
        near(1.0 - damped.stored_amv(5).unwrap(), fall * 0.25);
        // Something traded: the day is not a no-trade day, so no damping.
        let mut traded = unsold(true, 5.0);
        traded.goods.get_mut(&5).unwrap().sought = 5.0;
        traded.move_prices(&dealing());
        assert!(!traded.goods[&5].deal.damped);
        // A good that did not move was not damped.
        let mut still = Market::new(1);
        still.set_amv(5, 1.0);
        let mut row = crate::game::market::MarketGood { sought: 5.0, offered: 5.0, ..crate::game::market::MarketGood::new() };
        row.deal.buyable = true;
        still.goods.insert(5, row);
        still.move_prices(&dealing());
        near(still.stored_amv(5).unwrap(), 1.0);
        assert!(!still.goods[&5].deal.damped);
    }

    #[test]
    fn leave_the_move_whole_with_the_deal_layer_off() {
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = crate::game::market::MarketGood { sought: 10.0, offered: 5.0, ..crate::game::market::MarketGood::new() };
        row.deal.buyable = true;
        market.goods.insert(5, row);
        market.move_prices(&flat());
        near(market.stored_amv(5).unwrap(), 1.05);
    }

    #[test]
    fn mark_a_good_buyable_only_when_a_seller_posts_a_whole_buy_step_of_it() {
        // Pop 1 holds 0.6 of bread, under the step of 1, so it posts none, and
        // pop 2 posts 2 of cheese. Only cheese is buyable.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.set_amv(6, 1.0);
        let factuals = dealing();
        let mut pops = vec![crate::game::pop::Pop::new(1), crate::game::pop::Pop::new(2)];
        pops[0].property.insert(5, crate::game::pop_property::PopPRow::new(0.6));
        pops[1].property.insert(6, crate::game::pop_property::PopPRow::new(2.0));
        let mut rng = <rand::rngs::StdRng as rand::SeedableRng>::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut [], &mut rng);
        assert!(!market.goods.get(&5).is_some_and(|row| row.deal.buyable));
        assert!(market.goods[&6].deal.buyable);
    }

    #[test]
    fn pull_the_price_toward_what_the_day_paid() {
        // A balanced ledger holds bread at 1. Ten loaves traded for 12, so
        // the pull is 0.4 of the 20% gap: 1.08.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = crate::game::market::MarketGood { sought: 10.0, offered: 10.0, volume: 10.0, ..crate::game::market::MarketGood::new() };
        row.deal.traded_value = 12.0;
        market.goods.insert(5, row);
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.08);
        near(market.goods[&5].deal.core_move, 0.0);
        near(market.goods[&5].deal.pull_move, 0.08);
        assert!(!market.goods[&5].deal.stand_in_used);
        // A wide gap is capped at a tenth of the price.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = crate::game::market::MarketGood { sought: 10.0, offered: 10.0, volume: 10.0, ..crate::game::market::MarketGood::new() };
        row.deal.traded_value = 30.0;
        market.goods.insert(5, row);
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.1);
    }

    #[test]
    fn pull_toward_the_middle_of_the_stand_in_bid_and_the_highest_ask() {
        // Nothing traded or was asked for, so the core holds. Affordable
        // unmet buyers bid 1.10 and no ask stands, so the market price 1.00
        // stands in for it: 1.05, a pull of 0.4 of the 5%, which is 1.02.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = crate::game::market::MarketGood::new();
        row.deal.stand_in_bid = Some(1.1);
        market.goods.insert(5, row);
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.02);
        assert!(market.goods[&5].deal.stand_in_used);
        assert_eq!(market.deal_stats.stand_in_goods, 1);
        // The highest standing ask, 1.30 of two, makes the middle 1.20, a
        // pull of 0.4 of the 20%: the price rises.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = crate::game::market::MarketGood::new();
        row.deal.stand_in_bid = Some(1.1);
        market.goods.insert(5, row);
        market.deal_asks.insert((crate::game::actor::Actor::Pop(1), 5), 0.8);
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), 5), 1.3);
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.08);
        // With no stand-in the pull is 0.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(5, crate::game::market::MarketGood::new());
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.0);
        assert_eq!(market.deal_stats.stand_in_goods, 0);
    }

    #[test]
    fn move_an_unbid_untraded_price_to_the_highest_ask_standing() {
        // Offered with no trade and no bid: the asks set the price, and the
        // highest of them leads, not the cheapest.
        let priced = |asks: &[f64]| {
            let mut market = Market::new(1);
            market.set_amv(5, 1.0);
            market.goods.insert(5, crate::game::market::MarketGood { offered: 5.0, ..crate::game::market::MarketGood::new() });
            for (at, &ask) in asks.iter().enumerate() {
                market.deal_asks.insert((crate::game::actor::Actor::Pop(at + 1), 5), ask);
            }
            market.move_prices(&dealing());
            market.stored_amv(5).unwrap()
        };
        let both = priced(&[0.5, 0.9]);
        near(both, priced(&[0.9]));
        assert!(both > priced(&[0.5]) + 1e-6, "{both}");
    }

    #[test]
    fn apply_the_larger_of_the_core_and_the_pull_when_nothing_traded() {
        // Short with no trade: the core rises. A stand-in of 1.5 against
        // the market price 1.0 pulls 10%, at the cap. Only the larger of
        // the two moves the price.
        let short = || {
            let mut market = Market::new(1);
            market.set_amv(5, 1.0);
            let mut row = crate::game::market::MarketGood { sought: 10.0, offered: 5.0, ..crate::game::market::MarketGood::new() };
            row.deal.stand_in_bid = Some(1.5);
            market.goods.insert(5, row);
            market
        };
        let mut core_only = short();
        core_only.goods.get_mut(&5).unwrap().deal.stand_in_bid = None;
        core_only.move_prices(&dealing());
        let core = core_only.stored_amv(5).unwrap();
        assert!(core > 1.0);
        let mut both = short();
        both.move_prices(&dealing());
        let price = both.stored_amv(5).unwrap();
        near(price, core.max(1.1));
        assert!(price < core + 0.1 - 1e-6, "{price} stacked on {core}");
        // A day that traded still stacks the pull on the core.
        let mut traded = Market::new(1);
        traded.set_amv(5, 1.0);
        let mut row = crate::game::market::MarketGood { sought: 12.0, offered: 10.0, volume: 10.0, ..crate::game::market::MarketGood::new() };
        row.deal.traded_value = 12.0;
        traded.goods.insert(5, row);
        traded.move_prices(&dealing());
        let mut plain = Market::new(1);
        plain.set_amv(5, 1.0);
        plain.goods.insert(5, crate::game::market::MarketGood { sought: 12.0, offered: 10.0, volume: 10.0, ..crate::game::market::MarketGood::new() });
        plain.move_prices(&flat());
        near(traded.stored_amv(5).unwrap(), plain.stored_amv(5).unwrap() + 0.08);
    }

    #[test]
    fn not_pull_with_deals_off() {
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = crate::game::market::MarketGood { sought: 10.0, offered: 10.0, volume: 10.0, ..crate::game::market::MarketGood::new() };
        row.deal.traded_value = 12.0;
        market.goods.insert(5, row);
        market.move_prices(&flat());
        near(market.stored_amv(5).unwrap(), 1.0);
    }

    #[test]
    fn a_good_that_did_not_trade_moves_at_full_speed() {
        // Nothing traded, or no weight on trade: the whole step.
        near(crate::game::market::stability(8.0, 4.0, 0.0, 1.0), 1.0);
        near(crate::game::market::stability(0.0, 5.0, 0.0, 1.0), 1.0);
        near(crate::game::market::stability(0.0, 0.0, 0.0, 1.0), 1.0);
        near(crate::game::market::stability(100.0, 120.0, 100.0, 0.0), 1.0);
        // Left over beyond the weighted trade is capped at the whole step.
        near(crate::game::market::stability(100.0, 300.0, 10.0, 1.0), 1.0);
    }

    #[test]
    fn weigh_what_is_left_over_against_what_traded() {
        // 100 sought, 120 offered, 100 traded: 20 unsold, none unmet, so
        // 20 / (1 * 100) = 0.2.
        near(crate::game::market::stability(100.0, 120.0, 100.0, 1.0), 0.2);
        // 100 sought, 80 offered, 80 traded: 20 unmet over 80.
        near(crate::game::market::stability(100.0, 80.0, 80.0, 1.0), 0.25);
        // Both sides add: 30 unmet and 10 unsold over 70.
        near(crate::game::market::stability(100.0, 80.0, 70.0, 1.0), 40.0 / 70.0);
        // A weight of 2 halves it.
        near(crate::game::market::stability(100.0, 120.0, 100.0, 2.0), 0.1);
    }

    #[test]
    fn a_traded_good_slows_its_step_and_keeps_its_direction() {
        // 100 sought against 120 offered, 100 traded, every offer hard. The
        // full step is 0.10 * (-20/120) and it keeps 0.2, falling.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            crate::game::market::MarketGood { sought: 100.0, offered: 120.0, volume: 100.0, ..crate::game::market::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        let fell: f64 = 1.0 - 0.10 * (20.0 / 120.0) * 0.2;
        assert!(market.stored_amv(5).unwrap() < 1.0);
        near(market.stored_amv(5).unwrap(), (fell / 0.001_f64 + 1e-9).floor() * 0.001);
        // 120 sought against 100 offered, 100 traded: rises.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            crate::game::market::MarketGood { sought: 120.0, offered: 100.0, volume: 100.0, ..crate::game::market::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        let rose: f64 = 1.0 + 0.10 * (20.0 / 120.0) * 0.2;
        assert!(market.stored_amv(5).unwrap() > 1.0);
        near(market.stored_amv(5).unwrap(), (rose / 0.001_f64 - 1e-9).ceil() * 0.001);
    }

    #[test]
    fn keep_every_price_on_the_tick_grid_and_never_below_one_tick() {
        // Rounding is up for a rise and down for a fall.
        near(crate::game::market::on_tick(1.0, 1.0004, 0.001), 1.001);
        near(crate::game::market::on_tick(1.0, 0.9996, 0.001), 0.999);
        // On the grid already it stays, up or down.
        near(crate::game::market::on_tick(1.0, 1.002, 0.001), 1.002);
        near(crate::game::market::on_tick(1.0, 0.998, 0.001), 0.998);
        // A price that did not move goes to the nearest multiple.
        near(crate::game::market::on_tick(1.00049, 1.00049, 0.001), 1.0);
        near(crate::game::market::on_tick(1.00051, 1.00051, 0.001), 1.001);
        // Never under one tick, even for a fall or a tiny start.
        near(crate::game::market::on_tick(0.0011, 0.0002, 0.001), 0.001);
        near(crate::game::market::on_tick(0.0001, 0.0001, 0.001), 0.001);
        // No tick leaves the price alone.
        near(crate::game::market::on_tick(1.0, 1.0004, 0.0), 1.0004);
        // A good that has not been priced opens on the grid, and a small
        // step off a low price is a whole tick, half of 0.002.
        let mut market = Market::new(1);
        market.set_amv(5, 0.002);
        market.goods.insert(
            5,
            crate::game::market::MarketGood { sought: 10.0, offered: 20.0, volume: 10.0, ..crate::game::market::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        near(market.stored_amv(5).unwrap(), 0.001);
    }

    #[test]
    fn a_shortage_moves_the_amv() {
        let mut market = Market::new(1);
        market.set_amv(5, 0.5);
        market.goods.insert(
            5,
            crate::game::market::MarketGood {
                stock: 3.0,
                sought: 8.0,
                offered: 4.0,
                volume: 1.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.move_prices(&flat());

        // The whole clamped step lands on the one value.
        near(market.stored_amv(5).unwrap(), 0.525);
        near(market.price(5), 0.525);
        market.set_amv(1, 2.0);
        near(market.price(1), 2.0);
        near(market.price(5), 0.525);
        near(market.stored_amv(5).unwrap(), 0.525);

        let mut fresh = Market::new(2);
        fresh.goods.insert(
            6,
            crate::game::market::MarketGood {
                sought: 8.0,
                offered: 4.0,
                volume: 1.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        fresh.move_prices(&flat());
        // A missing value starts at 1 and takes the whole step.
        near(fresh.stored_amv(6).unwrap(), 1.05);
        near(market.goods[&5].stock, 3.0);
        near(market.goods[&5].offered, 4.0);
    }

    #[test]
    fn a_small_gap_uses_the_configured_gain() {
        let mut market = Market::new(1);
        market.set_amv(5, 0.5);
        market.goods.insert(
            5,
            crate::game::market::MarketGood {
                sought: 10.0,
                offered: 9.0,
                volume: 1.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        let mut factuals = flat();
        factuals.config.market.price_gain = 0.05;
        market.move_prices(&factuals);
        near(market.stored_amv(5).unwrap(), 0.5025);
    }

    #[test]
    fn leave_an_auctioned_good_alone_and_cost_what_it_feeds_at_a_unit_of_time() {
        // Good 6 is auctioned and sought with nothing offered. It opens no
        // value and keeps none. Good 8 is rented from it as capital, so its
        // cost counts good 6 at one unit of time: 4 units of 6 per 1 of 8,
        // and it opens at 4.4 whatever good 6 was bid.
        let mut market = Market::new(1);
        market.goods.insert(6, crate::game::market::MarketGood { sought: 1.0, ..crate::game::market::MarketGood::new() });
        market.goods.insert(8, crate::game::market::MarketGood { sought: 5.0, offered: 1.0, ..crate::game::market::MarketGood::new() });
        let mut factuals = flat();
        factuals.goods.insert(
            6,
            crate::game::good::Good {
                id: 6,
                name: "land".into(),
                class: None,
                decay_rate: 0.0,
                wear_rate: 0.0,
                decay_result: std::collections::HashMap::new(),
                mass: 0.0,
                volume: 0.0,
                tags: std::collections::HashSet::from([crate::game::good::GoodTag::Auctioned]),
                categories: vec![],
            },
        );
        factuals.processes.insert(
            1,
            Process::new(1, "rent", 0)
                .with_input(ProcessInput::new(6, 4.0, false, InputType::Capital, false))
                .with_output(ProcessOutput::new(8, 1.0, false)),
        );
        market.move_prices(&factuals);
        assert!(market.stored_amv(6).is_none());
        near(market.price(6), 1.0);
        near(market.stored_amv(8).unwrap(), 4.4);
        // A stored value on an auctioned good stays where it is.
        market.set_amv(6, 2.5);
        market.goods.get_mut(&6).unwrap().sought = 4.0;
        market.move_prices(&factuals);
        near(market.stored_amv(6).unwrap(), 2.5);
    }

    #[test]
    fn remember_a_price_that_falls_more_slowly_than_it_falls() {
        // Grain is offered and never sought, so its value of 1 falls 0.5%
        // a day. The first value written sets its recent price, and each day
        // after moves it a thirtieth of the way toward the new value.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(5, crate::game::market::MarketGood { offered: 6.0, ..crate::game::market::MarketGood::new() });
        let factuals = flat();
        market.move_prices(&factuals);
        let first = market.stored_amv(5).unwrap();
        near(market.goods[&5].recent_price, first);
        market.move_prices(&factuals);
        let second = market.stored_amv(5).unwrap();
        near(market.goods[&5].recent_price, first + (second - first) / 30.0);
        assert!(market.goods[&5].recent_price > second);
    }

    #[test]
    fn an_unpriced_good_opens_at_its_dearest_cost() {
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(8, 1.0 / 3.0);
        market.goods.insert(
            2,
            crate::game::market::MarketGood {
                sought: 5.0,
                offered: 1.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.goods.insert(7, crate::game::market::MarketGood::new());
        market.goods.insert(8, crate::game::market::MarketGood::new());
        market.goods.insert(9, crate::game::market::MarketGood::new());
        let mut factuals = flat();
        // 4 inputs at 0.5 is a unit cost of 2. The optional pile is not in the cost.
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        factuals.processes.insert(
            2,
            method(2, vec![input(1, 1.0, false), input(3, 100.0, true)], 2, 1.0),
        );
        factuals.processes.insert(3, method(3, vec![], 7, 1.0));
        factuals.processes.insert(4, method(4, vec![input(1, 1.0, false)], 6, 1.0));
        factuals.processes.insert(5, method(5, vec![input(1, 1.0, false)], 9, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 2.2);
        near(market.stored_amv(1).unwrap(), 0.5);
        near(market.stored_amv(8).unwrap(), 1.0 / 3.0);
        assert!(market.stored_amv(6).is_none());
        assert!(market.stored_amv(7).is_none());
        assert!(market.stored_amv(9).is_none());
    }

    #[test]
    fn a_price_holds_while_sought_sits_between_the_fall_floor_and_all_offered() {
        // Each good is offered 10, of which 6 are soft, so 4 are hard. The
        // fall floor is the hard units plus half the soft units, 7. Good 2
        // sold 8: above that floor and below all 10, so it holds. Good 3
        // sold 6, under the floor, and falls against 7, a seventh of the
        // gain. Good 4 sold 2 and falls the full 5%. Good 5 was sought 12
        // against all 10 and rises a sixth of the gain. Good 6 did not
        // trade and is sought 3, under the floor, so it falls by the unsold
        // fall times four sevenths. Good 7 did not trade and is sought 8,
        // above the floor, so it holds.
        let mut market = Market::new(1);
        for good in 2..=7 {
            market.set_amv(good, 1.0);
        }
        let row = |sought, volume| crate::game::market::MarketGood { sought, offered: 10.0, soft_offered: 6.0, volume, ..crate::game::market::MarketGood::new() };
        market.goods.insert(2, row(8.0, 8.0));
        market.goods.insert(3, row(6.0, 6.0));
        market.goods.insert(4, row(2.0, 2.0));
        market.goods.insert(5, row(12.0, 10.0));
        market.goods.insert(6, row(3.0, 0.0));
        market.goods.insert(7, row(8.0, 0.0));
        market.move_prices(&flat());
        near(market.stored_amv(2).unwrap(), 1.0);
        near(market.stored_amv(3).unwrap(), 1.0 - 0.10 * (1.0 / 7.0));
        near(market.stored_amv(4).unwrap(), 0.95);
        near(market.stored_amv(5).unwrap(), 1.0 + 0.10 * (2.0 / 12.0));
        near(market.stored_amv(6).unwrap(), 1.0 - 0.0125 * (4.0 / 7.0));
        near(market.stored_amv(7).unwrap(), 1.0);
    }

    #[test]
    fn a_zero_soft_fall_share_holds_until_sought_is_under_the_hard_offers() {
        // Offered 10, soft 6, hard 4. With soft_fall_share 0 the floor is
        // the hard units, so a sale of 6 holds. With the default share the
        // floor is 7 and the same sale falls against 7.
        let row = || crate::game::market::MarketGood { sought: 6.0, offered: 10.0, soft_offered: 6.0, volume: 6.0, ..crate::game::market::MarketGood::new() };
        let mut closed = Market::new(1);
        closed.set_amv(2, 1.0);
        closed.goods.insert(2, row());
        let mut factuals = flat();
        factuals.config.market.soft_fall_share = 0.0;
        closed.move_prices(&factuals);
        near(closed.stored_amv(2).unwrap(), 1.0);
        let mut open = Market::new(1);
        open.set_amv(2, 1.0);
        open.goods.insert(2, row());
        open.move_prices(&flat());
        near(open.stored_amv(2).unwrap(), 1.0 - 0.10 * (1.0 / 7.0));
    }

    #[test]
    fn a_modest_imbalance_moves_a_price_a_little_and_a_large_one_five_percent() {
        // A tenth more sought than offered moves 1%, a fifth 2%, and half
        // or more saturates at 5%, up and down alike.
        let mut market = Market::new(1);
        for good in 2..=6 {
            market.set_amv(good, 1.0);
        }
        let row = |sought, offered| crate::game::market::MarketGood { sought, offered, volume: 1.0, ..crate::game::market::MarketGood::new() };
        market.goods.insert(2, row(10.0, 9.0));
        market.goods.insert(3, row(10.0, 8.0));
        market.goods.insert(4, row(10.0, 5.0));
        market.goods.insert(5, row(100.0, 1.0));
        market.goods.insert(6, row(1.0, 100.0));
        market.move_prices(&flat());
        near(market.stored_amv(2).unwrap(), 1.01);
        near(market.stored_amv(3).unwrap(), 1.02);
        near(market.stored_amv(4).unwrap(), 1.05);
        near(market.stored_amv(5).unwrap(), 1.05);
        near(market.stored_amv(6).unwrap(), 0.95);
    }

    #[test]
    fn a_good_nobody_sold_rises_one_step_while_short() {
        // Good 2 costs 2 a unit and is short, so it takes one step, not the
        // cost. Good 4 is short and one step from its cap of 2.2. Good 6 is
        // short and already above its cap. Good 8 has no supply or demand and
        // holds.
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(2, 0.5);
        market.set_amv(4, 2.19);
        market.set_amv(6, 3.0);
        market.set_amv(8, 1.0);
        let short = crate::game::market::MarketGood { sought: 5.0, offered: 0.0, ..crate::game::market::MarketGood::new() };
        market.goods.insert(2, short.clone());
        market.goods.insert(4, short.clone());
        market.goods.insert(6, short);
        market.goods.insert(8, crate::game::market::MarketGood::new());
        let mut factuals = flat();
        factuals.config.market.cap_lift_step = 0.0;
        for (id, good) in [(1, 2), (2, 4), (3, 6)] {
            factuals.processes.insert(id, method(id, vec![input(1, 4.0, false)], good, 1.0));
        }
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 0.525);
        near(market.stored_amv(4).unwrap(), 2.2);
        assert_eq!(market.stored_amv(6).unwrap(), 3.0);
        assert_eq!(market.stored_amv(8).unwrap(), 1.0);
    }

    #[test]
    fn a_good_offered_and_not_sought_falls_by_the_unsold_fall() {
        // Good 2 is offered with no demand, so it falls the whole 1.25%.
        // Good 3 has a quarter of its supply sought, so it falls
        // three quarters of that. Good 4 is sought more than offered and
        // rises instead. Good 5 holds when the unsold fall is 0.
        let mut market = Market::new(1);
        for good in [2, 3, 4, 5] {
            market.set_amv(good, 1.0);
        }
        let row = |sought, offered| crate::game::market::MarketGood { sought, offered, ..crate::game::market::MarketGood::new() };
        market.goods.insert(2, row(0.0, 8.0));
        market.goods.insert(3, row(2.0, 8.0));
        market.goods.insert(4, row(8.0, 2.0));
        let mut factuals = flat();
        market.move_prices(&factuals);
        near(market.stored_amv(2).unwrap(), 0.9875);
        near(market.stored_amv(3).unwrap(), 1.0 - 0.0125 * 0.75);
        near(market.stored_amv(4).unwrap(), 1.05);

        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(5, row(0.0, 8.0));
        factuals.config.market.unsold_fall = 0.0;
        market.move_prices(&factuals);
        assert_eq!(market.stored_amv(5).unwrap(), 1.0);
    }

    #[test]
    fn the_cost_margin_sets_where_a_price_opens_and_stops() {
        // Good 2 has no trade, so it opens at cost times 1.5, which is 3.
        // Good 4 traded, so the cost cap is off and it takes the step.
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(4, 2.99);
        market.goods.insert(2, crate::game::market::MarketGood { sought: 5.0, ..crate::game::market::MarketGood::new() });
        market.goods.insert(
            4,
            crate::game::market::MarketGood { sought: 10.0, offered: 1.0, volume: 1.0, ..crate::game::market::MarketGood::new() },
        );
        let mut factuals = flat();
        factuals.config.market.cap_lift_step = 0.0;
        factuals.config.market.cost_margin = 0.5;
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        factuals.processes.insert(2, method(2, vec![input(1, 4.0, false)], 4, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 3.0);
        near(market.stored_amv(4).unwrap(), 2.99 * 1.05);
    }

    #[test]
    fn a_short_good_lifts_its_stop_and_a_met_good_lets_it_fall() {
        // Good 2 costs 2 a unit and buyers got none of the 10 they sought, so
        // its lift rises a whole step of 0.05 and its stop is 2 * 1.15 = 2.3.
        // Good 4 got 5 of 10, so its lift rises half a step from 1.0, and
        // good 7 was met, so its lift falls 0.1 from 0.3.
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(2, 2.29);
        market.set_amv(4, 2.0);
        market.set_amv(7, 2.0);
        market.goods.insert(2, crate::game::market::MarketGood { sought: 10.0, ..crate::game::market::MarketGood::new() });
        market.goods.insert(
            4,
            crate::game::market::MarketGood { sought: 10.0, offered: 5.0, volume: 5.0, cap_lift: 1.0, ..crate::game::market::MarketGood::new() },
        );
        market.goods.insert(
            7,
            crate::game::market::MarketGood { sought: 5.0, offered: 5.0, volume: 5.0, cap_lift: 0.3, ..crate::game::market::MarketGood::new() },
        );
        let mut factuals = flat();
        factuals.config.market.cap_lift_step = 0.05;
        factuals.config.market.cap_lift_fall = 0.1;
        factuals.config.market.cap_lift_max = 10.0;
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        factuals.processes.insert(2, method(2, vec![input(1, 4.0, false)], 4, 1.0));
        factuals.processes.insert(3, method(3, vec![input(1, 4.0, false)], 7, 1.0));
        market.move_prices(&factuals);

        near(market.goods[&2].cap_lift, 0.05);
        near(market.goods[&4].cap_lift, 1.025);
        near(market.goods[&7].cap_lift, 0.2);
        near(market.stored_amv(2).unwrap(), 2.3);
    }

    #[test]
    fn the_lift_stops_at_its_most() {
        let mut market = Market::new(1);
        market.set_amv(2, 1.0);
        market.goods.insert(2, crate::game::market::MarketGood { sought: 10.0, cap_lift: 0.99, ..crate::game::market::MarketGood::new() });
        let mut factuals = flat();
        factuals.config.market.cap_lift_max = 1.0;
        market.move_prices(&factuals);

        near(market.goods[&2].cap_lift, 1.0);
    }

    #[test]
    fn a_short_traded_good_stops_rising_at_its_dearest_cost() {
        // All four traded, so the cost cap is off. Each short good takes
        // the step. Good 7 has a surplus and falls.
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(2, 2.18);
        market.set_amv(4, 3.0);
        market.set_amv(6, 5.0);
        market.set_amv(7, 2.0);
        let short = crate::game::market::MarketGood { sought: 10.0, offered: 1.0, volume: 1.0, ..crate::game::market::MarketGood::new() };
        market.goods.insert(2, short.clone());
        market.goods.insert(4, short.clone());
        market.goods.insert(6, short);
        market.goods.insert(
            7,
            crate::game::market::MarketGood { sought: 1.0, offered: 10.0, volume: 1.0, ..crate::game::market::MarketGood::new() },
        );
        let mut factuals = flat();
        factuals.config.market.cap_lift_step = 0.0;
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        factuals.processes.insert(2, method(2, vec![input(1, 4.0, false)], 4, 1.0));
        factuals.processes.insert(3, method(3, vec![input(1, 4.0, false)], 7, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 2.18 * 1.05);
        near(market.stored_amv(4).unwrap(), 3.0 * 1.05);
        near(market.stored_amv(6).unwrap(), 5.25);
        near(market.stored_amv(7).unwrap(), 1.9);
    }

    #[test]
    fn a_written_price_stays_at_least_a_thousandth() {
        let mut market = Market::new(1);
        // Good 2 sits under both its method and the floor. Good 5 has no method.
        // Good 3 traded and the surplus step would cross under the floor.
        market.set_amv(2, 0.0001);
        market.set_amv(3, 0.001);
        market.set_amv(5, 0.0004);
        market.goods.insert(2, crate::game::market::MarketGood::new());
        market.goods.insert(
            3,
            crate::game::market::MarketGood {
                sought: 0.0,
                offered: 10.0,
                volume: 1.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.goods.insert(5, crate::game::market::MarketGood::new());
        let mut factuals = flat();
        // 0.0002 of an unpriced input makes one unit. With the margin that is 0.00022.
        factuals.processes.insert(1, method(1, vec![input(9, 0.0002, false)], 2, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 0.001);
        near(market.stored_amv(3).unwrap(), 0.001);
        near(market.stored_amv(5).unwrap(), 0.001);
    }

    #[test]
    fn supply_or_demand_opens_a_price() {
        let mut market = Market::new(1);
        // Good 8 already costs 10. Good 2 is demanded with no value. Good 6 is
        // offered and costs less than 1. Good 7 is demanded and no method
        // charges. Good 4 has neither. Time is demanded and stays unpriced.
        market.set_amv(8, 10.0);
        market.goods.insert(
            2,
            crate::game::market::MarketGood {
                sought: 3.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.goods.insert(
            6,
            crate::game::market::MarketGood {
                offered: 2.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.goods.insert(
            7,
            crate::game::market::MarketGood {
                sought: 1.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.goods.insert(4, crate::game::market::MarketGood::new());
        market.goods.insert(
            0,
            crate::game::market::MarketGood {
                sought: 5.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.goods.insert(
            8,
            crate::game::market::MarketGood {
                sought: 4.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        let mut factuals = flat();
        // 4 of good 1 at the missing value of 1 is a unit cost of 4.
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        // Half a unit of an unpriced input is a unit cost of 0.5.
        factuals.processes.insert(2, method(2, vec![input(9, 0.5, false)], 6, 1.0));
        factuals.processes.insert(3, method(3, vec![input(1, 2.0, false)], 8, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 4.4);
        near(market.stored_amv(6).unwrap(), 0.55);
        near(market.stored_amv(7).unwrap(), 1.0);
        assert_eq!(market.stored_amv(8).unwrap(), 10.0);
        assert!(market.stored_amv(4).is_none());
        assert!(market.stored_amv(0).is_none());

        // An offered good nobody bought then falls by the unsold step.
        market.move_prices(&factuals);
        near(market.stored_amv(6).unwrap(), 0.55 * 0.9875);
    }

    #[test]
    fn anchoring_counts_prices_in_the_principal() {
        // Gold takes 5 time and opens at 5.5. A coin takes 8 time and a
        // gold, 13.5, and is worth 14.85 time. So time is 1/14.85 coin.
        use crate::game::good::TIME;
        let mut factuals = flat();
        factuals.processes.insert(1, method(1, vec![input(TIME, 5.0, false)], 4, 1.0));
        factuals.processes.insert(
            2,
            method(2, vec![input(TIME, 8.0, false), input(4, 1.0, false)], 45, 1.0),
        );
        let mut market = Market::new(1);
        market.currencies.push(45);
        market.set_amv(7, 2.97);
        market.anchor_prices(&factuals);
        near(market.time_price, 1.0 / 14.85);
        near(market.price(45), 1.0);
        near(market.stored_amv(45).unwrap(), 1.0);
        near(market.price(TIME), 1.0 / 14.85);
        near(market.price(7), 0.2);
        near(market.price(9), 1.0 / 14.85);
        // A second call leaves the anchored prices alone.
        market.anchor_prices(&factuals);
        near(market.time_price, 1.0 / 14.85);
        near(market.price(7), 0.2);
    }

    #[test]
    fn a_principal_nothing_makes_leaves_time_at_one() {
        let mut market = Market::new(1);
        market.currencies.push(45);
        market.anchor_prices(&flat());
        near(market.time_price, 1.0);
        near(market.stored_amv(45).unwrap(), 1.0);
    }

    #[test]
    fn weight_the_core_move_and_turn_it_off_at_zero() {
        let mut market = Market::new(1);
        let row = crate::game::market::MarketGood { sought: 8.0, offered: 4.0, volume: 1.0, ..crate::game::market::MarketGood::new() };
        market.set_amv(5, 1.0);
        market.goods.insert(5, row.clone());
        market.move_prices(&flat());
        let full = market.price(5);
        assert!(full > 1.0);
        // Half the weight is half the move; 0 holds the price.
        let mut half = flat();
        half.config.market.core_weight = 0.5;
        market.set_amv(5, 1.0);
        market.move_prices(&half);
        near(market.price(5), 1.0 + (full - 1.0) * 0.5);
        let mut off = flat();
        off.config.market.core_weight = 0.0;
        market.set_amv(5, 1.0);
        market.move_prices(&off);
        near(market.price(5), 1.0);
        // The same on the way down.
        market.goods.insert(5, crate::game::market::MarketGood { sought: 2.0, offered: 8.0, volume: 1.0, ..crate::game::market::MarketGood::new() });
        market.set_amv(5, 1.0);
        market.move_prices(&off);
        near(market.price(5), 1.0);
    }

    #[test]
    fn the_principal_does_not_move() {
        let mut market = Market::new(1);
        market.currencies.push(45);
        market.set_amv(45, 1.0);
        market.goods.insert(
            45,
            crate::game::market::MarketGood {
                sought: 8.0,
                offered: 4.0,
                volume: 1.0,
                ..crate::game::market::MarketGood::new()
            },
        );
        market.move_prices(&flat());
        near(market.stored_amv(45).unwrap(), 1.0);
        near(market.price(45), 1.0);
    }
}

#[cfg(test)]
mod settle_deals_should {
    use std::collections::HashMap;

    use crate::game::market::Market;
    use crate::game::actor::Actor;
    use crate::game::deal::{BuyerOutcome, DealDay};
    use crate::game::factuals::Factuals;
    use crate::game::firm::Firm;
    use crate::game::pop::{Pop, SellOffer};

    const BREAD: usize = 5;
    const WHEAT: usize = 6;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn dealing() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.deal.enabled = true;
        // The steps are checked alone; the daily reversion has its own tests.
        factuals
    }

    /// A day in which `units` of `good` traded for `value` in all.
    fn traded(good: usize, units: f64, value: f64) -> DealDay {
        let mut day = DealDay::default();
        day.note_trade(good, units, value / units);
        day
    }

    /// Two pops and a firm with differentials on bread and wheat, at a price
    /// of 1 on a 0.001 grid.
    fn recentering() -> (Factuals, Market, Vec<Pop>, Vec<Firm>) {
        let mut factuals = dealing();
        factuals.config.market.price_tick = 0.001;
        // The whole premium, so the tests read the premium itself.
        factuals.config.deal.recenter_rate = 1.0;
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.set_amv(WHEAT, 1.0);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.bid.insert(BREAD, 0.02);
        pops[0].deal.ask.insert(BREAD, -0.03);
        pops[1].deal.bid.insert(BREAD, -0.2);
        pops[1].deal.ask.insert(WHEAT, 0.1);
        let mut firms = vec![Firm::new(1, "bakery".to_string())];
        firms[0].deal.bid.insert(BREAD, 0.4);
        firms[0].deal.ask.insert(BREAD, 0.0);
        (factuals, market, pops, firms)
    }

    #[test]
    fn recenter_the_core_price_without_moving_an_effective_price() {
        // 10 loaves cleared for 11: a premium of 10%. The price goes to 1.1,
        // and every differential falls so core * (1 + d) holds.
        let (factuals, mut market, mut pops, mut firms) = recentering();
        let before = [1.02, 0.97, 0.8, 1.4, 1.0];
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 11.0));
        near(market.price(BREAD), 1.1);
        let after = [
            pops[0].deal.bid[&BREAD],
            pops[0].deal.ask[&BREAD],
            pops[1].deal.bid[&BREAD],
            firms[0].deal.bid[&BREAD],
            firms[0].deal.ask[&BREAD],
        ];
        for (before, after) in before.iter().zip(after) {
            near(1.1 * (1.0 + after), *before);
        }
        near(market.goods[&BREAD].deal.premium, 0.1);
        near(market.goods[&BREAD].deal.recentered, 0.1);
        // A good that did not trade keeps its price and its differentials.
        near(market.price(WHEAT), 1.0);
        near(pops[1].deal.ask[&WHEAT], 0.1);
        // A premium under 0 recenters down the same way.
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 10.89));
        near(market.price(BREAD), 1.1 * 0.99);
        near(1.1 * 0.99 * (1.0 + pops[0].deal.bid[&BREAD]), 1.02);
    }

    #[test]
    fn recenter_by_the_rate_and_leave_the_effective_price_alone() {
        let (mut factuals, mut market, mut pops, mut firms) = recentering();
        factuals.config.deal.recenter_rate = 0.5;
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 11.0));
        near(market.price(BREAD), 1.05);
        near(1.05 * (1.0 + pops[0].deal.bid[&BREAD]), 1.02);
        near(market.goods[&BREAD].deal.recentered, 0.05);
    }

    #[test]
    fn leave_prices_alone_with_recentering_off_or_no_trade() {
        let (mut factuals, mut market, mut pops, mut firms) = recentering();
        factuals.config.deal.recenter_rate = 0.0;
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 11.0));
        near(market.price(BREAD), 1.0);
        near(pops[0].deal.bid[&BREAD], 0.02);
        near(firms[0].deal.bid[&BREAD], 0.4);
        // On, a day with no trade and one with no units do not recenter.
        factuals.config.deal.recenter_rate = 1.0;
        market.recenter(&factuals, &mut pops, &mut firms, &DealDay::default());
        let mut empty = DealDay::default();
        empty.traded_value.insert(BREAD, 5.0);
        market.recenter(&factuals, &mut pops, &mut firms, &empty);
        near(market.price(BREAD), 1.0);
        near(pops[0].deal.bid[&BREAD], 0.02);
        // A day that traded at the price has no shift either.
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 10.0));
        near(market.price(BREAD), 1.0);
        near(market.goods[&BREAD].deal.recentered, 0.0);
        // With the deal layer off nothing recenters.
        factuals.config.deal.enabled = false;
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 11.0));
        near(market.price(BREAD), 1.0);
    }

    #[test]
    fn recenter_to_the_nearest_tick_and_not_for_the_principal() {
        // A premium of 0.4% on a grid of 1% rounds back to the price, so no
        // differential moves; 0.6% rounds up to a whole tick, and the
        // differentials follow the tick, not the premium.
        let (mut factuals, mut market, mut pops, mut firms) = recentering();
        factuals.config.market.price_tick = 0.01;
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 10.04));
        near(market.price(BREAD), 1.0);
        near(pops[0].deal.bid[&BREAD], 0.02);
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 10.06));
        near(market.price(BREAD), 1.01);
        near(1.01 * (1.0 + pops[0].deal.bid[&BREAD]), 1.02);
        // The principal never recenters.
        market.currencies.push(45);
        market.set_amv(45, 1.0);
        market.recenter(&factuals, &mut pops, &mut firms, &traded(45, 10.0, 12.0));
        near(market.price(45), 1.0);
    }

    #[test]
    fn hold_every_differential_in_the_band_when_recentering() {
        // A firm bid at 0.4 against a fall of 20% would be 1.4 / 0.8 - 1 = 0.75.
        let (factuals, mut market, mut pops, mut firms) = recentering();
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 8.0));
        near(market.price(BREAD), 0.8);
        near(firms[0].deal.bid[&BREAD], 0.5);
        near(pops[1].deal.bid[&BREAD], 0.0);
        // However the days swing, no bid or ask goes past plus or minus the band.
        for day in 0..200 {
            let value = if day % 2 == 0 { 14.0 } else { 7.0 };
            market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, value * market.price(BREAD)));
            let books = pops.iter().map(|pop| &pop.deal).chain(firms.iter().map(|firm| &firm.deal));
            for book in books {
                for diff in book.bid.values().chain(book.ask.values()) {
                    assert!(diff.abs() <= 0.5 + 1e-12, "{diff}");
                }
            }
        }
    }

    #[test]
    fn raise_a_sold_out_ask_and_lower_a_turned_down_one() {
        // Pop 1 sold all five loaves; pop 2 has three of five left.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 0.95);
        market.deal_asks.insert((Actor::Pop(2), BREAD), 0.95);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        for pop in pops.iter_mut() {
            pop.deal.ask.insert(BREAD, -0.05);
        }
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 5.0), ((Actor::Pop(2), BREAD), 5.0)]);
        // Pop 2 was turned down once.
        let offers = vec![SellOffer { seller: Actor::Pop(2), good: BREAD, amount: 3.0 }];
        let mut day = DealDay::default();
        day.refused.insert((Actor::Pop(2), BREAD));
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        near(pops[0].deal.ask[&BREAD], -0.04);
        near(pops[1].deal.ask[&BREAD], -0.06);
    }

    #[test]
    fn hold_an_unsold_ask_no_buyer_turned_down() {
        // Two loaves posted and still there is unsold, not sold out.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 0.95);
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.ask.insert(BREAD, -0.05);
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 0.5)]);
        let offers = vec![SellOffer { seller: Actor::Pop(1), good: BREAD, amount: 0.5 }];
        // No buyer turned it down and bread did not trade: the ask holds.
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &DealDay::default());
        near(pops[0].deal.ask[&BREAD], -0.05);
        // Turned down by a buyer, it falls a step.
        let mut day = DealDay::default();
        day.refused.insert((Actor::Pop(1), BREAD));
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        near(pops[0].deal.ask[&BREAD], -0.06);
    }

    #[test]
    fn raise_an_unmet_bid_and_leave_a_filled_one_where_it_is() {
        let factuals = dealing();
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1), Pop::new(2), Pop::new(3)];
        for pop in pops.iter_mut() {
            pop.deal.bid.insert(BREAD, 0.05);
        }
        let mut day = DealDay::default();
        // Pop 1 was priced out with no gap on record: a step.
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { raise: true, ..Default::default() });
        // Pop 2 got all it wanted at fair meetings: it takes nothing back.
        day.outcomes.insert((Actor::Pop(2), BREAD), BuyerOutcome::default());
        // Pop 3 raised and was also overbid at another meeting: it only raises.
        day.outcomes.insert((Actor::Pop(3), BREAD), BuyerOutcome { raise: true, overbid: true, ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.06);
        near(pops[1].deal.bid[&BREAD], 0.05);
        near(pops[2].deal.bid[&BREAD], 0.06);
    }

    #[test]
    fn lower_the_bid_of_a_buyer_that_struck_a_meeting_far_under_it() {
        let mut factuals = dealing();
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.bid.insert(BREAD, 0.30);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { overbid: true, ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        // One small step, `deal.overbid_step`, not the most.
        near(pops[0].deal.bid[&BREAD], 0.29);
        factuals.config.deal.overbid_step = 0.02;
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.27);
        // A day with no outcome moves nothing, and no reversion is on by default.
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &DealDay::default());
        near(pops[0].deal.bid[&BREAD], 0.27);
    }

    #[test]
    fn raise_the_bid_of_a_buyer_that_found_no_seller_by_the_most() {
        let factuals = dealing();
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.bid.insert(BREAD, 0.0);
        pops[1].deal.bid.insert(BREAD, 0.0);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { no_seller: true, ..Default::default() });
        day.outcomes.insert((Actor::Pop(2), BREAD), BuyerOutcome { raise: true, gap: Some(0.02), ..Default::default() });
        // Pop 3 found no seller on one take, bought on another: no raise.
        pops.push(Pop::new(3));
        pops[2].deal.bid.insert(BREAD, 0.0);
        day.outcomes.insert((Actor::Pop(3), BREAD), BuyerOutcome { no_seller: true, bought: true, ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.075);
        near(pops[1].deal.bid[&BREAD], 0.03);
        near(pops[2].deal.bid[&BREAD], 0.0);
    }

    #[test]
    fn hold_a_step_at_the_hard_band() {
        // At 0.6, a tenth past the band of 0.5, a raise lands on the band
        // and a cut of a step lands on it too.
        let factuals = dealing();
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.bid.insert(BREAD, 0.6);
        pops[1].deal.bid.insert(BREAD, 0.6);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { raise: true, ..Default::default() });
        day.outcomes.insert((Actor::Pop(2), BREAD), BuyerOutcome { overbid: true, ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.5);
        near(pops[1].deal.bid[&BREAD], 0.5);
    }

    #[test]
    fn leave_a_filled_bid_and_raise_a_sold_out_ask_a_step() {
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(2), BREAD), 0.95);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.bid.insert(BREAD, 0.05);
        pops[1].deal.ask.insert(BREAD, -0.05);
        let posted = HashMap::from([((Actor::Pop(2), BREAD), 5.0)]);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome::default());
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.05);
        near(pops[1].deal.ask[&BREAD] + 0.05, factuals.config.deal.step);
    }

    #[test]
    fn size_a_refusal_by_the_gap_and_a_step_up_to_the_most() {
        // Pop 1 asks 1.04 over a market price of 1 and was refused by a bid
        // 4% under it: its ask falls the gap and a step, 5%. Pop 2's gap is
        // 1%: 2%. Pop 3's gap is 20%: the most, 7.5%. Buyer 4 was priced out
        // by a 3% gap and raises 4%; buyer 5 by a 9% gap and raises 7.5%.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        let mut pops = vec![Pop::new(1), Pop::new(2), Pop::new(3), Pop::new(4), Pop::new(5)];
        let mut posted = HashMap::new();
        let mut offers = Vec::new();
        let mut day = DealDay::default();
        for (id, gap) in [(1usize, 0.04), (2, 0.01), (3, 0.20)] {
            market.deal_asks.insert((Actor::Pop(id), BREAD), 1.0 + gap);
            pops[id - 1].deal.ask.insert(BREAD, gap);
            posted.insert((Actor::Pop(id), BREAD), 5.0);
            offers.push(SellOffer { seller: Actor::Pop(id), good: BREAD, amount: 5.0 });
            day.refused.insert((Actor::Pop(id), BREAD));
            day.note_refusal(Actor::Pop(10), Actor::Pop(id), BREAD, gap);
        }
        for (id, gap) in [(4usize, 0.03), (5, 0.09)] {
            pops[id - 1].deal.bid.insert(BREAD, 0.0);
            day.outcomes.insert((Actor::Pop(id), BREAD), BuyerOutcome { raise: true, gap: Some(gap), ..Default::default() });
        }
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        near(pops[0].deal.ask[&BREAD], 0.04 - 0.05);
        near(pops[1].deal.ask[&BREAD], 0.01 - 0.02);
        near(pops[2].deal.ask[&BREAD], 0.20 - 0.075);
        near(pops[3].deal.bid[&BREAD], 0.04);
        near(pops[4].deal.bid[&BREAD], 0.075);
    }

    #[test]
    fn leave_a_refused_pair_a_small_gap_apart_meeting_the_next_day() {
        // An ask of 1.03 turned down a bid of 1.00. The ask falls 4% and the
        // bid rises 4%: the bid clears the ask with room to spare.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 1.03);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.ask.insert(BREAD, 0.03);
        pops[1].deal.bid.insert(BREAD, 0.0);
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 5.0)]);
        let offers = vec![SellOffer { seller: Actor::Pop(1), good: BREAD, amount: 5.0 }];
        let mut day = DealDay::default();
        day.refused.insert((Actor::Pop(1), BREAD));
        day.note_refusal(Actor::Pop(2), Actor::Pop(1), BREAD, 0.03);
        day.outcomes.entry((Actor::Pop(2), BREAD)).or_default().raise = true;
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        let tick = 0.001;
        let ask = crate::game::deal::ask_price(1.0, pops[0].deal.ask[&BREAD], tick);
        let bid = crate::game::deal::bid_price(1.0, pops[1].deal.bid[&BREAD], 0.0, tick);
        assert!(bid > ask, "{bid} not over {ask}");
    }

    #[test]
    fn count_a_seller_with_no_step_left_as_sold_out_and_one_with_stock_as_unsold() {
        // A step of 1: pop 1 sold all 3, so its ask rises. Pop 2 posted 2
        // and sold none, so its ask holds.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 1.0);
        market.deal_asks.insert((Actor::Pop(2), BREAD), 1.0);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.ask.insert(BREAD, 0.0);
        pops[1].deal.ask.insert(BREAD, 0.0);
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 3.0), ((Actor::Pop(2), BREAD), 2.0)]);
        let offers = vec![SellOffer { seller: Actor::Pop(2), good: BREAD, amount: 2.0 }];
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &DealDay::default());
        near(pops[0].deal.ask[&BREAD], 0.01);
        near(pops[1].deal.ask[&BREAD], 0.0);
    }
}

#[cfg(test)]
mod ownership_should {
    use crate::game::market::{Market, OwnershipSubject};
    use crate::game::actor::Actor;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn a_new_market_has_no_owners() {
        let market = Market::new(1);
        let firm = OwnershipSubject::Firm(1);
        assert!(!market.is_owned(firm));
        near(market.issued_ownership(firm), 0.0);
        near(market.ownership_of(firm, Actor::Pop(30)), 0.0);
    }

    #[test]
    fn issuing_records_the_pop_and_a_second_grant_adds() {
        let mut market = Market::new(1);
        let firm = OwnershipSubject::Firm(1);
        market.issue_ownership(firm, 30, 0.25);
        market.issue_ownership(firm, 4, 0.5);
        market.issue_ownership(firm, 30, 0.25);
        assert!(market.is_owned(firm));
        near(market.ownership_of(firm, Actor::Pop(30)), 0.5);
        near(market.ownership_of(firm, Actor::Pop(4)), 0.5);
        near(market.ownership_of(firm, Actor::Firm(1)), 0.0);
        near(market.issued_ownership(firm), 1.0);
    }

    #[test]
    fn a_transfer_moves_the_part_and_another_firm_stays_separate() {
        let mut market = Market::new(1);
        let firm = OwnershipSubject::Firm(1);
        let other = OwnershipSubject::Firm(7);
        market.issue_ownership(firm, 30, 1.0);
        market.issue_ownership(other, 2, 1.0);
        market.transfer_ownership(firm, 30, 8, 0.25);
        near(market.ownership_of(firm, Actor::Pop(30)), 0.75);
        near(market.ownership_of(firm, Actor::Pop(8)), 0.25);
        near(market.issued_ownership(firm), 1.0);
        near(market.ownership_of(other, Actor::Pop(2)), 1.0);
        near(market.issued_ownership(other), 1.0);
        assert!(!market.is_owned(OwnershipSubject::Firm(8)));
    }
}

#[cfg(test)]
mod pay_should {
    use std::collections::{HashMap, HashSet};

    use crate::game::market::{Market, OwnershipSubject};
    use crate::game::actor::Actor;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow, ProductionLine};
    use crate::game::good::Good;
    use crate::game::pop::{Pop, SellOffer};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    const COIN: usize = 45;
    const TOOL: usize = 9;
    const GRAIN: usize = 1;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn held(firm: &Firm, good: usize) -> f64 {
        firm.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    fn purse(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    /// Pop `id` with one basic desire for `amount` of `good` a day.
    fn owner(id: usize, good: usize, amount: f64) -> Pop {
        let mut pop = Pop::new(id);
        pop.desires[0].push(Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(good, DesireTargetType::Consume, 1.0)],
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 1.0,
        });
        pop
    }

    /// A firm holding `coins` and `tools` that closed yesterday with `sold`
    /// sales, `inputs` of input cost, and a `wage` paid. Its starting
    /// capital is 0.
    fn stocked(coins: f64, tools: f64, sold: f64, inputs: f64, wage: f64) -> Firm {
        let mut firm = Firm::new(1, "agri".into());
        firm.starting_capital = Some(0.0);
        if coins > 0.0 {
            firm.property
                .insert(COIN, FirmPRow::new().with_quantity(coins));
        }
        if tools > 0.0 {
            firm.property
                .insert(TOOL, FirmPRow::new().with_quantity(tools));
        }
        firm.budget.sold_value = sold;
        firm.budget.input_cost = inputs;
        firm.budget.wage = wage;
        firm
    }

    /// Factuals with no cap on the owner wage and no excess dividend.
    fn uncapped() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_margin_days = 0;
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.0);
        factuals
    }

    /// Factuals with no excess dividend.
    fn no_excess() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.0);
        factuals
    }

    /// The coin is the principal, so it is worth 1.
    fn priced() -> Market {
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.set_amv(TOOL, 5.0);
        market.set_amv(GRAIN, 1.0);
        market
    }

    fn good(id: usize, decay_rate: f64) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 0.0,
            tags: HashSet::new(),
            categories: vec![],
        }
    }

    #[test]
    fn split_each_offer_into_what_the_seller_needs_and_the_rest() {
        // The firm holds 20 coins and its planned runs cost 25, so it needs
        // 5 of the 20 its tools and grain are worth: a quarter of each is
        // hard. A reserve kept before a dividend is not part of that need.
        // Half of grain rots by night, so of the rest half is hard too,
        // 6.25 of 10. Pop 30 has more coin than a day of basics, so only
        // its rotting half of grain is hard. Grain keeps two days, so its
        // soft stock ages over 2.5, and 1.25 days unsold make half the
        // rest hard, 3 of 4. Pop 31 holds 1 coin against a
        // day of 3, so it needs 2 of the 5 its tool is worth.
        let mut market = priced();
        let mut factuals = Factuals::new();
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        factuals.goods.insert(GRAIN, good(GRAIN, 0.5));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(GRAIN, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(TOOL, 1.0, false)),
        );
        let mut firm = stocked(20.0, 0.0, 0.0, 0.0, 0.0);
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(25.0),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        firm.reserve_target = 100.0;
        let mut rich = owner(30, GRAIN, 3.0);
        rich.receive_payment(COIN, 10.0);
        let mut poor = owner(31, GRAIN, 3.0);
        poor.receive_payment(COIN, 1.0);
        let offers = vec![
            SellOffer { seller: Actor::Firm(1), good: TOOL, amount: 2.0 },
            SellOffer { seller: Actor::Firm(1), good: GRAIN, amount: 10.0 },
            SellOffer { seller: Actor::Pop(30), good: GRAIN, amount: 4.0 },
            SellOffer { seller: Actor::Pop(31), good: TOOL, amount: 1.0 },
        ];
        market.soft_days.insert((Actor::Pop(30), GRAIN), 1.25);
        let hard = market.hard_offers(&factuals, &[rich, poor], &[firm], &offers);
        near(hard[0], 0.5);
        near(hard[1], 6.25);
        near(hard[2], 3.0);
        near(hard[3], 0.4);
    }

    #[test]
    fn count_the_days_an_offer_is_left_unsold() {
        // Pop 1 had units left and adds a day. Pop 2 sold out and starts
        // over. Pop 3 posted nothing today and is dropped.
        let mut market = priced();
        market.soft_days.insert((Actor::Pop(1), GRAIN), 2.0);
        market.soft_days.insert((Actor::Pop(2), GRAIN), 4.0);
        market.soft_days.insert((Actor::Pop(3), GRAIN), 5.0);
        let posted = HashMap::from([((Actor::Pop(1), GRAIN), 4.0), ((Actor::Pop(2), GRAIN), 3.0)]);
        let left = [
            SellOffer { seller: Actor::Pop(1), good: GRAIN, amount: 1.0 },
            SellOffer { seller: Actor::Pop(2), good: GRAIN, amount: 0.0 },
        ];
        let mut factuals = Factuals::new();
        factuals.config.market.soft_age_sale_weight = 0.0;
        market.age_soft_offers(&factuals, &posted, &left);
        assert_eq!(market.soft_days, HashMap::from([((Actor::Pop(1), GRAIN), 3.0)]));
    }

    #[test]
    fn a_partial_sale_slows_the_aging_clock() {
        // Pop 1 posted 4 and sold 3, so at the default weight of 1 the day
        // adds a quarter. Pop 2 sold nothing and adds a whole day. At a
        // weight of 0 the same sale adds a whole day, and at half it adds
        // five eighths.
        let mut market = priced();
        market.soft_days.insert((Actor::Pop(1), GRAIN), 2.0);
        let posted = HashMap::from([((Actor::Pop(1), GRAIN), 4.0), ((Actor::Pop(2), GRAIN), 3.0)]);
        let left = [
            SellOffer { seller: Actor::Pop(1), good: GRAIN, amount: 1.0 },
            SellOffer { seller: Actor::Pop(2), good: GRAIN, amount: 3.0 },
        ];
        let mut factuals = Factuals::new();
        market.age_soft_offers(&factuals, &posted, &left);
        near(market.soft_days[&(Actor::Pop(1), GRAIN)], 2.25);
        near(market.soft_days[&(Actor::Pop(2), GRAIN)], 1.0);
        factuals.config.market.soft_age_sale_weight = 0.5;
        market.soft_days.insert((Actor::Pop(1), GRAIN), 2.0);
        market.age_soft_offers(&factuals, &posted, &left);
        near(market.soft_days[&(Actor::Pop(1), GRAIN)], 2.625);
    }

    #[test]
    fn the_aging_period_follows_the_shelf_life_and_the_cover() {
        // At the reference hold of 10 days the period is the base 10. A
        // good that keeps two days ages over 2.5 (the 0.25 floor). A good that
        // never rots and has no sales to cover ages over 40 (the 4x cap). A
        // firm holding 20 days of sales of a durable good is held to 20 days
        // of cover: twice the base. Fast sales hold it to 5 days: half.
        let market = priced();
        let factuals = Factuals::new();
        near(market.soft_age_period(&factuals, 0.1, 100.0, None), 10.0);
        near(market.soft_age_period(&factuals, 0.5, 100.0, None), 2.5);
        near(market.soft_age_period(&factuals, 0.0, 100.0, None), 40.0);
        near(market.soft_age_period(&factuals, 0.0, 100.0, Some(5.0)), 20.0);
        near(market.soft_age_period(&factuals, 0.0, 25.0, Some(5.0)), 5.0);
        // Rot caps the hold under the cover: 1/0.1 = 10 days, not 20.
        near(market.soft_age_period(&factuals, 0.1, 100.0, Some(5.0)), 10.0);
    }

    /// A firm making grain that never rots, holding `stock` of it.
    fn grain_holder(stock: f64, sold_avg: Option<f64>, runs: f64, coin: f64) -> (Market, Factuals, Firm) {
        let market = priced();
        let mut factuals = Factuals::new();
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        factuals.goods.insert(GRAIN, good(GRAIN, 0.0));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(TOOL, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(GRAIN, 1.0, false)),
        );
        let mut firm = stocked(coin, 0.0, 0.0, 0.0, 0.0);
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(runs),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        firm.property.insert(GRAIN, FirmPRow { sold_avg, ..FirmPRow::new().with_quantity(stock) });
        (market, factuals, firm)
    }

    #[test]
    fn a_firm_needs_coin_over_the_value_of_all_its_stock() {
        // The firm posts 10 grain at 1 and holds 40. Its 5 runs need 5
        // tools at 5 against no coin, a need of 25. Over the 40 held that
        // is 0.625, so 6.25 of the 10 posted are hard. Over the posting
        // alone the share would be 1 and all 10 hard.
        let (market, factuals, firm) = grain_holder(40.0, None, 5.0, 0.0);
        let offers = vec![SellOffer { seller: Actor::Firm(1), good: GRAIN, amount: 10.0 }];
        let hard = market.hard_offers(&factuals, &[], &[firm], &offers);
        near(hard[0], 6.25);
    }

    #[test]
    fn a_stock_buffer_of_sales_is_never_hard() {
        // Sales of 5 a day over the 4 buffer days keep 20 of 40 units off
        // the hard side, half of each posted offer. The need alone makes all
        // 10 hard, so the buffer holds it to 5. A good that rots by night
        // keeps no buffer.
        let (market, mut factuals, firm) = grain_holder(40.0, Some(5.0), 50.0, 0.0);
        let offers = vec![SellOffer { seller: Actor::Firm(1), good: GRAIN, amount: 10.0 }];
        let hard = market.hard_offers(&factuals, &[], &[firm.clone()], &offers);
        near(hard[0], 5.0);
        // Aged soft stock is held to the same limit.
        let mut aged = market.clone();
        aged.soft_days.insert((Actor::Firm(1), GRAIN), 100.0);
        near(aged.hard_offers(&factuals, &[], &[firm.clone()], &offers)[0], 5.0);
        factuals.goods.insert(GRAIN, good(GRAIN, 1.0));
        near(market.hard_offers(&factuals, &[], &[firm], &offers)[0], 10.0);
    }

    #[test]
    fn one_owner_is_paid_the_wage_and_a_tenth_of_the_profit() {
        // Three grain a day at 1 is a basic day of 3, so the wage is 9.
        // Yesterday sold 30, spent 10 on inputs, and paid a wage of 6, so
        // the profit is 14 and the dividend 1.4, so 10.4 coins leave.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&no_excess(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 89.6);
        near(held(&firms[0], TOOL), 10.0);
        near(purse(&pops[0], COIN), 10.4);
        near(firms[0].budget.wage, 9.0);
        near(firms[0].budget.dividend, 1.4);
        near(firms[0].budget.sold_value, 0.0);
        near(pops[0].records.owner_pay, 10.4);
        let row = pops[0].property.get(&COIN).unwrap();
        near(row.produced, 0.0);
        near(row.fresh, 0.0);
        let firm_row = firms[0].property.get(&COIN).unwrap();
        near(firm_row.consumed, 0.0);
        near(firm_row.spent, 0.0);
    }

    /// A mill whose `runs` a day spend one grain each and use `tools` of
    /// capital each, holding 300 coins and `held` tools, owned by pop 30.
    fn mill(runs: f64, tools: f64, held: f64) -> (Firm, Factuals) {
        let mut factuals = Factuals::new();
        // These buffers are checked draining half the excess a day, with no profit cap and no cost floor.
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.5);
        factuals.config.firm.reserve_floor_days = 0.0;
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        let mut process = Process::new(1, "mill", 0).with_output(ProcessOutput::new(GRAIN, 2.0, false));
        if tools > 0.0 {
            process = process.with_input(ProcessInput::new(TOOL, tools, false, InputType::Capital, false));
        } else {
            process = process.with_input(ProcessInput::new(GRAIN, 1.0, false, InputType::Destroyed, false));
        }
        factuals.processes.insert(1, process);
        let mut firm = stocked(300.0, held, 0.0, 0.0, 0.0);
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(runs),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        (firm, factuals)
    }

    #[test]
    fn size_the_buffer_from_the_firm_s_own_paid_prices() {
        // Five runs a day spend five grain. At the market price of 1 that is
        // 5 a day, and 10 days of it a buffer of 50, so half of the 250 above
        // it, 125, is paid. A spike in grain's recent market price does not
        // move it. A firm that paid 2 a grain has a buffer of 100 and pays
        // half of 200. One that bids 3 for grain holds back 150.
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() <= 0.002, "{actual} != {expected}");
        let paid = |market: &Market, firm: Firm, factuals: &Factuals| {
            let mut pops = [owner(30, GRAIN, 3.0)];
            let mut firms = [firm];
            market.pay_owners(factuals, &mut pops, &mut firms);
            firms[0].budget.dividend
        };
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let (firm, mut factuals) = mill(5.0, 0.0, 0.0);
        // Half the coin open to the buffer, so the cap stays out of the way.
        factuals.config.firm.reserve_coin_share = 0.5;
        close(paid(&market, firm.clone(), &factuals), 125.0);
        market.goods.insert(GRAIN, crate::game::market::MarketGood { recent_price: 4.0, ..crate::game::market::MarketGood::new() });
        close(paid(&market, firm.clone(), &factuals), 125.0);
        let mut firm = firm;
        firm.deal.paid_price.insert(GRAIN, 2.0);
        close(paid(&market, firm.clone(), &factuals), 100.0);
        firm.deal.bid_abs.insert(GRAIN, 3.0);
        close(paid(&market, firm, &factuals), 75.0);
    }

    #[test]
    fn hold_back_the_coin_for_the_capital_the_runs_lack() {
        // Five runs need a tool each and the firm holds two, so it keeps the
        // three it lacks at 5 each, 15. A run wears 0.05 of a tool's 5 at the
        // least wear of 0.01, so 10 days of five runs add 2.5. Half of the
        // 282.5 left of 300 is paid.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let (firm, factuals) = mill(5.0, 1.0, 2.0);
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut firms = [firm];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() <= 0.002, "{actual} != {expected}");
        close(firms[0].reserve_target, 17.5);
        close(firms[0].budget.dividend, 141.25);
    }

    #[test]
    fn floor_a_capped_buffer_at_days_of_the_realized_cost() {
        // The buffer of 1000 is capped at 150, but the firm spent 20 a day,
        // and 10 days of that, 200, is the floor. Half of the 100 above it
        // is paid.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let (mut firm, mut factuals) = mill(100.0, 0.0, 0.0);
        factuals.config.firm.reserve_floor_days = 10.0;
        firm.budget.input_cost = 20.0;
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut firms = [firm];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].reserve_target, 200.0);
        near(firms[0].budget.dividend, 50.0);
    }

    #[test]
    fn pay_the_larger_of_the_margin_and_the_excess_share_by_default() {
        // Yesterday's input cost of 2 makes a buffer of 20, the floor the
        // same, so 80 coins are excess. The purse is 5 times what it keeps,
        // on its first day over: a share of 0.02 + 0.05 * 4 + 0.01, 0.23,
        // pays 18.4, more than a margin of 5 or none. A margin of 50 pays 50.
        let paid = |sold: f64| {
            let mut market = priced();
            market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
            let mut firms = [stocked(100.0, 0.0, sold, 2.0, 0.0)];
            let mut pops = [owner(30, GRAIN, 3.0)];
            let mut factuals = Factuals::new();
            factuals.config.firm.owner_wage_basic_days = 0.0;
            factuals.config.firm.owner_profit_share = 0.0;
            market.pay_owners(&factuals, &mut pops, &mut firms);
            near(firms[0].reserve_target, 20.0);
            assert_eq!(firms[0].days_over, 1);
            firms[0].budget.dividend
        };
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() <= 0.002, "{actual} != {expected}");
        close(paid(7.0), 18.4);
        close(paid(0.0), 18.4);
        close(paid(52.0), 50.0);
    }

    #[test]
    fn hold_the_wanted_buffer_to_the_cap_then_lift_it_to_the_floor() {
        use crate::game::market::{buffer_reserve, excess_payout};
        near(buffer_reserve(50.0, 150.0, 20.0), 50.0);
        near(buffer_reserve(1000.0, 150.0, 20.0), 150.0);
        near(buffer_reserve(1000.0, 150.0, 200.0), 200.0);
        near(buffer_reserve(-5.0, 150.0, 0.0), 0.0);
        // A margin of 5 at 1x caps 80 of excess at 5, and 2x at 10.
        near(excess_payout(100.0, 20.0, Some(5.0), 1.0, 0.01, 0.0), 5.0);
        near(excess_payout(100.0, 20.0, Some(5.0), 2.0, 0.01, 0.0), 10.0);
        // The cap never pays more than the excess.
        near(excess_payout(30.0, 20.0, Some(50.0), 1.0, 0.01, 0.0), 10.0);
        near(excess_payout(10.0, 20.0, Some(5.0), 1.0, 0.01, 0.0), 0.0);
        // No margin, or one under 0, drains only the share, and a hoard
        // drains faster than a small margin pays.
        near(excess_payout(100.0, 20.0, Some(-3.0), 1.0, 0.01, 0.0), 0.8);
        near(excess_payout(100.0, 20.0, None, 1.0, 0.01, 0.0), 0.8);
        near(excess_payout(10_020.0, 20.0, Some(5.0), 1.0, 0.01, 0.0), 100.0);
        // A share over 1 is held to the whole excess.
        near(excess_payout(100.0, 20.0, None, 0.0, 2.0, 0.0), 80.0);
        // A firm that has been paying 6 a day keeps paying it on a slow day,
        // never more than the excess.
        near(excess_payout(100.0, 20.0, None, 1.0, 0.01, 6.0), 6.0);
        near(excess_payout(23.0, 20.0, None, 1.0, 0.01, 6.0), 3.0);
    }

    #[test]
    fn raise_the_excess_share_with_the_purse_ratio_and_the_days_over() {
        use crate::game::market::excess_share;
        let config = crate::game::config::FirmConfig::default();
        // Just at what it keeps, the base.
        near(excess_share(1.0, 0, &config), 0.02);
        // Twice what it keeps adds 0.05, and ten days over 0.1 more.
        near(excess_share(2.0, 0, &config), 0.07);
        near(excess_share(2.0, 10, &config), 0.17);
        // Days past the most count no more.
        near(excess_share(2.0, 30, &config), excess_share(2.0, 90, &config));
        // Never under the base or over the most.
        near(excess_share(0.5, 0, &config), 0.02);
        near(excess_share(50.0, 30, &config), 0.5);
        near(excess_share(f64::INFINITY, 0, &config), 0.5);
    }

    #[test]
    fn count_the_days_over_and_smooth_the_dividend() {
        // 100 coins over a buffer of 20 is a day over; a purse at what it
        // keeps sets the count back to 0. Each day's dividends are kept.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.config.firm.owner_profit_share = 0.0;
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        assert_eq!(firms[0].days_over, 1);
        assert_eq!(firms[0].dividends.len(), 1);
        let first = firms[0].dividends[0];
        assert!(first > 0.0);
        firms[0].days_over = 5;
        firms[0].property.get_mut(&COIN).unwrap().quantity = 10.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        assert_eq!(firms[0].days_over, 0);
        assert_eq!(firms[0].dividends.len(), 2);
        near(firms[0].average_dividend(), firms[0].dividends.iter().sum::<f64>() / 2.0);
    }

    #[test]
    fn hold_each_buffer_to_its_share_of_the_coin() {
        // A hundred runs a day make a buffer of 1000, more than the 300 coins
        // on the market. A quarter of the coin is the cap, 75, so half of the
        // 225 above it is paid. With a second firm holding 300 coins the
        // cap is a quarter of 600 over two firms, 75 again.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let (firm, factuals) = mill(100.0, 0.0, 0.0);
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut firms = [firm.clone()];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].reserve_target, 75.0);
        near(firms[0].budget.dividend, 112.5);
        let mut other = stocked(300.0, 0.0, 0.0, 0.0, 0.0);
        other.id = 2;
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut firms = [firm, other];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].reserve_target, 75.0);
    }

    #[test]
    fn budget_at_the_higher_of_the_price_and_its_recent_value() {
        let mut market = priced();
        near(market.reference_price(GRAIN), 1.0);
        market.goods.insert(GRAIN, crate::game::market::MarketGood { recent_price: 4.0, ..crate::game::market::MarketGood::new() });
        near(market.reference_price(GRAIN), 4.0);
        market.goods.insert(GRAIN, crate::game::market::MarketGood { recent_price: 0.5, ..crate::game::market::MarketGood::new() });
        near(market.reference_price(GRAIN), 1.0);
        // The principal currency is always worth 1.
        market.goods.insert(COIN, crate::game::market::MarketGood { recent_price: 9.0, ..crate::game::market::MarketGood::new() });
        near(market.reference_price(COIN), 1.0);
    }

    #[test]
    fn pay_most_of_the_coin_above_the_buffer_as_a_dividend() {
        // With no owner wage, yesterday's input cost of 2 is the running
        // cost, and 10 days of it is a buffer of 20. There is no profit, so
        // of the 100 coins, the 80 above the buffer pay half, 40.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = Factuals::new();
        // The pay this test checks drains half the excess a day, with no profit cap and no cost floor.
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.5);
        factuals.config.firm.reserve_floor_days = 0.0;
        factuals.config.firm.owner_wage_basic_days = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 0.0);
        near(firms[0].budget.dividend, 40.0);
        near(held(&firms[0], COIN), 60.0);
        near(purse(&pops[0], COIN), 40.0);
        assert_eq!(firms[0].costs, vec![2.0]);
    }

    #[test]
    fn keep_a_goal_fund_out_of_the_excess_dividend() {
        // The buffer is 20 as above, and 20 is set aside for the firm's
        // goal, so half of the 60 left above both, 30, is paid.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].plan.fund = 20.0;
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = Factuals::new();
        // The pay this test checks drains half the excess a day, with no profit cap and no cost floor.
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.5);
        factuals.config.firm.reserve_floor_days = 0.0;
        factuals.config.firm.owner_wage_basic_days = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 30.0);
        near(held(&firms[0], COIN), 70.0);
    }

    #[test]
    fn keep_coin_under_the_buffer_and_split_the_excess_by_share() {
        // Costs of 4 a day make a buffer of 40, so half of the 60 above it,
        // 30, goes out: 70% to pop 30, 30% to pop 31. A share of 0 pays no
        // excess.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 0.7);
        market.issue_ownership(OwnershipSubject::Firm(1), 31, 0.3);
        let mut firms = [stocked(100.0, 0.0, 0.0, 4.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0), owner(31, GRAIN, 3.0)];
        let mut factuals = Factuals::new();
        // Half the coin open to the buffer, so the cap stays out of the way.
        factuals.config.firm.reserve_coin_share = 0.5;
        // The pay this test checks drains half the excess a day, with no profit cap and no cost floor.
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.5);
        factuals.config.firm.reserve_floor_days = 0.0;
        factuals.config.firm.owner_wage_basic_days = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        // Each payment rounds to the currency step.
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() <= 0.002, "{actual} != {expected}");
        close(firms[0].budget.dividend, 30.0);
        close(pops[0].records.owner_pay, 0.7 * 30.0);
        close(pops[1].records.owner_pay, 0.3 * 30.0);
        let mut firms = [stocked(100.0, 0.0, 0.0, 4.0, 0.0)];
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.0);
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 0.0);
    }

    #[test]
    fn pay_the_profit_dividend_only_after_a_positive_recent_margin() {
        // Yesterday sold 30 on inputs of 10 and a wage of 6, a profit of 14.
        // With its margin of 20, the recent margins still average a loss, so
        // no tenth of it is paid. The excess is off until the last case.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.0);
        let mut firms = [stocked(100.0, 0.0, 30.0, 10.0, 6.0)];
        firms[0].margins = vec![-40.0, -10.0];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 0.0);
        // With a positive average the tenth is paid.
        let mut firms = [stocked(100.0, 0.0, 30.0, 10.0, 6.0)];
        firms[0].margins = vec![-10.0, 10.0];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 1.4);
        // A losing margin still pays the excess.
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.5);
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].margins = vec![-40.0];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 30.0);
    }

    #[test]
    fn release_starting_capital_to_the_excess_over_the_hold() {
        // The firm runs on 2 a day, a buffer of 20, with a 2-day hold. All
        // 50 of its starting capital is held on the first day, so half of
        // the 30 left of its 100 coins is paid. Half the capital is held on
        // the second day, so half of the 40 left of 85 is paid. On the third
        // day none is held, and half of the 45 above the buffer is paid.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        // The pay this test checks drains half the excess a day, with no profit cap and no cost floor.
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.5);
        factuals.config.firm.reserve_floor_days = 0.0;
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.config.firm.owner_profit_share = 0.0;
        factuals.config.firm.found_hold_days = 2;
        // The held capital pays its excess share in full here.
        factuals.config.firm.found_hold_excess_share = 1.0;
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].starting_capital = Some(50.0);
        firms[0].held_days = 2;
        let mut pops = [owner(30, GRAIN, 3.0)];
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() <= 0.002, "{actual} != {expected}");
        market.pay_owners(&factuals, &mut pops, &mut firms);
        close(firms[0].budget.dividend, 15.0);
        firms[0].budget.input_cost = 2.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        close(firms[0].budget.dividend, 20.0);
        assert_eq!(firms[0].held_days, 0);
        firms[0].budget.input_cost = 2.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        close(firms[0].budget.dividend, 22.5);
    }

    #[test]
    fn pay_no_excess_share_while_the_starting_capital_is_held_but_still_the_margin_dividend() {
        // The same firm as above, 50 held on day one, 30 over what it keeps.
        // At a hold share of 0 it pays no share of that excess while held;
        // a margin of 5 at a multiple of 2 still pays 10, and the share pays
        // in full on the day nothing is held.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.5);
        factuals.config.firm.reserve_floor_days = 0.0;
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.config.firm.owner_profit_share = 0.0;
        factuals.config.firm.found_hold_days = 2;
        assert_eq!(factuals.config.firm.found_hold_excess_share, 0.0);
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() <= 0.002, "{actual} != {expected}");
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].starting_capital = Some(50.0);
        firms[0].held_days = 2;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        close(firms[0].budget.dividend, 0.0);
        // A recent margin still pays its multiple while the capital is held.
        factuals.config.firm.excess_profit_multiple = 2.0;
        let mut firms = [stocked(100.0, 0.0, 7.0, 2.0, 0.0)];
        firms[0].starting_capital = Some(50.0);
        firms[0].held_days = 2;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        close(firms[0].budget.dividend, 10.0);
        // A half share pays half as much of the share.
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.found_hold_excess_share = 0.5;
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].starting_capital = Some(50.0);
        firms[0].held_days = 2;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        close(firms[0].budget.dividend, 7.5);
        // Nothing held, the full share pays.
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].starting_capital = Some(50.0);
        firms[0].held_days = 0;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        assert!(firms[0].budget.dividend > 15.0);
    }

    #[test]
    fn take_a_firm_s_first_day_tender_as_its_starting_capital() {
        // A firm with no starting capital takes its 100 coins as one and
        // starts the 30-day hold, so nothing is paid as excess.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.config.firm.owner_profit_share = 0.0;
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].starting_capital = None;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        assert_eq!(firms[0].starting_capital, Some(100.0));
        assert_eq!(firms[0].held_days, 29);
        near(firms[0].budget.dividend, 0.0);
    }

    #[test]
    fn keep_a_buffer_of_the_full_owner_wage_with_no_cost_recorded() {
        // No cost is recorded, so the running cost is the owner's wage of 9
        // before the cap, a buffer of 90. With the whole of the coin open to
        // the buffer, half of the 1 left over it after the wage is paid.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 0.0, 0.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = Factuals::new();
        // The pay this test checks drains half the excess a day, with no profit cap and no cost floor.
        factuals.config.firm.excess_profit_multiple = 0.0;
        factuals.config.firm.fix_excess_share(0.5);
        factuals.config.firm.reserve_floor_days = 0.0;
        factuals.config.firm.owner_wage_margin_days = 0;
        factuals.config.firm.dividend_cost_days = 0;
        factuals.config.firm.reserve_coin_share = 1.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 9.0);
        near(firms[0].budget.dividend, 0.5);
        near(held(&firms[0], COIN), 90.5);
    }

    #[test]
    fn pay_no_wage_from_a_firm_that_starves_or_finished_no_run_for_a_week() {
        let config = crate::game::config::FirmConfig::default();
        let mut firm = stocked(100.0, 0.0, 0.0, 0.0, 0.0);
        firm.margins = vec![10.0; 30];
        near(firm.wage_cap(&config).unwrap(), 5.0);
        // A short week of losses holds the cap to the lower average.
        firm.margins.extend([0.0; 7]);
        firm.margins.drain(..7);
        near(firm.wage_cap(&config).unwrap(), 0.0);
        firm.margins = vec![10.0; 30];
        firm.starve_days = 1;
        near(firm.wage_cap(&config).unwrap(), 0.0);
        firm.starve_days = 0;
        firm.idle_run_days = 7;
        near(firm.wage_cap(&config).unwrap(), 0.0);
        firm.idle_run_days = 6;
        near(firm.wage_cap(&config).unwrap(), 5.0);
        // No margins kept sets no cap.
        firm.margins.clear();
        assert!(firm.wage_cap(&config).is_none());
    }

    #[test]
    fn cap_the_wage_at_the_average_margin() {
        // The wage would be 9, but the firm cleared 4 then 2 over inputs. The
        // cap is half the lower of the short and the long average margin: 2
        // on the first day, and half of 3 on the second.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 6.0, 2.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = no_excess();
        factuals.config.firm.owner_profit_share = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 2.0);
        firms[0].budget.sold_value = 3.0;
        firms[0].budget.input_cost = 1.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 1.5);
        assert_eq!(firms[0].margins, vec![4.0, 2.0]);
        near(purse(&pops[0], COIN), 3.5);
    }

    #[test]
    fn pay_no_wage_after_a_loss_and_keep_only_the_window() {
        // A one-day window keeps only the last margin. A day that sold
        // less than its inputs caps the wage at 0.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 20.0, 0.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = no_excess();
        factuals.config.firm.owner_wage_margin_days = 1;
        factuals.config.firm.owner_profit_share = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 9.0);
        firms[0].budget.input_cost = 5.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 0.0);
        assert_eq!(firms[0].margins, vec![-5.0]);
    }

    #[test]
    fn the_wage_scales_with_households() {
        // Two households need 6 grain a day, so the wage is 18.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 10.0, 0.0, 0.0, 0.0)];
        let mut pop = owner(30, GRAIN, 6.0);
        pop.demographics.household.count = 2.0;
        let mut pops = [pop];
        market.pay_owners(&uncapped(), &mut pops, &mut firms);
        near(firms[0].budget.wage, 18.0);
        near(firms[0].budget.dividend, 0.0);
        near(purse(&pops[0], COIN), 18.0);
    }

    #[test]
    fn a_firm_without_profit_pays_only_the_wage() {
        // Sales of 5 do not cover 10 of inputs, so there is no dividend.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 10.0, 5.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&uncapped(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 91.0);
        near(firms[0].budget.wage, 9.0);
        near(firms[0].budget.dividend, 0.0);
    }

    #[test]
    fn rot_cuts_the_profit_the_dividend_is_paid_from() {
        // Of the profit of 14, 4 rotted, so the dividend is a tenth of 10.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 10.0, 30.0, 10.0, 6.0)];
        firms[0].budget.rot_cost = 4.0;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&no_excess(), &mut pops, &mut firms);
        near(firms[0].budget.dividend, 1.0);
        near(firms[0].budget.rot_cost, 0.0);
    }

    #[test]
    fn book_rot_prices_every_lost_good_as_a_loss() {
        // Two tools at 5 and three grain at 1 rotted, a loss of 13. A firm
        // that sold 15 against 5 of inputs and a wage of 3 is then at a loss.
        let market = priced();
        let mut firm = stocked(0.0, 10.0, 15.0, 5.0, 3.0);
        assert!(firm.made_a_profit());
        firm.property.get_mut(&TOOL).unwrap().lost = 2.0;
        let mut grain = FirmPRow::new().with_quantity(1.0);
        grain.lost = 3.0;
        firm.property.insert(GRAIN, grain);
        firm.book_rot(Some(&market), &Factuals::new());
        near(firm.budget.rot_cost, 13.0);
        assert!(!firm.made_a_profit());
        firm.record_margin(30);
        near(firm.margins[0], -3.0);
    }

    #[test]
    fn two_owners_are_paid_their_fractions() {
        // Each needs 4 a day, so the wages are 3 and 9. The profit of 14
        // pays dividends of 0.35 and 1.05.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 4, 0.25);
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 0.75);
        let mut firms = [stocked(100.0, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(4, GRAIN, 4.0), owner(30, GRAIN, 4.0)];
        market.pay_owners(&no_excess(), &mut pops, &mut firms);
        near(purse(&pops[0], COIN), 3.35);
        near(purse(&pops[1], COIN), 10.05);
        near(held(&firms[0], COIN), 86.6);
        near(held(&firms[0], TOOL), 10.0);
    }

    #[test]
    fn a_short_pile_pays_the_wage_and_leaves_the_dividend() {
        // Half a coin is all of the purse, so it goes to the wage.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(0.5, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 0.0);
        near(held(&firms[0], TOOL), 10.0);
        near(purse(&pops[0], COIN), 0.5);
        near(firms[0].budget.wage, 0.5);
        near(firms[0].budget.dividend, 0.0);
    }

    #[test]
    fn a_firm_with_no_tender_pays_nothing() {
        let mut market = Market::new(1);
        market.set_amv(TOOL, 5.0);
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(0.0, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], TOOL), 10.0);
        assert!(pops[0].property.is_empty());
    }

    #[test]
    fn a_missing_owner_is_skipped() {
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 99, 1.0);
        let mut firms = [stocked(100.0, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 100.0);
        near(held(&firms[0], TOOL), 10.0);
        assert!(pops[0].property.is_empty());
    }

    #[test]
    fn the_least_durable_tender_is_spent_first() {
        // Grain decays faster, so the wage of 3 spends it before the coins.
        let mut factuals = uncapped();
        factuals.goods.insert(GRAIN, good(GRAIN, 0.05));
        factuals.goods.insert(COIN, good(COIN, 0.001));
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.currencies.push(GRAIN);
        market.set_amv(GRAIN, 1.0);
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firm = Firm::new(1, "agri".into());
        firm.property
            .insert(GRAIN, FirmPRow::new().with_quantity(0.5));
        firm.property
            .insert(COIN, FirmPRow::new().with_quantity(100.0));
        let mut firms = [firm];
        let mut pops = [owner(30, GRAIN, 1.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(held(&firms[0], GRAIN), 0.0);
        near(held(&firms[0], COIN), 97.5);
        near(purse(&pops[0], GRAIN), 0.5);
        near(purse(&pops[0], COIN), 2.5);
    }

    #[test]
    fn a_dead_firm_pays_nothing() {
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firm = stocked(100.0, 10.0, 9.0, 0.0, 0.0);
        firm.dead = true;
        let mut firms = [firm];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 100.0);
        near(held(&firms[0], TOOL), 10.0);
        near(firms[0].budget.wage, 0.0);
        near(firms[0].budget.dividend, 0.0);
        near(firms[0].budget.sold_value, 0.0);
        assert!(pops[0].property.is_empty());
    }
}

#[cfg(test)]
mod own_use_should {
    use crate::game::market::firm_profit;
    use crate::game::actor::Actor;
    use crate::game::firm::lines_should::mill_and_bakery;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn leave_own_use_out_of_the_owner_profit_and_the_hard_need() {
        // The mill grinds the bakery's flour, so the firm only buys two
        // grain at 1: that is its hard need with an empty purse.
        let (mut firm, factuals, market) = mill_and_bakery();
        let firms = vec![firm.clone()];
        near(market.seller_need(&factuals, &[], &firms, Actor::Firm(1)), 2.0);
        // Bread sold for 7 less the grain's 2 is the profit the owners
        // share. The flour's 6 is neither a cost nor a sale.
        firm.produce(&factuals, Some(&market));
        firm.budget.sold_value = 7.0;
        near(firm_profit(&firm), 5.0);
    }
}

mod producer_quotes_should {
    use std::collections::{HashMap, HashSet};

    use crate::game::actor::Actor;
    use crate::game::deal::{self, BuyerOutcome, DealBook, DealDay};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow, ProductionLine};
    use crate::game::good::{Good, TIME};
    use crate::game::market::{break_even, input_ceiling, Market, Producer};
    use crate::game::pop::{Pop, SellOffer};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    const WHEAT: usize = 4;
    const BREAD: usize = 5;
    const OVEN: usize = 6;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn good(id: usize, decay_rate: f64) -> Good {
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 1.0,
            tags: HashSet::new(),
            categories: vec![],
        }
    }

    /// A bakery recipe: two wheat used up and one oven of capital make four
    /// bread. Wheat is 1, the oven 10 and bread 1 at market, on a fine grid.
    /// An oven that does not rot wears the floor of 1% a run. The pull
    /// toward the market price is off, so each case reads one day's steps.
    fn bakery(oven_decay: f64) -> (Factuals, Market) {
        let mut factuals = Factuals::new();
        factuals.config.deal.enabled = true;
        factuals.config.deal.quote_pull_strength = 0.0;
        factuals.config.market.price_tick = 0.0001;
        factuals.goods.insert(WHEAT, good(WHEAT, 0.0));
        factuals.goods.insert(BREAD, good(BREAD, 0.0));
        factuals.goods.insert(OVEN, good(OVEN, oven_decay));
        factuals.processes.insert(
            1,
            Process::new(1, "bake", 0)
                .with_input(ProcessInput::new(WHEAT, 2.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(OVEN, 1.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(BREAD, 4.0, true)),
        );
        let mut market = Market::new(1);
        market.set_amv(WHEAT, 1.0);
        market.set_amv(BREAD, 1.0);
        market.set_amv(OVEN, 10.0);
        (factuals, market)
    }

    fn baker() -> Producer {
        Producer {
            processes: vec![1],
            chronic: std::collections::HashSet::new(),
            aggression: 0.0,
            fire_sale: false,
            time_price: HashMap::new(),
            labor_yield: HashMap::new(),
            reserve_boost: 1.0,
        }
    }

    const LABOR: usize = 7;
    const SKILL: usize = 8;

    /// The bakery world with a labor recipe, process 2: one time and an
    /// optional skill make 0.75 labor, and a timed bake, process 3: one time
    /// and two wheat make four bread. Labor is 0.5 at market.
    fn labor_world() -> (Factuals, Market) {
        let (mut factuals, mut market) = bakery(0.0);
        factuals.config.labor.time_per_labor = 10.0;
        factuals.goods.insert(TIME, good(TIME, 1.0));
        factuals.goods.insert(LABOR, good(LABOR, 1.0));
        factuals.goods.insert(SKILL, good(SKILL, 0.0));
        factuals.processes.insert(
            2,
            Process::new(2, "labor", 0)
                .with_input(ProcessInput::new(TIME, 1.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(SKILL, 1.0, true, InputType::Capital, true))
                .with_output(ProcessOutput::new(LABOR, 0.75, true)),
        );
        factuals.processes.insert(
            3,
            Process::new(3, "timed bake", 0)
                .with_input(ProcessInput::new(TIME, 1.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(WHEAT, 2.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 4.0, true)),
        );
        market.set_amv(LABOR, 0.5);
        (factuals, market)
    }

    /// A one-adult pop on the labor line with passive revenue, so its time
    /// has a price: its leisure.
    fn laborer() -> Pop {
        let mut pop = Pop::new(2);
        let home = &mut pop.demographics.household;
        home.count = 1.0;
        home.adult = 1.0;
        home.elder = 0.0;
        home.child = 0.0;
        home.adult_labor = 1.0;
        pop.job = crate::game::job::Job::new([
            crate::game::job::JobLine::new(2, Some(1.0), vec![]),
            crate::game::job::JobLine::new(0, None, vec![]),
        ]);
        pop.records.leisure_rate = 0.05;
        pop
    }

    #[test]
    fn cost_a_time_only_labor_unit_at_the_time_price() {
        let (factuals, market) = labor_world();
        let book = DealBook::default();
        // With no time price a line that spends only time has no break-even.
        let mut worker = baker();
        worker.processes = vec![2];
        assert!(break_even(&worker, LABOR, &book, &market, &factuals).is_none());
        // At 0.3 a unit of time, one time over 0.75 labor is 0.4 a unit. The
        // optional skill adds nothing.
        worker.time_price.insert(2, 0.3);
        near(break_even(&worker, LABOR, &book, &market, &factuals).unwrap(), 0.3 / 0.75);
    }

    #[test]
    fn leave_a_firm_s_break_even_free_of_time() {
        let (factuals, market) = labor_world();
        let book = DealBook::default();
        // A firm carries no time price, so a timed bake costs only its two
        // wheat over four loaves, the same as with no time at all.
        let mut firm = baker();
        firm.processes = vec![3];
        near(break_even(&firm, BREAD, &book, &market, &factuals).unwrap(), 2.0 / 4.0);
        // Settling the firm, which paid 1.5 for wheat, tapers an unsold ask
        // of 0.8 against a break-even of 3 / 4 = 0.75, its time not counted.
        let mut firms = vec![bakery_firm()];
        firms[0].production_line[0].process = 3;
        firms[0].deal.ask_abs.insert(BREAD, 0.8);
        let mut market = market;
        market.deal_asks.insert((Actor::Firm(1), BREAD), 0.8);
        let posted = HashMap::from([((Actor::Firm(1), BREAD), 5.0)]);
        let offers = vec![SellOffer { seller: Actor::Firm(1), good: BREAD, amount: 5.0 }];
        market.settle_deals(&factuals, &mut [], &mut firms, &posted, &offers, &DealDay::default());
        let step = factuals.config.deal.step_max;
        near(firms[0].deal.ask_abs[&BREAD], 0.8 * (1.0 - step * deal::ask_taper(0.8, 0.75, 0.25, 0.2)));
    }

    #[test]
    fn taper_a_pop_s_unsold_labor_ask_near_its_time_price() {
        let (factuals, mut market) = labor_world();
        let pop = laborer();
        // Its time price is its next step of leisure; the labor line is left out.
        let time = pop.time_price(Some(0), &factuals, Some(&market));
        near(time, pop.leisure_step_value(&factuals));
        assert!(time > 0.0);
        let cost = time / 0.75;
        // An unsold ask just over break-even takes a tapered cut, not the whole step.
        let ask = cost * 1.05;
        let mut pops = vec![pop];
        pops[0].deal.ask_abs.insert(LABOR, ask);
        market.deal_asks.insert((Actor::Pop(2), LABOR), ask);
        let posted = HashMap::from([((Actor::Pop(2), LABOR), 5.0)]);
        let offers = vec![SellOffer { seller: Actor::Pop(2), good: LABOR, amount: 5.0 }];
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &DealDay::default());
        let step = factuals.config.deal.step_max;
        let taper = deal::ask_taper(ask, cost, 0.25, 0.2);
        assert!(taper > 0.2 && taper < 1.0);
        near(pops[0].deal.ask_abs[&LABOR], ask * (1.0 - step * taper));
    }

    #[test]
    fn floor_a_pop_s_labor_ask_on_what_its_time_makes() {
        // A skilled line that has been making 3 labor a unit of time asks no
        // less than the floor share of a third of its time price a unit.
        let (mut factuals, mut market) = labor_world();
        factuals.processes.get_mut(&2).unwrap().process_tags.push(crate::game::process::ProcessTag::Labor);
        let mut pop = laborer();
        pop.made_per_time[0] = Some(3.0);
        let time = pop.time_price(Some(0), &factuals, Some(&market));
        assert!(time > 0.0);
        let floor = factuals.config.deal.labor_ask_floor * time / 3.0;
        let mut pops = vec![pop];
        pops[0].deal.ask_abs.insert(LABOR, time);
        market.deal_asks.insert((Actor::Pop(2), LABOR), time);
        let posted = HashMap::from([((Actor::Pop(2), LABOR), 5.0)]);
        let offers = vec![SellOffer { seller: Actor::Pop(2), good: LABOR, amount: 5.0 }];
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &DealDay::default());
        near(pops[0].deal.ask_floor[&LABOR], floor);
    }

    #[test]
    fn move_the_subsistence_index_one_part_in_its_days_toward_the_price() {
        let mut market = crate::game::market::Market::new(1);
        market.goods.insert(5, crate::game::market::MarketGood::new());
        market.set_amv(5, 1.0);
        // Before the index has a value it is the price.
        near(market.subsistence_price(5), 1.0);
        market.fold_subsistence_index(30.0);
        near(market.goods[&5].subsistence_price, 1.0);
        // A jump to 4 moves the index a thirtieth of the way.
        market.set_amv(5, 4.0);
        market.fold_subsistence_index(30.0);
        near(market.subsistence_price(5), 1.1);
        near(market.price(5), 4.0);
        // At 1 day the index is the price.
        market.fold_subsistence_index(1.0);
        near(market.subsistence_price(5), 4.0);
    }

    #[test]
    fn hold_a_pop_s_labor_ask_at_its_floor_through_every_cut() {
        let (mut factuals, mut market) = labor_world();
        // Only a labor process's output takes the floor.
        factuals.processes.get_mut(&2).unwrap().process_tags.push(crate::game::process::ProcessTag::Labor);
        let pop = laborer();
        // A labor line with no realized yield yet counts a unit as one unit
        // of time, so the cost is the time price itself, not over 0.75.
        let cost = pop.time_price(Some(0), &factuals, Some(&market));
        assert!(cost > 0.0);
        let floor = factuals.config.deal.labor_ask_floor * cost;
        // An ask under the floor, turned down: the cut lands on the floor.
        let ask = cost * 0.5;
        let mut pops = vec![pop];
        pops[0].deal.ask_abs.insert(LABOR, ask);
        market.deal_asks.insert((Actor::Pop(2), LABOR), ask);
        let posted = HashMap::from([((Actor::Pop(2), LABOR), 5.0)]);
        let offers = vec![SellOffer { seller: Actor::Pop(2), good: LABOR, amount: 5.0 }];
        let mut day = DealDay::default();
        day.refused.insert((Actor::Pop(2), LABOR));
        for _ in 0..5 {
            market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
            near(pops[0].deal.ask_floor[&LABOR], floor);
            assert!(pops[0].deal.ask_abs[&LABOR] >= floor - 1e-12, "{} < {floor}", pops[0].deal.ask_abs[&LABOR]);
        }
        // A posted ask never goes under the floor either.
        pops[0].deal.ask_abs.insert(LABOR, ask);
        market.post_asks(&factuals, &mut pops, &mut [], &offers);
        let tick = factuals.config.market.price_tick;
        assert!(market.deal_asks[&(Actor::Pop(2), LABOR)] >= floor - tick);
    }

    /// A firm running the bakery recipe that paid 1.5 for its wheat.
    fn bakery_firm() -> Firm {
        let mut firm = Firm::new(1, "bakery".to_string());
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.deal.paid_price.insert(WHEAT, 1.5);
        firm
    }

    #[test]
    fn cost_a_unit_at_paid_prices_without_the_wage_and_at_least_the_wear_floor() {
        let (mut factuals, market) = bakery(0.0);
        let mut book = DealBook::default();
        // Nothing bought yet: wheat at market, 2, and the oven wears 1% of 10.
        near(break_even(&baker(), BREAD, &book, &market, &factuals).unwrap(), 2.1 / 4.0);
        // The wheat it paid 1.5 for counts, not the market's 1.
        book.paid_price.insert(WHEAT, 1.5);
        near(break_even(&baker(), BREAD, &book, &market, &factuals).unwrap(), 3.1 / 4.0);
        // The owner wage is paid out of margin, so it adds nothing to a loaf.
        let mut chronic = baker();
        chronic.chronic.insert(WHEAT);
        near(break_even(&chronic, BREAD, &book, &market, &factuals).unwrap(), 3.1 / 4.0);
        // An oven that rots 5% a day wears that, past the floor.
        let (rotting, market) = bakery(0.05);
        near(break_even(&baker(), BREAD, &book, &market, &rotting).unwrap(), 3.5 / 4.0);
        // A higher floor lifts the lasting oven's wear with it.
        factuals.config.deal.min_wear = 0.1;
        near(break_even(&baker(), BREAD, &book, &market, &factuals).unwrap(), 4.0 / 4.0);
        // A good no line makes has no break-even.
        assert!(break_even(&baker(), WHEAT, &book, &market, &factuals).is_none());
    }

    #[test]
    fn fold_the_day_s_deal_prices_into_each_side_s_recent_prices() {
        let (factuals, market) = bakery(0.0);
        let mut firms = vec![bakery_firm()];
        let mut pops = vec![Pop::new(2)];
        let mut day = DealDay::default();
        day.note_deal(Actor::Firm(1), Actor::Pop(2), WHEAT, 2.0, 2.0);
        market.settle_deals(&factuals, &mut pops, &mut firms, &HashMap::new(), &[], &day);
        near(firms[0].deal.paid_price[&WHEAT], 1.5 + 0.2 * 0.5);
        near(pops[0].deal.sale_price[&WHEAT], 2.0);
    }

    /// Settles one day for the bakery firm with an ask of `ask` on bread:
    /// five loaves posted and `left` still offered, refused or not. Each call
    /// is the ask's first day, so its fill is the day's.
    fn settle_ask(firm: &mut Firm, ask: f64, left: f64, refused: bool) -> f64 {
        let (factuals, mut market) = bakery(0.0);
        firm.deal.ask_fill.remove(&BREAD);
        firm.deal.ask_abs.insert(BREAD, ask);
        market.deal_asks.insert((Actor::Firm(1), BREAD), ask);
        let posted = HashMap::from([((Actor::Firm(1), BREAD), 5.0)]);
        let offers = if left > 0.0 { vec![SellOffer { seller: Actor::Firm(1), good: BREAD, amount: left }] } else { vec![] };
        let mut day = DealDay::default();
        if refused {
            day.refused.insert((Actor::Firm(1), BREAD));
        }
        market.settle_deals(&factuals, &mut [], std::slice::from_mut(firm), &posted, &offers, &day);
        firm.deal.ask_abs[&BREAD]
    }

    #[test]
    fn taper_an_unsold_ask_near_break_even_down_to_the_floor() {
        // Break-even is 3.1 / 4 = 0.775 a loaf. An unsold day, a fill of 0,
        // cuts the most.
        let cost = 0.775;
        let step = Factuals::new().config.deal.step_max;
        let mut firm = bakery_firm();
        // Far over break-even: the whole step.
        near(settle_ask(&mut firm, 2.0, 5.0, false), 2.0 * (1.0 - step));
        // Just over: a tapered step.
        let taper = deal::ask_taper(0.8, cost, 0.25, 0.2);
        assert!(taper > 0.2 && taper < 1.0);
        near(settle_ask(&mut firm, 0.8, 5.0, false), 0.8 * (1.0 - step * taper));
        // Under break-even: the floor, a fifth of the cut, so it still falls.
        near(settle_ask(&mut firm, 0.5, 5.0, true), 0.5 * (1.0 - step * 0.2));
    }

    #[test]
    fn bounce_an_ask_that_sold_under_break_even_back_toward_its_aim() {
        let config = Factuals::new().config.deal;
        let aim = 0.775 * (1.0 + config.quote_margin);
        let mut firm = bakery_firm();
        // Sold two of five at 0.7, turned down once: the fill of 0.4 is under
        // the balance, so there is no climb toward the aim after a single
        // sale, only the short fill's tapered cut.
        let up = deal::pressure_step(0.7, aim, config.producer_pull, &config);
        let cut = deal::fill_push(0.4, config.fill_balance, config.step_max) * deal::ask_taper(0.7, 0.775, 0.25, 0.2);
        assert!(up > cut);
        near(settle_ask(&mut firm, 0.7, 3.0, true), 0.7 * (1.0 - cut));
        // Sold out at 0.5: the full fill's pull and the pressure sum past the
        // most, so it rises the most.
        near(settle_ask(&mut firm, 0.5, 0.0, false), 0.5 * (1.0 + config.step_max));
        // Sold out over the aim: it keeps testing the market by the full
        // fill pull, with no stop at the aim.
        assert!(config.fill_pull_max > config.step);
        near(settle_ask(&mut firm, 2.0, 0.0, false), 2.0 * (1.0 + config.fill_pull_max));
        // Sold two of five over break-even and never turned down: a fill
        // under the balance eases it down, tapered near break-even.
        let cut = deal::fill_push(0.4, config.fill_balance, config.step_max) * deal::ask_taper(0.8, 0.775, 0.25, 0.2);
        near(settle_ask(&mut firm, 0.8, 3.0, false), 0.8 * (1.0 - cut));
    }

    #[test]
    fn cut_an_ask_whole_after_a_run_of_days_with_no_sale() {
        // Break-even is 0.775. An unsold ask at 0.5 takes the floor share of
        // the cut for four days, and the whole cut on the fifth. A sale ends
        // the run.
        let config = Factuals::new().config.deal;
        assert_eq!(config.zero_sale_days, 5);
        let mut firm = bakery_firm();
        for _ in 0..4 {
            near(settle_ask(&mut firm, 0.5, 5.0, false), 0.5 * (1.0 - config.step_max * 0.2));
        }
        assert_eq!(firm.deal.unsold_days[&BREAD], 4);
        near(settle_ask(&mut firm, 0.5, 5.0, false), 0.5 * (1.0 - config.step_max));
        assert_eq!(firm.deal.unsold_days[&BREAD], 5);
        // It keeps taking the whole cut while the run lasts.
        near(settle_ask(&mut firm, 0.5, 5.0, false), 0.5 * (1.0 - config.step_max));
        // The day it sells again is still cut whole, for its short fill, and
        // the sale clears the run, so the next unsold day is back at the floor.
        let cut = deal::fill_push(0.4, config.fill_balance, config.step_max);
        near(settle_ask(&mut firm, 0.5, 3.0, false), 0.5 * (1.0 - cut));
        assert!(!firm.deal.unsold_days.contains_key(&BREAD));
        near(settle_ask(&mut firm, 0.5, 5.0, false), 0.5 * (1.0 - config.step_max * 0.2));
    }

    #[test]
    fn not_bounce_a_stuck_ask_after_a_single_sale() {
        // A seller that has sold nothing for the streak and then sells one
        // loaf of five gets the whole cut for its short fill, with no climb.
        let config = Factuals::new().config.deal;
        let mut firm = bakery_firm();
        firm.deal.unsold_days.insert(BREAD, config.zero_sale_days);
        let cut = deal::fill_push(0.2, config.fill_balance, config.step_max);
        near(settle_ask(&mut firm, 0.5, 4.0, false), 0.5 * (1.0 - cut));
    }

    #[test]
    fn end_a_zero_sale_run_on_a_day_with_no_offer_and_honor_a_zero_setting() {
        let (factuals, mut market) = bakery(0.0);
        let mut firm = bakery_firm();
        firm.deal.unsold_days.insert(BREAD, 4);
        // No offer of bread today: the run clears.
        market.settle_deals(&factuals, &mut [], std::slice::from_mut(&mut firm), &HashMap::new(), &[], &DealDay::default());
        assert!(firm.deal.unsold_days.is_empty());
        // 0 turns the rule off: a long run still takes the taper floor.
        let mut off = factuals.clone();
        off.config.deal.zero_sale_days = 0;
        let step = off.config.deal.step_max;
        let mut firm = bakery_firm();
        firm.deal.unsold_days.insert(BREAD, 50);
        firm.deal.ask_fill.remove(&BREAD);
        firm.deal.ask_abs.insert(BREAD, 0.5);
        market.deal_asks.insert((Actor::Firm(1), BREAD), 0.5);
        let posted = HashMap::from([((Actor::Firm(1), BREAD), 5.0)]);
        let offers = vec![SellOffer { seller: Actor::Firm(1), good: BREAD, amount: 5.0 }];
        market.settle_deals(&off, &mut [], std::slice::from_mut(&mut firm), &posted, &offers, &DealDay::default());
        near(firm.deal.ask_abs[&BREAD], 0.5 * (1.0 - step * 0.2));
    }

    #[test]
    fn fire_sell_a_starving_firm_s_stock_with_whole_cuts_and_no_bounce() {
        let config = Factuals::new().config.deal;
        let mut firm = bakery_firm();
        firm.starve_days = 1;
        // Unsold under break-even: the whole cut, not the floor.
        near(settle_ask(&mut firm, 0.5, 5.0, false), 0.5 * (1.0 - config.step_max));
        // Sold some under break-even: no climb back, only the untapered cut
        // of a short fill.
        let cut = deal::fill_push(0.4, config.fill_balance, config.step_max);
        near(settle_ask(&mut firm, 0.5, 3.0, false), 0.5 * (1.0 - cut));
        // It lists all its unreserved stock instead of a share of it.
        let (factuals, _) = bakery(0.0);
        firm.property.insert(BREAD, crate::game::firm::FirmPRow::new().with_quantity(10.0));
        let offers = firm.post_sale_offers(&factuals);
        near(offers.iter().find(|offer| offer.good == BREAD).unwrap().amount, 10.0);
        firm.starve_days = 0;
        let offers = firm.post_sale_offers(&factuals);
        assert!(offers.iter().find(|offer| offer.good == BREAD).unwrap().amount < 10.0);
    }

    #[test]
    fn count_the_days_a_recent_sale_price_sits_under_break_even() {
        let mut firm = bakery_firm();
        firm.deal.sale_price.insert(BREAD, 0.6);
        settle_ask(&mut firm, 1.0, 3.0, false);
        settle_ask(&mut firm, 1.0, 3.0, false);
        assert_eq!(firm.deal.under_cost_days[&BREAD], 2);
        firm.deal.sale_price.insert(BREAD, 0.9);
        settle_ask(&mut firm, 1.0, 3.0, false);
        assert!(!firm.deal.under_cost_days.contains_key(&BREAD));
    }

    #[test]
    fn hold_an_input_bid_under_what_the_output_leaves_for_it() {
        let (factuals, market) = bakery(0.0);
        let mut book = DealBook::default();
        book.sale_price.insert(BREAD, 1.0);
        // Four loaves at 1, less the oven's wear of 0.1, over two wheat.
        near(input_ceiling(&baker(), WHEAT, &book, &market, &factuals).unwrap(), 3.9 / 2.0);
        // The oven's ceiling is that run's value less the wheat, over its wear.
        book.paid_price.insert(WHEAT, 1.5);
        near(input_ceiling(&baker(), OVEN, &book, &market, &factuals).unwrap(), 1.0 / 0.01);
        assert!(input_ceiling(&baker(), BREAD, &book, &market, &factuals).is_none());
    }

    #[test]
    fn hold_an_optional_tool_bid_under_the_value_it_adds_over_its_life() {
        // A peel adds two loaves, 2 at a price of 1, a run. It
        // wears the least, 0.01 a run, so it is worth 2 over 0.01.
        use crate::game::process::InputEffect;
        const PEEL: usize = 77;
        let (mut factuals, mut market) = bakery(0.0);
        factuals.goods.insert(PEEL, good(PEEL, 0.0));
        let process = factuals.processes.remove(&1).unwrap()
            .with_input(ProcessInput::new(PEEL, 1.0, true, InputType::Capital, true).with_optional(InputEffect::ExtraOutput(BREAD, 2.0)));
        factuals.processes.insert(1, process);
        market.set_amv(PEEL, 1.0);
        let book = DealBook::default();
        near(crate::game::pop::optional_gain(&factuals.processes[&1], factuals.processes[&1].get_input(PEEL).unwrap(), Some(&market)), 2.0);
        near(input_ceiling(&baker(), PEEL, &book, &market, &factuals).unwrap(), 2.0 / 0.01);
    }

    /// Settles one buyer day for the bakery firm with a bid of `bid` on wheat.
    fn settle_bid(bid: f64, outcome: BuyerOutcome) -> f64 {
        let (factuals, market) = bakery(0.0);
        let mut firm = bakery_firm();
        firm.deal.paid_price.clear();
        firm.deal.sale_price.insert(BREAD, 1.0);
        firm.deal.bid_abs.insert(WHEAT, bid);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Firm(1), WHEAT), outcome);
        let mut firms = vec![firm];
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &day);
        firms[0].deal.bid_abs[&WHEAT]
    }

    #[test]
    fn taper_an_input_raise_to_its_ceiling_and_step_down_past_it() {
        let config = Factuals::new().config.deal;
        let ceiling = 1.95;
        let priced_out = BuyerOutcome { raise: true, ..Default::default() };
        // Far under the ceiling: the whole raise.
        near(settle_bid(1.0, priced_out), 1.0 * (1.0 + config.step));
        // Near it: a tapered raise.
        let taper = deal::bid_taper(1.9, ceiling, config.taper_span);
        assert!(taper > 0.0 && taper < 1.0);
        near(settle_bid(1.9, priced_out), 1.9 * (1.0 + config.step * taper));
        // Over it: down toward it, priced out or not.
        let down = deal::pressure_step(2.5, ceiling, config.producer_pull, &config);
        near(settle_bid(2.5, priced_out), 2.5 * (1.0 - down));
    }

    #[test]
    fn raise_a_short_input_bid_harder_with_coin_over_its_reserve() {
        // The bakery's reserve is 100. A short bid that found no seller
        // raises by the fill push. Twice the reserve in coin raises half
        // again, and ten times at most doubles it. A fill at the balance is
        // not short and takes a plain step.
        const COIN: usize = 20;
        let (mut factuals, mut market) = bakery(0.0);
        factuals.goods.insert(COIN, good(COIN, 0.0));
        market.currencies.push(COIN);
        let config = factuals.config.deal.clone();
        let settle = |coin: f64, fill: f64, bid: f64| -> f64 {
            let mut firm = bakery_firm();
            firm.deal.paid_price.clear();
            firm.deal.sale_price.insert(BREAD, 1.0);
            firm.deal.bid_abs.insert(WHEAT, bid);
            firm.deal.bid_fill.insert(WHEAT, fill);
            firm.reserve_target = 100.0;
            firm.property.insert(COIN, FirmPRow::new().with_quantity(coin));
            let mut day = DealDay::default();
            day.outcomes.insert((Actor::Firm(1), WHEAT), BuyerOutcome { raise: true, no_seller: true, ..Default::default() });
            let mut firms = vec![firm];
            market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &day);
            firms[0].deal.bid_abs[&WHEAT]
        };
        let push = deal::fill_push(0.6, config.fill_balance, config.step_max);
        assert!(2.0 * push < config.step_max);
        near(settle(50.0, 0.6, 1.0), 1.0 + push);
        near(settle(200.0, 0.6, 1.0), 1.0 + 1.5 * push);
        near(settle(1000.0, 0.6, 1.0), 1.0 + 2.0 * push);
        near(settle(1000.0, 0.9, 1.0), 1.0 + config.step);
        // The ceiling of 1.95 lifts by the same half: a bid near it keeps
        // more of the raise, and one past it but under 2.925 is not pulled
        // down.
        let lifted = 1.95 * 1.5;
        near(settle(200.0, 0.6, 1.9), 1.9 * (1.0 + 1.5 * push * deal::bid_taper(1.9, lifted, config.taper_span)));
        near(settle(200.0, 0.6, 2.5), 2.5 * (1.0 + 1.5 * push * deal::bid_taper(2.5, lifted, config.taper_span)));
        assert!(settle(50.0, 0.6, 2.5) < 2.5);
    }

    #[test]
    fn probe_a_filled_input_bid_down_on_top_of_the_fill_pull() {
        let config = Factuals::new().config.deal;
        let filled = BuyerOutcome { bought: true, ..Default::default() };
        near(settle_bid(1.0, filled), 1.0 * (1.0 - config.fill_pull_max - config.probe_step));
        // A pop with no recipe for bread takes only the fill pull.
        let (factuals, market) = bakery(0.0);
        let mut pops = vec![Pop::new(2)];
        pops[0].deal.bid_abs.insert(BREAD, 1.0);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(2), BREAD), filled);
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid_abs[&BREAD], 1.0 * (1.0 - config.fill_pull_max));
    }

    #[test]
    fn pull_every_quote_toward_the_market_each_day_without_a_trade() {
        let (mut factuals, market) = bakery(0.0);
        factuals.config.deal.quote_pull_strength = 0.5;
        let config = factuals.config.deal.clone();
        let mut pops = vec![Pop::new(2)];
        pops[0].deal.bid_abs.insert(WHEAT, 80.0);
        pops[0].deal.ask_abs.insert(BREAD, 0.01);
        pops[0].deal.bid_abs.insert(OVEN, 10.5);
        let mut firms = vec![bakery_firm()];
        firms[0].deal.bid_abs.insert(WHEAT, 30.0);
        // An auctioned good's quote is left to the auction.
        let mut land = good(7, 0.0);
        land.tags.insert(crate::game::good::GoodTag::Auctioned);
        factuals.goods.insert(7, land);
        firms[0].deal.bid_abs.insert(7, 50.0);
        // No outcomes and nothing posted: a stale quote still moves.
        market.settle_deals(&factuals, &mut pops, &mut firms, &HashMap::new(), &[], &DealDay::default());
        let pull = |quote: f64, price: f64| deal::market_pull(quote, price, config.quote_pull_strength, config.quote_pull_scale);
        near(pops[0].deal.bid_abs[&WHEAT], pull(80.0, 1.0));
        near(pops[0].deal.ask_abs[&BREAD], pull(0.01, 1.0));
        near(firms[0].deal.bid_abs[&WHEAT], pull(30.0, 1.0));
        assert!(pops[0].deal.bid_abs[&WHEAT] < 80.0 * 0.6 && pops[0].deal.bid_abs[&WHEAT] > 1.0);
        assert!(pops[0].deal.ask_abs[&BREAD] > 0.01 && pops[0].deal.ask_abs[&BREAD] < 1.0);
        // Near the market it barely moves.
        let oven = pops[0].deal.bid_abs[&OVEN];
        assert!(oven < 10.5 && oven > 10.49, "{oven}");
        near(firms[0].deal.bid_abs[&7], 50.0);
    }

    #[test]
    fn push_a_short_fill_toward_a_trade_and_a_full_fill_away_to_test_the_market() {
        let (factuals, mut market) = bakery(0.0);
        let config = factuals.config.deal.clone();
        let mut pops = vec![Pop::new(2), Pop::new(3)];
        let mut day = DealDay::default();
        // A buyer that got 2 of 10 and found no seller raises by the fill push.
        pops[0].deal.bid_abs.insert(WHEAT, 1.0);
        day.outcomes.insert(
            (Actor::Pop(2), WHEAT),
            BuyerOutcome { raise: true, no_seller: true, wanted: 10.0, got: 2.0, ..Default::default() },
        );
        // A buyer that got all 10 lowers its bid by the fill pull.
        pops[1].deal.bid_abs.insert(WHEAT, 2.0);
        day.outcomes.insert((Actor::Pop(3), WHEAT), BuyerOutcome { bought: true, wanted: 10.0, got: 10.0, ..Default::default() });
        // A seller that sold out raises its ask by the fill pull; one that
        // sold nothing cuts the most.
        pops[0].deal.ask_abs.insert(BREAD, 0.5);
        pops[1].deal.ask_abs.insert(BREAD, 2.0);
        market.deal_asks.insert((Actor::Pop(2), BREAD), 0.5);
        market.deal_asks.insert((Actor::Pop(3), BREAD), 2.0);
        let posted = HashMap::from([((Actor::Pop(2), BREAD), 4.0), ((Actor::Pop(3), BREAD), 4.0)]);
        let offers = vec![SellOffer { seller: Actor::Pop(3), good: BREAD, amount: 4.0 }];
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        let push = deal::fill_push(0.2, config.fill_balance, config.step_max);
        assert!(push > config.step && push < config.step_max);
        near(pops[0].deal.bid_abs[&WHEAT], 1.0 * (1.0 + push));
        near(pops[1].deal.bid_abs[&WHEAT], 2.0 * (1.0 - config.fill_pull_max));
        near(pops[0].deal.ask_abs[&BREAD], 0.5 * (1.0 + config.fill_pull_max));
        near(pops[1].deal.ask_abs[&BREAD], 2.0 * (1.0 - config.step_max));
        assert_eq!(pops[0].deal.bid_fill[&WHEAT], 0.2);
        assert_eq!(pops[1].deal.ask_fill[&BREAD], 0.0);
        // At the balance a part-filled seller holds. A bid at the market with
        // a full fill still falls, with no stop at the market price.
        pops[1].deal.ask_fill.insert(BREAD, config.fill_balance);
        pops[1].deal.ask_abs.insert(BREAD, 2.0);
        pops[0].deal.bid_abs.insert(WHEAT, 1.0);
        pops[0].deal.bid_fill.insert(WHEAT, 1.0);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(2), WHEAT), BuyerOutcome { bought: true, wanted: 1.0, got: 1.0, ..Default::default() });
        let posted = HashMap::from([((Actor::Pop(3), BREAD), 20.0)]);
        let offers = vec![SellOffer { seller: Actor::Pop(3), good: BREAD, amount: 3.0 }];
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        near(pops[1].deal.ask_abs[&BREAD], 2.0);
        near(pops[0].deal.bid_abs[&WHEAT], 1.0 * (1.0 - config.fill_pull_max));
    }

    #[test]
    fn sum_the_producer_pressure_with_the_fill_step_and_cap_it() {
        let config = Factuals::new().config.deal;
        // Over its ceiling of 1.95 with a full fill over the market: the
        // fill pull and the step toward the ceiling sum past the cap.
        let filled = BuyerOutcome { bought: true, wanted: 2.0, got: 2.0, ..Default::default() };
        let down = deal::pressure_step(2.5, 1.95, config.producer_pull, &config);
        assert!(down + config.fill_pull_max > config.step_max);
        near(settle_bid(2.5, filled), 2.5 * (1.0 - config.step_max));
        // Under the ceiling with a full fill: the probe and the fill pull sum.
        let pull = deal::fill_pull(1.0, config.fill_balance, config.fill_pull_max).min(1.0 - 1.0 / 1.04);
        near(settle_bid(1.04, filled), 1.04 * (1.0 - pull - config.probe_step));
        // Terms of opposite sign net out, and the sum stays under the cap.
        near(deal::combine_steps(0.05, -0.2, config.step_max), -config.step_max);
        near(deal::combine_steps(0.05, -0.02, config.step_max), 0.03);
    }
}

mod select_should {
    use std::collections::HashMap;

    use super::super::{pressure_factor, selection_scores, selection_weight, Market, MarketGood, SelectTerms};
    use crate::game::config::MarketConfig;
    use crate::game::pop::ShopBook;

    const GRAIN: usize = 2;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn add_the_unoffered_share_on_a_short_day_and_decay_the_pressure_otherwise() {
        // 10 sought and 2 offered adds 0.8. A day that is not short keeps
        // 95% of it, so one good day does not reset it.
        let mut market = Market::new(1);
        let offered = HashMap::from([(GRAIN, 2.0)]);
        let mut book = ShopBook::default();
        book.sought.insert(GRAIN, 10.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 4.0, (0.95, 0.25));
        near(market.goods[&GRAIN].shortage_pressure, 0.8);
        book.sought.insert(GRAIN, 2.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 4.0, (0.95, 0.25));
        near(market.goods[&GRAIN].shortage_pressure, 0.76);
        // Two chronically short firms add 0.25 each, short or not.
        market.goods.get_mut(&GRAIN).unwrap().chronic_firms = 2;
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 4.0, (0.95, 0.25));
        near(market.goods[&GRAIN].shortage_pressure, 0.76 * 0.95 + 0.5);
    }

    #[test]
    fn take_the_largest_measure_of_the_gap_and_part_of_the_unpaid_want() {
        let mut market = Market::new(1);
        assert_eq!(market.demand_gap(GRAIN, 0.5), 0.0);
        let mut row = MarketGood::new();
        row.unmet = 3.0;
        row.sought = 10.0;
        row.offered = 4.0;
        row.deal.priced_out = 2.0;
        row.firm_gap = 5.0;
        row.want_gap = 13.0;
        market.goods.insert(GRAIN, row);
        // The largest of 3, 6, 2 and 5 is 6, and half of 13 less 3 adds 5.
        near(market.demand_gap(GRAIN, 0.5), 11.0);
        near(market.demand_gap(GRAIN, 0.0), 6.0);
    }

    #[test]
    fn expect_the_priced_out_bid_when_it_is_over_the_price() {
        let mut market = Market::new(1);
        market.set_amv(GRAIN, 1.0);
        near(market.expected_price(GRAIN), 1.0);
        let mut row = MarketGood::new();
        row.deal.priced_out = 3.0;
        row.deal.would_pay = Some(1.4);
        market.goods.insert(GRAIN, row);
        near(market.expected_price(GRAIN), 1.4);
        market.goods.get_mut(&GRAIN).unwrap().deal.would_pay = Some(0.8);
        near(market.expected_price(GRAIN), 1.0);
    }

    #[test]
    fn raise_the_pressure_factor_with_pressure_up_to_its_max() {
        let config = MarketConfig::default();
        near(pressure_factor(0.0, &config), 1.0);
        near(pressure_factor(10.0, &config), 2.0);
        near(pressure_factor(100.0, &config), 3.0);
        near(pressure_factor(-5.0, &config), 1.0);
    }

    #[test]
    fn score_profit_and_return_over_their_medians_and_weigh_the_square() {
        let row = |profit: f64, spend: f64| SelectTerms { profit, spend, salability: 0.0, gap_runs: 0.0, pressure: 1.0 };
        // Medians of the two positive rows: profit 3 and return 1.5.
        let scores = selection_scores(&[row(2.0, 2.0), row(4.0, 2.0), row(-1.0, 1.0)], 4.0, 3.0);
        near(scores[0], 2.0 / 3.0);
        near(scores[1], 4.0 / 3.0);
        near(scores[2], 0.0);
        // An outlier is held to the cap of 4 times the median on each term.
        let scores = selection_scores(&[row(1.0, 1.0), row(1.0, 1.0), row(1000.0, 1.0)], 4.0, 3.0);
        near(scores[2], 4.0);
        // Salability, a gap held to 3 runs and pressure multiply the score.
        let full = SelectTerms { profit: 1.0, spend: 1.0, salability: 0.5, gap_runs: 5.0, pressure: 2.0 };
        near(selection_scores(&[full], 4.0, 3.0)[0], 1.5 * 4.0 * 2.0);
        near(selection_weight(3.0), 9.0);
        near(selection_weight(-1.0), 0.0);
        near(selection_weight(f64::NAN), 0.0);
    }
}
