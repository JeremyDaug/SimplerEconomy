//! Tests for firm behavior.
//!
//! Split from firm.rs.

use super::*;
use super::row::{output_short, recipe_pays};

#[cfg(test)]
mod day_should {
    use crate::game::util::{HashMap, HashSet};

    use super::{Firm, FirmPRow, ProductionLine};
    use crate::game::market::Market;
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
    
    const INPUT: usize = 2;
    const OUTPUT: usize = 3;
    const COIN: usize = 1;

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
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 1.0,
            tags: HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        }
    }

    fn mill(output: f64) -> Process {
        Process::new(1, "mill", 0)
            .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(OUTPUT, output, true))
    }

    fn firm_with(target: Option<f64>, input: f64) -> (Firm, Factuals) {
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        factuals.processes.insert(1, mill(3.0));
        let mut firm = Firm::new(1, "mill".into());
        if input > 0.0 {
            firm.property.insert(INPUT, FirmPRow::new().with_quantity(input));
        }
        firm.add_production_line(ProductionLine {
            process: 1,
            target,
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        (firm, factuals)
    }

    #[test]
    fn spread_capital_over_its_life() {
        use super::capital_life_days;
        assert_eq!(capital_life_days(0.1), Some(10));
        assert_eq!(capital_life_days(0.3), Some(4));
        assert_eq!(capital_life_days(2.0), Some(1));
        assert_eq!(capital_life_days(0.0), None);
    }

    #[test]
    fn depreciate_bought_and_held_capital_instead_of_its_rot() {
        // Tools rot at a tenth a day, so each cost spreads over 10 nights.
        // One tool was bought for 5 and the firm holds two, so the other is
        // seeded at the price of 1. The tool's rot is not booked. The input's
        // rot is.
        const TOOL: usize = 4;
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.5));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        factuals.goods.insert(TOOL, good(TOOL, 0.1));
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.add_production_line(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut tools = FirmPRow::new().with_quantity(2.0);
        tools.lost = 0.2;
        firm.property.insert(TOOL, tools);
        let mut input = FirmPRow::new().with_quantity(1.0);
        input.lost = 3.0;
        firm.property.insert(INPUT, input);
        assert!(firm.is_depreciated(&factuals, TOOL));
        assert!(!firm.is_depreciated(&factuals, INPUT));
        firm.note_capital(&factuals, TOOL, 1.0, 5.0);
        firm.book_rot(None, &factuals);
        near(firm.budget.rot_cost, 3.0);
        near(firm.budget.depreciation, 0.6);
        for row in firm.property.values_mut() {
            row.lost = 0.0;
        }
        for _ in 0..9 {
            firm.book_rot(None, &factuals);
        }
        near(firm.budget.depreciation, 6.0);
        assert!(firm.capital_costs.is_empty());
        firm.book_rot(None, &factuals);
        near(firm.budget.depreciation, 6.0);
    }

    #[test]
    fn split_own_tools_from_stock_and_depreciate_them() {
        // The mill puts out the good it keeps as capital, and its one run
        // keeps one. The first night all 0.2 of rot is stock's, and one unit
        // moves to its own tools at 1, spread over 10 nights. The next night
        // the own tool's 0.1 of the 0.18 rotted is depreciated, the other
        // 0.08 is booked, and 0.1 more moves over.
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        let rots = Good {
            id: OUTPUT,
            name: "bread".into(),
            class: None,
            decay_rate: 0.1,
            wear_rate: 0.0,
            decay_result: crate::game::util::HashMap::default(),
            mass: 1.0,
            volume: 1.0,
            tags: crate::game::util::HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        };
        factuals.goods.insert(OUTPUT, rots);
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(OUTPUT, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.add_production_line(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        assert!(firm.is_own_capital(&factuals, OUTPUT));
        assert!(!firm.is_depreciated(&factuals, OUTPUT));
        let mut stock = FirmPRow::new().with_quantity(2.0);
        stock.lost = 0.2;
        firm.property.insert(OUTPUT, stock);
        firm.book_rot(None, &factuals);
        near(firm.budget.rot_cost, 0.2);
        near(firm.budget.depreciation, 0.1);
        near(firm.own_capital[&OUTPUT], 1.0);
        let row = firm.property.get_mut(&OUTPUT).unwrap();
        row.quantity = 1.8;
        row.lost = 0.18;
        firm.book_rot(None, &factuals);
        near(firm.budget.rot_cost, 0.28);
        near(firm.budget.depreciation, 0.21);
        near(firm.own_capital[&OUTPUT], 1.0);
    }

    #[test]
    fn not_run_a_line_neither_the_firm_nor_its_market_has_unlocked() {
        // The mill is locked behind tech 7. Known by neither, it does not run.
        let (mut firm, mut factuals) = firm_with(Some(1.0), 5.0);
        crate::game::techtree::lock_behind(&mut factuals, 7, &[1], &[]);
        let mut market = Market::new(1);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line_at(0).completed, 0.0);
        near(firm.property[&INPUT].quantity, 5.0);
        // The firm's own tech opens it.
        firm.tech.unlocked.insert(7);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line_at(0).completed, 1.0);
        // So does its market's.
        let (mut other, _) = firm_with(Some(1.0), 5.0);
        market.tech.unlocked.insert(7);
        other.produce(&factuals, Some(&market));
        near(other.production_line_at(0).completed, 1.0);
    }

    #[test]
    fn a_target_under_one_runs_that_fraction_of_the_process() {
        // A target of a quarter takes a quarter of the one input and makes a
        // quarter of the 3 output, and the line finishes the whole ask.
        let (mut firm, factuals) = firm_with(Some(0.25), 5.0);
        firm.produce(&factuals, None);
        let line = &firm.production_line_at(0);
        near(line.attempted, 0.25);
        near(line.completed, 0.25);
        near(firm.property[&INPUT].consumed, 0.25);
        near(firm.property[&OUTPUT].produced, 0.75);
    }

    #[test]
    fn a_target_records_the_ask_and_the_finish() {
        let (mut firm, factuals) = firm_with(Some(2.0), 5.0);
        firm.produce(&factuals, None);
        let line = &firm.production_line_at(0);
        near(line.attempted, 2.0);
        near(line.completed, 2.0);
        near(firm.property[&INPUT].quantity, 3.0);
        near(firm.property[&INPUT].consumed, 2.0);
        near(firm.property[&OUTPUT].quantity, 6.0);
        near(firm.property[&OUTPUT].produced, 6.0);
        near(firm.property[&OUTPUT].fresh, 6.0);
    }

    #[test]
    fn a_short_stock_still_records_the_ask() {
        let (mut firm, factuals) = firm_with(Some(4.0), 1.0);
        firm.produce(&factuals, None);
        near(firm.production_line_at(0).attempted, 4.0);
        near(firm.production_line_at(0).completed, 1.0);
        near(firm.property[&INPUT].consumed, 1.0);
        near(firm.property[&OUTPUT].produced, 3.0);
    }

    #[test]
    fn an_open_line_runs_the_stock() {
        let (mut firm, factuals) = firm_with(None, 3.5);
        firm.produce(&factuals, None);
        near(firm.production_line_at(0).attempted, 3.5);
        near(firm.production_line_at(0).completed, 3.5);
        near(firm.property[&OUTPUT].quantity, 10.5);
    }

    #[test]
    fn a_zero_target_and_a_missing_process_record_nothing() {
        let (mut firm, factuals) = firm_with(Some(0.0), 5.0);
        firm.add_production_line(ProductionLine {
            process: 99,
            target: Some(3.0),
            inputs: vec![],
            attempted: 4.0,
            completed: 4.0,
        });
        firm.produce(&factuals, None);
        near(firm.production_line_at(0).attempted, 0.0);
        near(firm.production_line_at(0).completed, 0.0);
        near(firm.property[&INPUT].quantity, 5.0);
        near(firm.property[&INPUT].consumed, 0.0);
        near(firm.production_line_at(1).attempted, 0.0);
        near(firm.production_line_at(1).completed, 0.0);
        assert!(firm.property.get(&OUTPUT).is_none());
    }

    #[test]
    fn a_tool_at_work_wears_faster_than_an_idle_one() {
        // Two tools at 2% decay and 10% wear: one runs the mill, one sits.
        // The working tool loses 0.1 to wear and does not rot; the idle one
        // decays 2%: 0.9 and 0.98, so 1.88 stay and 0.12 are lost.
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        const TOOL: usize = 9;
        factuals.goods.insert(TOOL, good(TOOL, 0.02).with_wear_rate(0.10));
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
        firm.property.insert(TOOL, FirmPRow::new().with_quantity(2.0));
        firm.add_production_line(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.produce(&factuals, None);
        near(firm.property[&TOOL].used, 1.0);
        firm.decay_goods(&factuals);
        near(firm.property[&TOOL].quantity, 1.88);
        near(firm.property[&TOOL].lost, 0.12);
        assert_eq!(super::capital_life_days(factuals.goods[&TOOL].working_decay()), Some(10));
    }

    #[test]
    fn a_used_good_with_no_wear_wears_at_its_decay_rate() {
        // A tool with 5% decay and no wear: the working one wears 5% and
        // the idle one rots 5%, 0.95 each, so 1.9 stay and 0.1 are lost.
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        const TOOL: usize = 9;
        factuals.goods.insert(TOOL, good(TOOL, 0.05));
        near(factuals.goods[&TOOL].working_decay(), 0.05);
        // Wear below decay is used as it is.
        near(good(TOOL, 0.10).with_wear_rate(0.07).working_decay(), 0.07);
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
        firm.property.insert(TOOL, FirmPRow::new().with_quantity(2.0));
        firm.add_production_line(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.produce(&factuals, None);
        near(firm.property[&TOOL].used, 1.0);
        firm.decay_goods(&factuals);
        near(firm.property[&TOOL].quantity, 1.9);
        near(firm.property[&TOOL].lost, 0.1);
    }

    #[test]
    fn a_used_exposure_good_with_no_wear_does_not_wear() {
        // An exposure good does not decay while owned, so a use does not
        // wear it unless it names a wear rate.
        for (wear, kept, lost) in [(0.0, 2.0, 0.0), (0.10, 1.9, 0.1)] {
            let mut factuals = Factuals::new();
            factuals.goods.insert(INPUT, good(INPUT, 0.0));
            factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
            const TOOL: usize = 9;
            let mut tool = good(TOOL, 0.05).with_wear_rate(wear);
            tool.tags.insert(crate::game::good::GoodTag::Exposure);
            factuals.goods.insert(TOOL, tool);
            factuals.processes.insert(
                1,
                mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
            );
            let mut firm = Firm::new(1, "mill".into());
            firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
            firm.property.insert(TOOL, FirmPRow::new().with_quantity(2.0));
            firm.add_production_line(ProductionLine {
                process: 1,
                target: Some(1.0),
                inputs: vec![],
                attempted: 0.0,
                completed: 0.0,
            });
            firm.produce(&factuals, None);
            near(firm.property[&TOOL].used, 1.0);
            firm.decay_goods(&factuals);
            near(firm.property[&TOOL].quantity, kept);
            near(firm.property[&TOOL].lost, lost);
            near(factuals.goods[&TOOL].working_decay(), wear);
        }
    }

    #[test]
    fn capital_leaves_the_pile_until_decay() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        const TOOL: usize = 9;
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
        firm.property.insert(TOOL, FirmPRow::new().with_quantity(1.0));
        firm.add_production_line(ProductionLine {
            process: 1,
            target: None,
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.produce(&factuals, None);
        near(firm.production_line_at(0).completed, 1.0);
        near(firm.property[&TOOL].quantity, 0.0);
        near(firm.property[&TOOL].used, 1.0);
        firm.decay_goods(&factuals);
        near(firm.property[&TOOL].quantity, 1.0);
        near(firm.property[&TOOL].used, 0.0);
        near(firm.property[&TOOL].lost, 0.0);
    }

    #[test]
    fn aging_stock_rots_and_fresh_stays() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.25));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(
            1,
            FirmPRow {
                quantity: 10.0,
                fresh: 6.0,
                consumed: 3.0,
                reserve: 2.0,
                ..FirmPRow::default()
            },
        );
        firm.decay_goods(&factuals);
        let row = &firm.property[&1];
        near(row.quantity, 9.0);
        near(row.fresh, 6.0);
        near(row.lost, 1.0);
        near(row.consumed, 3.0);
        near(row.reserve, 2.0);
    }

    #[test]
    fn an_owned_exposure_good_stays_whole() {
        let mut kind = good(1, 1.0);
        kind.tags.insert(GoodTag::Exposure);
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, kind);
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(1, FirmPRow::new().with_quantity(10.0));
        firm.decay_goods(&factuals);
        near(firm.property[&1].quantity, 10.0);
        near(firm.property[&1].lost, 0.0);
    }

    #[test]
    fn rot_credits_the_decay_result_without_marking_it_fresh() {
        let mut kind = good(1, 1.0);
        kind.decay_result.insert(2, 0.5);
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, kind);
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(1, FirmPRow::new().with_quantity(4.0));
        firm.decay_goods(&factuals);
        near(firm.property[&1].quantity, 0.0);
        near(firm.property[&1].lost, 4.0);
        near(firm.property[&2].quantity, 2.0);
        near(firm.property[&2].fresh, 0.0);
        near(firm.property[&2].produced, 0.0);
    }

    #[test]
    fn offers_reserve_inputs_and_list_only_output() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        factuals.goods.insert(COIN, good(COIN, 0.0));
        factuals.processes.insert(1, mill(3.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(4.0));
        firm.property.insert(OUTPUT, FirmPRow::new().with_quantity(5.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(2.0));
        firm.add_production_line(ProductionLine {
            process: 1,
            target: Some(2.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let offers = firm.post_sale_offers(&factuals);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].seller, crate::game::actor::Actor::Firm(1));
        assert_eq!(offers[0].good, OUTPUT);
        // Nothing was made yesterday, so a tenth of the 5 held is 0.5, which
        // is under a whole unit, so one unit is offered.
        near(offers[0].amount, 1.0);
        near(firm.property[&INPUT].reserve, 2.0);
        near(firm.property[&OUTPUT].reserve, 0.0);
        near(firm.property[&COIN].reserve, 0.0);

        firm.dead = true;
        assert!(firm.post_sale_offers(&factuals).is_empty());
    }

    #[test]
    fn offers_the_last_output_and_a_share_of_held_stock() {
        // Three made yesterday are offered, and a tenth of the other two.
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        factuals.processes.insert(1, mill(3.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(
            OUTPUT,
            FirmPRow {
                quantity: 5.0,
                made: 3.0,
                ..FirmPRow::default()
            },
        );
        firm.add_production_line(ProductionLine {
            process: 1,
            target: Some(0.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let offers = firm.post_sale_offers(&factuals);
        assert_eq!(offers.len(), 1);
        near(offers[0].amount, 3.2);

        // More made than is on hand offers only what is on hand.
        firm.property.get_mut(&OUTPUT).unwrap().made = 9.0;
        near(firm.post_sale_offers(&factuals)[0].amount, 5.0);

        // A day that made nothing still offers the usual sales of 2 from stock.
        let row = firm.property.get_mut(&OUTPUT).unwrap();
        row.made = 0.0;
        row.sold_avg = Some(2.0);
        near(firm.post_sale_offers(&factuals)[0].amount, 2.0);
        // A day with a run keeps the share rule: 1 made and a tenth of the other 4.
        firm.property.get_mut(&OUTPUT).unwrap().made = 1.0;
        near(firm.post_sale_offers(&factuals)[0].amount, 1.4);
        // A fraction made on a stock of 5 lists one whole unit, not 0.2 plus a tenth.
        firm.property.get_mut(&OUTPUT).unwrap().made = 0.2;
        near(firm.post_sale_offers(&factuals)[0].amount, 1.0);
        // Under a whole unit on hand, nothing a buyer could take is listed beyond it.
        let row = firm.property.get_mut(&OUTPUT).unwrap();
        row.quantity = 0.6;
        row.made = 0.6;
        near(firm.post_sale_offers(&factuals)[0].amount, 0.6);
    }

    #[test]
    fn spend_the_line_fund_on_new_lines_and_clear_it_after() {
        let line = |process| ProductionLine { process, target: None, inputs: vec![], attempted: 0.0, completed: 0.0 };
        let mut firm = Firm::new(1, "mill".into());
        firm.add_production_line(line(1));
        firm.add_production_line(line(2));
        firm.line_age.insert(2, 0);
        firm.line_fund = 5.0;
        firm.line_books.insert(1, super::LineBook { bought: 4.0, ..Default::default() });
        firm.line_books.insert(2, super::LineBook { bought: 2.0, ..Default::default() });
        let factuals = Factuals::new();
        // Only the new line's purchases come off the fund.
        firm.record_keeping(&factuals);
        assert!((firm.line_fund - 3.0).abs() < 1e-9, "{}", firm.line_fund);
        // Once no line is new, what is left goes back to the purse.
        firm.line_age.insert(2, factuals.config.firm.line_ramp_days);
        firm.record_keeping(&factuals);
        assert_eq!(firm.line_fund, 0.0);
    }

    #[test]
    fn record_keeping_keeps_the_days_output_as_made() {
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(
            OUTPUT,
            FirmPRow {
                quantity: 5.0,
                produced: 3.0,
                made: 1.0,
                ..FirmPRow::default()
            },
        );
        firm.record_keeping(&Factuals::new());
        near(firm.property[&OUTPUT].made, 3.0);
        near(firm.property[&OUTPUT].produced, 0.0);
    }

    #[test]
    fn a_dead_firm_records_no_run() {
        let (mut firm, factuals) = firm_with(Some(2.0), 5.0);
        firm.production_line_at_mut(0).attempted = 2.0;
        firm.production_line_at_mut(0).completed = 2.0;
        firm.dead = true;
        firm.produce(&factuals, None);
        near(firm.production_line_at(0).attempted, 0.0);
        near(firm.production_line_at(0).completed, 0.0);
        near(firm.property[&INPUT].quantity, 5.0);
    }

    #[test]
    fn record_keeping_clears_the_day_and_leaves_stock_and_sold() {
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(
            1,
            FirmPRow {
                quantity: 4.0,
                reserve: 1.0,
                fresh: 2.0,
                lost: 0.5,
                consumed: 1.0,
                spent: 0.25,
                sold: 3.0,
                produced: 6.0,
                ..FirmPRow::default()
            },
        );
        firm.budget.input_cost = 4.0;
        firm.budget.sold_value = 9.0;
        firm.record_keeping(&Factuals::new());
        let row = &firm.property[&1];
        near(row.quantity, 4.0);
        near(row.sold, 3.0);
        near(row.reserve, 0.0);
        near(row.fresh, 0.0);
        near(row.lost, 0.0);
        near(row.consumed, 0.0);
        near(row.spent, 0.0);
        near(row.produced, 0.0);
        near(firm.budget.input_cost, 4.0);
        near(firm.budget.sold_value, 9.0);
    }

    #[test]
    fn a_run_prices_its_inputs_and_its_output() {
        let (mut firm, factuals) = firm_with(Some(2.0), 5.0);
        let mut market = Market::new(1);
        market.set_amv(INPUT, 4.0);
        market.set_amv(OUTPUT, 3.0);
        firm.produce(&factuals, Some(&market));
        near(firm.budget.input_cost, 8.0);
        near(firm.budget.output_value, 18.0);
    }
}

#[cfg(test)]
mod plan_should {
    
    use super::{buffer_days, run_step, Firm, FirmPRow, ProductionLine};
    use crate::game::config::{FIRM_MIN_LINE_TARGET, FIRM_SHRINK_AIM};
    use crate::game::good::Good;
    use crate::game::factuals::Factuals;
    use crate::game::market::{Market, MarketGood};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    const INPUT: usize = 2;
    const OUTPUT: usize = 3;
    const OTHER: usize = 4;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn line(target: Option<f64>) -> ProductionLine {
        ProductionLine {
            process: 1,
            target,
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        }
    }

    fn workshop(output: f64, input_amount: f64, target: Option<f64>) -> (Firm, Factuals) {
        let mut factuals = Factuals::new();
        // The cash runway is tested on its own, so these plans skip it.
        factuals.config.firm.growth_runway_days = 0.0;
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, input_amount, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, output, true)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property
            .insert(INPUT, FirmPRow::new().with_quantity(input_amount));
        firm.add_production_line(line(target));
        // Organic planning is tested on its own: a placeholder goal moves no
        // line and draws no other.
        firm.plan.steps = vec![crate::game::personality::FirmGoal::HorizontalIntegrate];
        (firm, factuals)
    }

    /// # Lasting
    ///
    /// Gives `firm` lasting unmet demand for its first good, ten units a
    /// day, past one run's output. Strategy grows a line only on lasting
    /// unmet demand, see [`Firm::review_strategy`], so a test of the day
    /// marks sets it first.
    fn lasting(firm: &mut Firm) {
        firm.unmet_trend = Some(10.0);
    }

    fn ran(firm: &mut Firm, attempted: f64, completed: f64, input: f64, output: f64, sold: f64) {
        let line = firm.production_line_at_mut(0);
        line.attempted = attempted;
        line.completed = completed;
        firm.budget.input_cost = input;
        firm.budget.output_value = output;
        firm.budget.sold_value = sold;
    }

    /// A workshop at 4 runs of 2 output whose good is short, with 100 coin
    /// and a market that prices input and output at 1, working the goal.
    fn goal_workshop(goal: crate::game::personality::FirmGoal) -> (Firm, Factuals, Market) {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(INPUT, 1.0);
        market.set_amv(OUTPUT, 1.0);
        market.goods.insert(OUTPUT, MarketGood::new());
        market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
        // The input is on offer, so growth can buy it.
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.plan.steps = vec![goal];
        firm.plan.elapsed = 1;
        firm.plan.check_in = 5;
        (firm, factuals, market)
    }

    /// The goal workshop with a second line: 2 runs of a recipe that turns 1
    /// input into 2 of another good, priced at `other_price`.
    fn two_line_workshop(goal: crate::game::personality::FirmGoal, other_price: f64) -> (Firm, Factuals, Market) {
        let (mut firm, mut factuals, mut market) = goal_workshop(goal);
        factuals.processes.insert(
            2,
            Process::new(2, "loom", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OTHER, 2.0, true)),
        );
        market.set_amv(OTHER, other_price);
        market.goods.insert(OTHER, MarketGood::new());
        firm.add_production_line(ProductionLine { process: 2, target: Some(2.0), inputs: vec![], attempted: 2.0, completed: 2.0 });
        (firm, factuals, market)
    }

    #[test]
    fn start_with_no_research_budget_grow_it_only_on_a_research_goal_and_hold_it() {
        use crate::game::personality::{FirmGoal, RESEARCH_GOAL_SHARE};
        let (mut firm, factuals, market) = goal_workshop(FirmGoal::Research);
        assert_eq!(Firm::new(9, "new".into()).research_budget, 0.0);
        assert_eq!(firm.research_budget, 0.0);
        assert_eq!(firm.research_focus, 1);
        // A research goal adds a fifth of the average profit, and is met at once.
        firm.profit_avg = Some(50.0);
        firm.start_goal(&factuals, Some(&market));
        near(firm.research_budget, RESEARCH_GOAL_SHARE * 50.0);
        near(firm.research_budget, 10.0);
        assert!(firm.goal_met());
        // Held from day to day while the firm can carry it.
        for _ in 0..5 {
            firm.hold_research_budget();
        }
        near(firm.research_budget, 10.0);
        // Another goal grows nothing.
        firm.plan.steps = vec![FirmGoal::SaveFor { days: 15.0 }];
        firm.start_goal(&factuals, Some(&market));
        near(firm.research_budget, 10.0);
        // Each research pick adds another fifth of the profit then.
        firm.plan.steps = vec![FirmGoal::Research];
        firm.profit_avg = Some(40.0);
        firm.start_goal(&factuals, Some(&market));
        near(firm.research_budget, 18.0);
        // No profit adds nothing.
        firm.profit_avg = Some(-3.0);
        near(firm.grow_research_budget(), 0.0);
        firm.profit_avg = None;
        near(firm.grow_research_budget(), 0.0);
        // A loss cuts it by the loss, and starving halves it.
        firm.profit_avg = Some(-3.0);
        firm.hold_research_budget();
        near(firm.research_budget, 15.0);
        firm.starve_days = 1;
        firm.hold_research_budget();
        near(firm.research_budget, 7.5);
        // A loss larger than the budget clears it.
        firm.starve_days = 0;
        firm.profit_avg = Some(-100.0);
        firm.hold_research_budget();
        assert_eq!(firm.research_budget, 0.0);
    }

    #[test]
    fn spend_research_as_a_cost_in_the_day_s_profit_and_running_cost() {
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::Research);
        firm.budget = super::FirmBudget { sold_value: 10.0, research: 4.0, ..Default::default() };
        firm.note_base_profit(&factuals, Some(&market));
        near(firm.profit_avg.expect("noted"), 6.0);
        firm.record_cost(5);
        near(*firm.costs.last().expect("recorded"), 4.0);
    }

    #[test]
    fn a_drop_goal_picks_the_least_efficient_line() {
        // The first line returns 2 per coin of input; the second 0.8.
        let (firm, factuals, market) = two_line_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate, 0.4);
        assert_eq!(firm.goal_line(&factuals, Some(&market), false), 1);
        assert_eq!(firm.goal_line(&factuals, Some(&market), true), 0);
        // The second returns 6 per coin, so the first is now the weaker.
        let (firm, factuals, market) = two_line_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate, 3.0);
        assert_eq!(firm.goal_line(&factuals, Some(&market), false), 0);
        assert_eq!(firm.goal_line(&factuals, Some(&market), true), 1);
    }

    #[test]
    fn a_drop_goal_closes_a_really_unprofitable_or_inconsistent_line_and_trims_a_weak_one() {
        use crate::game::personality::FirmGoal;
        // A return of 0.4 is under half its cost: the line closes.
        let (mut firm, mut factuals, market) = two_line_workshop(FirmGoal::DropLine { process: 2 }, 0.2);
        factuals.config.firm.line_drop_days = 10;
        firm.start_goal(&factuals, Some(&market));
        assert_eq!(firm.production_line_count(), 1);
        assert_eq!(firm.production_line_at(0).process, 1);
        assert_eq!((firm.plan.stats.closes, firm.plan.stats.trims), (1, 0));
        assert!(firm.goal_met());
        // A return of 0.8 is weak but not that: the line is trimmed to 1 run.
        let (mut firm, mut factuals, market) = two_line_workshop(FirmGoal::DropLine { process: 2 }, 0.4);
        factuals.config.firm.line_drop_days = 10;
        firm.start_goal(&factuals, Some(&market));
        assert_eq!(firm.production_line_count(), 2);
        near(firm.plan.aim, 1.0);
        assert_eq!((firm.plan.stats.closes, firm.plan.stats.trims), (0, 1));
        // The same weak line, losing 5 of the 10 days that drop it, is
        // inconsistent and closes.
        let (mut firm, mut factuals, market) = two_line_workshop(FirmGoal::DropLine { process: 2 }, 0.4);
        factuals.config.firm.line_drop_days = 10;
        firm.line_loss_days.insert(2, 5);
        firm.start_goal(&factuals, Some(&market));
        assert_eq!(firm.production_line_count(), 1);
        assert_eq!(firm.lines_dropped_loss, 1);
        // The first line is never closed, however poor: it is trimmed.
        let (mut firm, mut factuals, mut market) = two_line_workshop(FirmGoal::DropLine { process: 1 }, 3.0);
        factuals.config.firm.line_drop_days = 10;
        market.set_amv(OUTPUT, 0.1);
        firm.start_goal(&factuals, Some(&market));
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.plan.stats.trims, 1);
    }

    #[test]
    fn organic_growth_steps_a_later_line_one_run_only_while_it_may_grow() {
        // A short, paying second line steps up one run outside any goal.
        let (mut firm, factuals, mut market) = two_line_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate, 3.0);
        let row = market.goods.get_mut(&OTHER).expect("row");
        row.short_days = 1;
        row.unmet = 20.0;
        row.sought = 20.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(1).target.unwrap(), 3.0);
        // Without the cash to keep a bigger line running, it holds.
        let (mut firm, mut factuals, mut market) = two_line_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate, 3.0);
        factuals.config.firm.growth_runway_days = 10_000.0;
        let row = market.goods.get_mut(&OTHER).expect("row");
        row.short_days = 1;
        row.unmet = 20.0;
        row.sought = 20.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(1).target.unwrap(), 2.0);
    }

    #[test]
    fn open_a_new_firm_settling_with_a_save_goal() {
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.settle_save_days = 10.0;
        assert!(!firm.settling);
        firm.open_settling(&factuals);
        assert!(firm.settling);
        assert!(matches!(firm.plan.active(), Some(crate::game::personality::FirmGoal::SaveFor { days }) if (*days - 10.0).abs() < 1e-9));
        // A max age of 0 turns the phase off.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.settle_max_days = 0;
        firm.open_settling(&factuals);
        assert!(!firm.settling);
    }

    #[test]
    fn hold_a_settling_firm_s_line_where_a_settled_firm_grows() {
        // The short good that frees the line to 5 in the test above.
        let build = |settling: bool| {
            let mut market = Market::new(1);
            market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
            market.goods.insert(OUTPUT, MarketGood::new());
            market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
            market.goods.get_mut(&OUTPUT).expect("row").sought = 10.0;
            market.currencies.push(1);
            let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
            firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
            firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), sold: 4.0, ..FirmPRow::new() });
            ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
            firm.settling = settling;
            (firm, factuals, market)
        };
        let (mut firm, factuals, market) = build(false);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 5.0);
        let (mut firm, factuals, market) = build(true);
        firm.planning(&factuals, Some(&market));
        assert!(firm.settling);
        near(firm.production_line_at(0).target.unwrap(), 4.0);
        // It still shrinks: a day of no sales steps it down.
        let (mut firm, factuals, market) = build(true);
        ran(&mut firm, 4.0, 4.0, 10.0, 0.0, 0.0);
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), sold: 0.0, sold_trend: Some(0.0), made_trend: Some(8.0), ..FirmPRow::new() });
        firm.planning(&factuals, Some(&market));
        assert!(firm.production_line_at(0).target.unwrap() <= 4.0 + 1e-9);
    }

    #[test]
    fn hold_a_settling_firm_s_add_goal_and_margin_push_off() {
        // An AddLine goal that grows a settled firm from 4 to 5 leaves a
        // settling one at 4.
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::AddLine { process: 1 });
        firm.settling = true;
        firm.plan.base = 4.0;
        firm.plan.aim = 6.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 4.0);
        // A review never turns a settling firm to Grow or pushes it.
        let (mut firm, factuals, market) = pushing(10.0, 3.0);
        firm.settling = true;
        review(&mut firm, &factuals, &market);
        assert_eq!(firm.strategy.mode, super::StrategyMode::Hold);
        assert!(!firm.strategy.pushed);
        let _ = market;
    }

    #[test]
    fn draw_only_save_drop_price_and_reduce_cost_while_settling() {
        use crate::game::personality::{step_kind, Personality};
        let mut settling_kinds = crate::game::util::HashSet::default();
        let mut free_kinds = crate::game::util::HashSet::default();
        for settling in [true, false] {
            let mut market = Market::new(7);
            market.currencies.push(1);
            market.set_amv(INPUT, 1.0);
            market.set_amv(OUTPUT, 1.0);
            for day in 0..300u64 {
                market.day_seed = day;
                let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
                factuals.config.firm.settle_save_days = 10.0;
                firm.personality = Personality { aggression: 0.8, novelty: 0.8, ..Personality::default() };
                firm.settling = settling;
                firm.plan.steps.clear();
                // A finished save would limit a free firm to expansion.
                firm.review_plan(&factuals, Some(&market));
                let kind = step_kind(firm.plan.active().expect("a goal"));
                if settling { settling_kinds.insert(kind) } else { free_kinds.insert(kind) };
            }
        }
        assert!(settling_kinds.iter().all(|kind| matches!(kind, 0 | 2 | 4 | 6)), "{settling_kinds:?}");
        assert!(free_kinds.iter().any(|kind| !matches!(kind, 0 | 2 | 4 | 6)), "{free_kinds:?}");
        // A save drawn while settling is the settling save.
        assert!(settling_kinds.contains(&0));
    }

    #[test]
    fn draw_research_only_for_a_leaning_firm_with_a_target_and_never_while_settling() {
        use crate::game::personality::{step_kind, Personality};
        use crate::game::tech::Technology;
        let draws = |personality: Personality, settling: bool, with_tech: bool| -> (usize, f64) {
            let mut market = Market::new(7);
            market.currencies.push(1);
            market.set_amv(INPUT, 1.0);
            market.set_amv(OUTPUT, 1.0);
            let mut research = 0;
            let mut budget = 0.0;
            for day in 0..300u64 {
                market.day_seed = day;
                let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
                factuals.config.firm.settle_save_days = 10.0;
                if with_tech {
                    let process = firm.production_line_at(0).process;
                    factuals.processes.get_mut(&process).expect("process").categories = vec!["test".into()];
                    let tech = Technology::new(7, "tech 7", 10.0, &["test"]);
                    factuals.tech_tree.insert_techs(std::collections::BTreeMap::from([(7, tech)])).expect("tree");
                }
                firm.personality = personality;
                firm.settling = settling;
                firm.profit_avg = Some(50.0);
                firm.plan.steps.clear();
                firm.review_plan(&factuals, Some(&market));
                if step_kind(firm.plan.active().expect("a goal")) == 10 {
                    research += 1;
                    budget = firm.research_budget;
                }
            }
            (research, budget)
        };
        let keen = Personality { aggression: 1.0, novelty: 1.0, ..Personality::default() };
        let (count, budget) = draws(keen, false, true);
        assert!(count > 0, "a keen firm draws research now and then");
        assert!(count < 150, "research stays rare beside the floored goals: {count}");
        near(budget, 10.0);
        // Never while settling, with nothing to research, or with no lean.
        assert_eq!(draws(keen, true, true).0, 0);
        assert_eq!(draws(keen, false, false).0, 0);
        assert_eq!(draws(Personality { aggression: -1.0, novelty: -1.0, ..Personality::default() }, false, true).0, 0);
    }

    #[test]
    fn count_calm_days_without_chronic_input_shortages_whether_or_not_starving() {
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.settle_calm_days = 3;
        // A firm that cannot fund a run starves, and still counts calm days.
        firm.property.remove(&INPUT);
        let mut market = Market::new(1);
        market.currencies.push(1);
        for _ in 0..3 {
            firm.planning(&factuals, Some(&market));
        }
        assert!(firm.starve_days > 0);
        assert_eq!(firm.calm_days, 3);
        // A chronic input shortage starts the count over.
        firm.chronic.insert(0, vec![INPUT]);
        firm.planning(&factuals, Some(&market));
        assert_eq!(firm.calm_days, 0);
    }

    #[test]
    fn settle_in_only_when_old_calm_earning_selling_and_funded() {
        let ready = || {
            let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
            firm.age = 30;
            firm.calm_days = 10;
            firm.margins = vec![1.0, 2.0];
            firm.settling = true;
            (firm, factuals)
        };
        let (firm, factuals) = ready();
        assert!(firm.settled(None, &factuals));
        let (mut firm, factuals) = ready();
        firm.age = 29;
        assert!(!firm.settled(None, &factuals));
        let (mut firm, factuals) = ready();
        firm.calm_days = 9;
        assert!(!firm.settled(None, &factuals));
        let (mut firm, factuals) = ready();
        firm.margins = vec![-1.0, 0.5];
        assert!(!firm.settled(None, &factuals));
        let (mut firm, factuals) = ready();
        firm.margins.clear();
        assert!(!firm.settled(None, &factuals));
        // Sold trend under the share of the made trend.
        let (mut firm, factuals) = ready();
        firm.property.insert(OUTPUT, FirmPRow { sold_trend: Some(1.0), made_trend: Some(10.0), ..FirmPRow::new() });
        assert!(!firm.settled(None, &factuals));
        // Coin short of the reserve and the fund.
        let (mut firm, factuals) = ready();
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(INPUT, 1.0);
        market.set_amv(OUTPUT, 1.0);
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.remove(&INPUT);
        firm.reserve_target = 60.0;
        firm.plan.fund = 40.0;
        assert!(firm.settled(Some(&market), &factuals));
        firm.plan.fund = 41.0;
        assert!(!firm.settled(Some(&market), &factuals));
    }

    #[test]
    fn end_settling_at_the_max_age_even_for_a_losing_firm_and_never_shield_it() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.settling = true;
        firm.margins = vec![-5.0];
        firm.age = factuals.config.firm.settle_max_days - 1;
        firm.update_settling(None, &factuals);
        assert!(firm.settling);
        firm.age += 1;
        firm.update_settling(None, &factuals);
        assert!(!firm.settling);
        // A settling firm that cannot fund a run still starves to death.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.remove(&INPUT);
        firm.settling = true;
        let mut market = Market::new(1);
        market.currencies.push(1);
        for _ in 0..super::STARVE_DAYS {
            firm.planning(&factuals, Some(&market));
        }
        assert!(firm.is_dead());
    }

    #[test]
    fn grow_a_line_only_with_coin_above_the_reserve_and_inputs_to_be_had() {
        // Four runs to five spend one more input a day at 1, so five days
        // need 5 coin above the reserve.
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate);
        let mill = factuals.processes[&1].clone();
        let purse = crate::game::pop::firm_purse(&firm, &market, &factuals);
        firm.reserve_target = purse - 5.0;
        assert!(firm.expansion_funded(&mill, 4.0, 5.0, Some(&market), &factuals));
        firm.reserve_target = purse - 4.9;
        assert!(!firm.expansion_funded(&mill, 4.0, 5.0, Some(&market), &factuals));
        // No growth always passes.
        assert!(firm.expansion_funded(&mill, 4.0, 4.0, Some(&market), &factuals));
        // An input nobody offers, makes or works blocks growth whatever the
        // coin, unless the firm already holds enough for the runs.
        firm.reserve_target = 0.0;
        let mut bare = market.clone();
        bare.goods.remove(&INPUT);
        assert!(!firm.expansion_funded(&mill, 4.0, 5.0, Some(&bare), &factuals));
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
        assert!(firm.expansion_funded(&mill, 4.0, 5.0, Some(&bare), &factuals));
    }

    #[test]
    fn an_add_goal_does_not_grow_a_line_the_firm_cannot_fund() {
        // The add goal of the test below would plan 5, but every coin is
        // the reserve's, so the line holds at 4.
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::AddLine { process: 1 });
        firm.plan.base = 4.0;
        firm.plan.aim = 6.0;
        firm.reserve_target = 1000.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        assert!(firm.production_line_at(0).target.unwrap() <= 4.0 + 1e-9, "{:?}", firm.production_line_at(0).target);
    }

    #[test]
    fn an_add_goal_grows_its_line_and_the_day_s_steps_do_not_undo_it() {
        // Two marks hold an organic line at 4. The add goal aims at 6 and
        // steps one run from where the day started, so the line plans 5.
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::AddLine { process: 1 });
        firm.plan.base = 4.0;
        firm.plan.aim = 6.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 5.0);
        // A line whose recipe does not pay is not grown by the goal.
        let (mut firm, factuals, mut market) = goal_workshop(crate::game::personality::FirmGoal::AddLine { process: 1 });
        market.set_amv(OUTPUT, 0.1);
        firm.plan.base = 4.0;
        firm.plan.aim = 6.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        assert!(firm.production_line_at(0).target.unwrap() <= 4.0 + 1e-9);
    }

    #[test]
    fn an_add_goal_works_the_line_with_the_best_margin() {
        let (mut firm, mut factuals, mut market) = goal_workshop(crate::game::personality::FirmGoal::Buyback);
        factuals.processes.insert(
            2,
            Process::new(2, "press", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OTHER, 2.0, true)),
        );
        market.set_amv(OTHER, 5.0);
        firm.add_production_line(ProductionLine { process: 2, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        assert_eq!(firm.goal_line(&factuals, Some(&market), true), 1);
        assert_eq!(firm.goal_line(&factuals, Some(&market), false), 0);
    }

    #[test]
    fn a_drop_goal_steps_its_line_down_and_is_met_at_its_aim() {
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::DropLine { process: 1 });
        firm.plan.base = 4.0;
        firm.plan.aim = 3.0;
        assert!(!firm.goal_met());
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 14.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 3.0);
        assert!(firm.goal_met());
    }

    #[test]
    fn a_save_goal_funds_only_from_coin_above_the_reserve() {
        // Fifteen days of a cost of 2 is 30, at a pace of 30/40 a day; 1.5
        // times that is 1.125. Coin of 60 over a reserve of 50 has room.
        let (mut firm, _, market) = goal_workshop(crate::game::personality::FirmGoal::SaveFor { days: 15.0 });
        firm.costs = vec![2.0];
        firm.reserve_target = 50.0;
        firm.property.insert(1, FirmPRow::new().with_quantity(60.0));
        firm.fund_goal(Some(&market));
        near(firm.plan.fund, 1.125);
        // Under the reserve nothing is added.
        firm.property.insert(1, FirmPRow::new().with_quantity(40.0));
        firm.fund_goal(Some(&market));
        near(firm.plan.fund, 1.125);
        // The fund is never more than the coin held.
        firm.property.insert(1, FirmPRow::new().with_quantity(0.5));
        firm.fund_goal(Some(&market));
        near(firm.plan.fund, 0.5);
    }

    #[test]
    fn a_goal_half_way_and_half_behind_pace_is_dropped_at_its_check_in() {
        // A save of 30 over 40 days expects 15 by day 20. A fund of 5 is
        // more than 50% behind, so a new goal is drawn and the clock resets.
        let (mut firm, factuals, _) = goal_workshop(crate::game::personality::FirmGoal::SaveFor { days: 15.0 });
        firm.costs = vec![2.0];
        firm.plan.elapsed = 19;
        firm.plan.check_in = 1;
        firm.plan.fund = 5.0;
        firm.review_plan(&factuals, None);
        assert_eq!(firm.plan.elapsed, 0);
        // A fund of 10 is on pace, so the goal is kept.
        let (mut firm, factuals, _) = goal_workshop(crate::game::personality::FirmGoal::SaveFor { days: 15.0 });
        firm.costs = vec![2.0];
        firm.plan.elapsed = 19;
        firm.plan.check_in = 1;
        firm.plan.fund = 10.0;
        firm.review_plan(&factuals, None);
        assert_eq!(firm.plan.elapsed, 20);
    }

    #[test]
    fn reduce_cost_is_met_when_return_on_cost_rises_and_cuts_its_bid_once() {
        let (mut firm, _, mut market) = goal_workshop(crate::game::personality::FirmGoal::ReduceCost { process: 1, input: INPUT });
        market.set_amv(INPUT, 2.0);
        firm.costs = vec![10.0];
        firm.budget.sold_value = 10.0;
        firm.start_goal(&Factuals::new(), Some(&market));
        near(firm.plan.base, 1.0);
        near(firm.deal.bid_abs[&INPUT], 1.94);
        assert!(!firm.goal_met());
        // The deal layer moves the bid after; the goal does not reset it.
        firm.deal.bid_abs.insert(INPUT, 2.1);
        firm.execute_plan(&Factuals::new(), Some(&market));
        near(firm.deal.bid_abs[&INPUT], 2.1);
        // Sales of 11 on the same cost lift return on cost 10%.
        firm.budget.sold_value = 11.0;
        assert!(firm.goal_met());
    }

    #[test]
    fn a_price_goal_is_met_only_on_a_sale_near_its_aim() {
        let (mut firm, _, market) = goal_workshop(crate::game::personality::FirmGoal::PriceTarget { good: OUTPUT, target: 2.0 });
        firm.start_goal(&Factuals::new(), Some(&market));
        near(firm.plan.aim, 2.1);
        near(firm.deal.ask_abs[&OUTPUT], 2.1);
        // The ask is at the aim, but nothing sold.
        assert!(!firm.goal_met());
        firm.property.insert(OUTPUT, FirmPRow { sold: 3.0, ..FirmPRow::new() });
        assert!(firm.goal_met());
        // A sale after the ask fell well under the aim does not count.
        firm.deal.ask_abs.insert(OUTPUT, 1.5);
        assert!(!firm.goal_met());
    }

    #[test]
    fn a_sales_goal_keeps_the_stock_reserve_and_eases_the_ask_once() {
        let (mut firm, _, market) = goal_workshop(crate::game::personality::FirmGoal::SalesTarget { good: OUTPUT, per_day: 10.0 });
        firm.property.insert(OUTPUT, FirmPRow { quantity: 8.0, reserve: 5.0, ..FirmPRow::new() });
        firm.start_goal(&Factuals::new(), Some(&market));
        near(firm.deal.ask_abs[&OUTPUT], 0.95);
        firm.deal.ask_abs.insert(OUTPUT, 1.2);
        for _ in 0..3 {
            firm.execute_plan(&Factuals::new(), Some(&market));
        }
        near(firm.property[&OUTPUT].reserve, 5.0);
        near(firm.deal.ask_abs[&OUTPUT], 1.2);
    }

    #[test]
    fn cost_the_planned_runs_at_market_prices() {
        // Four runs of the mill spend 3 input each at a price of 2: 24. With
        // no target the line plans what it attempted, at least the floor.
        let (mut firm, factuals) = workshop(2.0, 3.0, Some(4.0));
        let mut market = Market::new(1);
        market.set_amv(INPUT, 2.0);
        near(firm.planned_input_cost(&factuals, &market, 1.0), 24.0);
        firm.production_line_at_mut(0).target = None;
        firm.production_line_at_mut(0).attempted = 0.5;
        near(firm.planned_input_cost(&factuals, &market, 1.0), 6.0);
    }

    fn orders(firm: &mut Firm, factuals: &Factuals, days: usize) -> Vec<f64> {
        (0..days)
            .map(|_| {
                firm.plan_batches(factuals, None);
                firm.batch_runs[&0]
            })
            .collect()
    }

    #[test]
    fn a_quarter_run_plan_runs_one_whole_run_every_four_days() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.25));
        let runs = orders(&mut firm, &factuals, 8);
        assert_eq!(runs, vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        // Whole runs are ordered, and the line shops and runs the order.
        firm.batch_runs.insert(0, 1.0);
        near(firm.run_target(0).unwrap(), 1.0);
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(1.0));
        firm.produce(&factuals, None);
        near(firm.production_line_at(0).attempted, 1.0);
        near(firm.production_line_at(0).completed, 1.0);
    }

    #[test]
    fn a_resting_day_orders_no_run() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.25));
        firm.batch_runs.insert(0, 0.0);
        assert!(firm.is_resting(0));
        firm.produce(&factuals, None);
        near(firm.production_line_at(0).attempted, 0.0);
        near(firm.property[&INPUT].quantity, 1.0);
    }

    #[test]
    fn a_plan_too_small_for_a_run_a_span_makes_a_part_of_one() {
        // A tenth of a run a day is 0.4 of a run over the 4 day span.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.1));
        let runs = orders(&mut firm, &factuals, 4);
        near(runs[3], 0.4);
        assert!(runs[..3].iter().all(|&runs| runs == 0.0));
        near(firm.batch_tally[&0], 0.0);
    }

    #[test]
    fn a_rotting_good_runs_a_batch_every_day() {
        // At 10% rot a day the span is one day, so the quarter run plan makes
        // a quarter of a run daily and nothing sits for four days to rot.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        let rotting = Good {
            id: OUTPUT,
            name: "out".into(),
            class: None,
            decay_rate: 0.1,
            wear_rate: 0.0,
            decay_result: crate::game::util::HashMap::default(),
            mass: 1.0,
            volume: 1.0,
            tags: crate::game::util::HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        };
        factuals.goods.insert(OUTPUT, rotting);
        let runs = orders(&mut firm, &factuals, 3);
        for runs in runs {
            near(runs, 0.25);
        }
    }

    #[test]
    fn a_line_needing_an_input_that_rots_in_a_day_runs_its_part_every_day() {
        // Labor rots in a day, so it cannot be saved up for a batch: the
        // quarter run plan orders no batch and runs a quarter of a run daily
        // on what the firm can get.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        let labor = Good {
            id: INPUT,
            name: "labor".into(),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: crate::game::util::HashMap::default(),
            mass: 0.0,
            volume: 0.0,
            tags: crate::game::util::HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        };
        factuals.goods.insert(INPUT, labor);
        assert!(crate::game::firm::needs_daily_input(&factuals.processes[&1], &factuals));
        for _ in 0..3 {
            firm.plan_batches(&factuals, None);
            assert!(firm.batch_runs.get(&0).is_none());
            assert!(!firm.is_resting(0));
            near(firm.run_target(0).unwrap(), 0.25);
        }
        // An input that keeps still batches.
        factuals.goods.get_mut(&INPUT).unwrap().decay_rate = 0.5;
        assert!(!crate::game::firm::needs_daily_input(&factuals.processes[&1], &factuals));
        firm.plan_batches(&factuals, None);
        assert!(firm.batch_runs.contains_key(&0));
    }

    /// Makes the workshop's input rot in a day, as labor does.
    fn rot_input(factuals: &mut Factuals) {
        let labor = Good {
            id: INPUT,
            name: "labor".into(),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: crate::game::util::HashMap::default(),
            mass: 0.0,
            volume: 0.0,
            tags: crate::game::util::HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        };
        factuals.goods.insert(INPUT, labor);
    }

    #[test]
    fn carry_what_a_daily_line_missed_into_tomorrow_s_order() {
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        rot_input(&mut factuals);
        // Ordered a quarter run and finished none: tomorrow's order is the
        // quarter plus the quarter missed.
        ran(&mut firm, 0.25, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 0.25);
        near(firm.run_target(0).unwrap(), 0.5);
        assert!(!firm.is_resting(0));
        // It finished only part of that order: the part left carries.
        ran(&mut firm, 0.5, 0.3, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 0.2);
        near(firm.run_target(0).unwrap(), 0.45);
        // A line that finished its order carries nothing and has no order.
        ran(&mut firm, 0.45, 0.45, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        assert!(firm.catch_up.is_empty());
        assert!(firm.batch_runs.get(&0).is_none());
        near(firm.run_target(0).unwrap(), 0.25);
    }

    #[test]
    fn hold_the_backlog_of_a_daily_line_to_its_cap_and_mark_it_chronic() {
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        rot_input(&mut factuals);
        // Three runs missed against a quarter a day: the backlog holds 7 days,
        // 1.75, and one day's order adds 2.5 days, 0.625.
        ran(&mut firm, 3.0, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 1.75);
        near(firm.catch_up_order[&0], 0.625);
        near(firm.run_target(0).unwrap(), 0.875);
        // At its cap the line is chronically short of its input.
        assert_eq!(firm.chronic[&0], vec![INPUT]);
        assert!(firm.chronic_inputs().contains(&INPUT));
        // It finished the order: the backlog falls by the catch-up, still over
        // half the cap, so the mark stays.
        ran(&mut firm, 0.875, 0.875, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 1.125);
        assert!(firm.chronic.contains_key(&0));
        // Under half the cap the mark clears.
        ran(&mut firm, 0.875, 0.875, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 0.5);
        assert!(firm.chronic.is_empty());
        // A backlog of 0 days keeps none.
        factuals.config.firm.backlog_days = 0.0;
        ran(&mut firm, 3.0, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        assert!(firm.catch_up.is_empty());
        assert!(firm.chronic.is_empty());
        near(firm.run_target(0).unwrap(), 0.25);
    }

    #[test]
    fn idle_a_daily_line_whose_stock_covers_sales_and_carry_nothing() {
        // Ten loaves against sales of one a day is over the four-day span, so
        // the day's order is 0 and the missed run is not made up.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        rot_input(&mut factuals);
        let mut row = FirmPRow::new().with_quantity(10.0);
        row.sold_avg = Some(1.0);
        firm.property.insert(OUTPUT, row);
        ran(&mut firm, 0.25, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        assert!(firm.is_resting(0));
        near(firm.run_target(0).unwrap(), 0.0);
        assert!(firm.catch_up.is_empty());
        // Once the stock falls under the cover, the line runs again.
        firm.property.get_mut(&OUTPUT).unwrap().quantity = 3.0;
        ran(&mut firm, 0.0, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        assert!(!firm.is_resting(0));
        near(firm.run_target(0).unwrap(), 0.25);
        // A short output runs past the cover, and carries.
        firm.property.get_mut(&OUTPUT).unwrap().quantity = 10.0;
        let mut market = Market::new(1);
        let mut short = MarketGood::new();
        short.short_days = 1;
        market.goods.insert(OUTPUT, short);
        ran(&mut firm, 0.25, 0.1, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, Some(&market));
        near(firm.run_target(0).unwrap(), 0.4);
    }

    #[test]
    fn a_stock_past_the_span_of_sales_holds_the_batch() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.25));
        let mut row = FirmPRow::new().with_quantity(10.0);
        row.sold_avg = Some(1.0);
        firm.property.insert(OUTPUT, row);
        let runs = orders(&mut firm, &factuals, 6);
        assert!(runs.iter().all(|&runs| runs == 0.0));
        // The tally waits, held at 2.
        near(firm.batch_tally[&0], 1.5);
        firm.property.get_mut(&OUTPUT).unwrap().quantity = 3.0;
        firm.plan_batches(&factuals, None);
        near(firm.batch_runs[&0], 1.0);
    }

    #[test]
    fn a_short_output_runs_its_batch_past_the_stock_cover() {
        // The same stock of 10 against sales of 1 a day holds the batch,
        // until buyers want more than is offered.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.25));
        let mut row = FirmPRow::new().with_quantity(10.0);
        row.sold_avg = Some(1.0);
        firm.property.insert(OUTPUT, row);
        orders(&mut firm, &factuals, 6);
        let mut market = Market::new(1);
        let mut short = MarketGood::new();
        short.short_days = 1;
        market.goods.insert(OUTPUT, short);
        firm.plan_batches(&factuals, Some(&market));
        near(firm.batch_runs[&0], 1.0);
        // Once offers cover the bids, the cover test holds it again.
        market.goods.get_mut(&OUTPUT).unwrap().short_days = 0;
        firm.plan_batches(&factuals, Some(&market));
        near(firm.batch_runs[&0], 0.0);
    }

    #[test]
    fn a_short_first_output_holds_its_size_on_a_day_without_marks() {
        // Nothing made or sold halves a plan with no short, as in
        // a_day_a_batch_line_idles_counts_toward_no_drop.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.5));
        let mut market = Market::new(1);
        let mut short = MarketGood::new();
        short.short_days = 3;
        market.goods.insert(OUTPUT, short);
        assert!(super::output_short(&factuals.processes[&1], Some(&market)));
        firm.planning(&factuals, Some(&market));
        assert!(firm.production_line_at(0).target.unwrap() >= 0.5 - 1e-9, "{:?}", firm.production_line_at(0).target);
        market.goods.get_mut(&OUTPUT).unwrap().short_days = 0;
        assert!(!super::output_short(&factuals.processes[&1], Some(&market)));
    }

    #[test]
    fn count_the_days_a_firm_neither_makes_nor_sells_its_output() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(1.0));
        assert!(firm.supplies(&factuals, OUTPUT, 2));
        firm.record_keeping(&factuals);
        assert_eq!(firm.quiet_days[&OUTPUT], 1);
        assert!(firm.supplies(&factuals, OUTPUT, 2));
        firm.record_keeping(&factuals);
        assert_eq!(firm.quiet_days[&OUTPUT], 2);
        assert!(!firm.supplies(&factuals, OUTPUT, 2));
        // A sale starts the count over.
        firm.property.insert(OUTPUT, FirmPRow::new());
        firm.property.get_mut(&OUTPUT).unwrap().sold = 1.0;
        firm.record_keeping(&factuals);
        assert_eq!(firm.quiet_days[&OUTPUT], 0);
        assert!(firm.supplies(&factuals, OUTPUT, 2));
        assert!(!firm.supplies(&factuals, INPUT, 2));
    }

    #[test]
    fn a_recipe_worth_more_than_its_inputs_pays() {
        // Two output at 1 against one input at 1.5 clears; at 2.5 it does not.
        let (_, factuals) = workshop(2.0, 1.0, Some(1.0));
        let mut market = Market::new(1);
        market.set_amv(OUTPUT, 1.0);
        market.set_amv(INPUT, 1.5);
        assert!(super::recipe_pays(&factuals.processes[&1], Some(&market), &factuals));
        market.set_amv(INPUT, 2.5);
        assert!(!super::recipe_pays(&factuals.processes[&1], Some(&market), &factuals));
    }

    #[test]
    fn a_line_at_a_run_or_more_does_not_batch() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(1.0));
        firm.plan_batches(&factuals, None);
        assert!(firm.batch_runs.is_empty());
        near(firm.run_target(0).unwrap(), 1.0);
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        factuals.config.firm.batch_days = 0.0;
        firm.plan_batches(&factuals, None);
        assert!(firm.batch_runs.is_empty());
    }

    #[test]
    fn a_day_a_batch_line_idles_counts_toward_no_drop() {
        // Nothing sold or made, which earns no mark and would halve the plan
        // on a day the line was meant to run. A resting day holds it.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.5));
        firm.batch_runs.insert(0, 0.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 0.5);
        assert!(!firm.is_dead());
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.5));
        firm.planning(&factuals, None);
        assert!(firm.production_line_at(0).target.unwrap() < 0.5);
    }

    #[test]
    fn three_marks_add_one_and_two_marks_hold() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 5.0);
        assert!(!firm.is_dead());

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 0.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 0.5, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.4, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0);
    }

    #[test]
    fn hold_each_line_to_recent_sales() {
        // Three marks would make 5, but sales average 4 a day. With a tenth
        // of headroom that is 4.4 units, 2.2 runs of 2.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 2.2);

        // A line with no target takes the demand target.
        let (mut firm, factuals) = workshop(2.0, 1.0, None);
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), ..FirmPRow::new() });
        firm.econ_modules.push(crate::game::econ_module::EconomicModule::new_production(line(None)));
        firm.planning(&factuals, None);
        near(firm.production_line_at(1).target.unwrap(), 2.2);
    }

    #[test]
    fn a_profitable_firm_with_a_short_good_plans_past_its_sales() {
        // Sales of 4 would hold the line to 2.2 runs, but buyers sought more than
        // was offered and sales beat the inputs, so three marks make 5.
        let mut market = Market::new(1);
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.goods.insert(OUTPUT, MarketGood::new());
        market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
        market.goods.get_mut(&OUTPUT).expect("row").sought = 10.0;
        market.currencies.push(1);
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), sold: 4.0, ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 5.0);

        // Sales that do not cover the inputs and the owner wage keep the hold.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), sold: 4.0, ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.budget.wage = 1.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 2.2);

        // Sales of 8 miss the inputs and wage of 11, but the day's runs are
        // worth 14, so the short good still frees the line. Two marks hold 4.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), sold: 4.0, ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.budget.wage = 1.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 4.0);
    }

    #[test]
    fn unsold_stock_comes_off_the_demand_target() {
        // Sales of 4 with a tenth of headroom want 4.4 units. The three
        // units still held all come off: 1.4 units, 0.7 runs of 2.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.min_line_target = 0.0;
        let stock = FirmPRow { sold_avg: Some(4.0), quantity: 3.0, ..FirmPRow::new() };
        firm.property.insert(OUTPUT, stock.clone());
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 0.7);
        // Spread over three days, the stock takes 1 off: 1.7 runs.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.min_line_target = 0.0;
        factuals.config.firm.unsold_stock_days = 3.0;
        firm.property.insert(OUTPUT, stock);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 1.7);
    }

    #[test]
    fn a_decaying_output_keeps_a_buffer_of_sales() {
        // The output loses a tenth a day, so at the default keep share it
        // holds one day of sales: 4 units. The 3 held are 1 short of that,
        // so the line makes 4.4 plus 1, 2.7 runs of 2.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.min_line_target = 0.0;
        let rots = Good {
            id: OUTPUT,
            name: "bread".into(),
            class: None,
            decay_rate: 0.1,
            wear_rate: 0.0,
            decay_result: crate::game::util::HashMap::default(),
            mass: 1.0,
            volume: 1.0,
            tags: crate::game::util::HashSet::default(),
            categories: vec![],
            storage: Default::default(),
        };
        factuals.goods.insert(OUTPUT, rots);
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), quantity: 3.0, ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 2.7);
    }

    #[test]
    fn buffer_days_follow_the_decay_rate() {
        near(buffer_days(0.1, 0.9, 7.0), 1.0);
        // Slower rot keeps more days, up to the cap.
        assert!(buffer_days(0.02, 0.9, 7.0) > 5.0);
        near(buffer_days(0.001, 0.9, 7.0), 7.0);
        near(buffer_days(0.0, 0.9, 7.0), 7.0);
        // A good gone by night, or a keep share of 1, holds none.
        near(buffer_days(1.0, 0.9, 7.0), 0.0);
        near(buffer_days(0.1, 1.0, 7.0), 0.0);
    }

    #[test]
    fn hold_runs_to_what_the_purse_buys_after_the_wage() {
        // Three marks make 5. Five coins less one day of a 2 coin wage
        // leave 3, and each run needs one input at a price of 1.
        let mut market = Market::new(1);
        market.currencies.push(1);
        // The input is on offer, so growth can buy it, see [`Firm::expansion_funded`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.remove(&INPUT);
        firm.property.insert(1, FirmPRow::new().with_quantity(5.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 15.0);
        firm.budget.wage = 2.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 3.0);

        // With no wage kept back the five coins buy all five runs.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.wage_reserve_days = 0.0;
        firm.property.remove(&INPUT);
        firm.property.insert(1, FirmPRow::new().with_quantity(5.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 15.0);
        firm.budget.wage = 2.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 5.0);
    }

    #[test]
    fn grow_only_after_selling_what_it_makes() {
        // Three marks would make 5. Sales averaging half of output hold 4;
        // sales of nine tenths of output let the line grow.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(
            OUTPUT,
            FirmPRow { sold_trend: Some(4.0), made_trend: Some(8.0), ..FirmPRow::new() },
        );
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, None);
        // Poor sell-through alone holds; shrink needs zero marks too.
        near(firm.production_line_at(0).target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(
            OUTPUT,
            FirmPRow { sold_trend: Some(7.2), made_trend: Some(8.0), ..FirmPRow::new() },
        );
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 5.0);
    }

    #[test]
    fn a_falling_output_price_holds_a_firm_that_would_grow() {
        // Steady sales would grow. A falling output price holds instead.
        let mut market = Market::new(1);
        market.goods.insert(OUTPUT, MarketGood { price_trend: -0.02, ..MarketGood::new() });
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        let process = factuals.get_process(firm.production_line_at(0).process).unwrap().clone();
        firm.property.insert(
            OUTPUT,
            FirmPRow { sold_trend: Some(7.2), made_trend: Some(8.0), ..FirmPRow::new() },
        );
        firm.review_strategy(7, 14.0, 3, 4.0, &process, Some(&market), &factuals);
        assert_eq!(firm.strategy.mode, super::StrategyMode::Hold);
        near(firm.strategy.lines[0].target_runs, 4.0);
    }

    /// A workshop whose output sells at `price` against an input of 1, with
    /// sales trailing output and `unmet` units a day of lasting unmet demand.
    fn pushing(price: f64, unmet: f64) -> (Firm, Factuals, Market) {
        let mut market = Market::new(1);
        market.set_amv(INPUT, 1.0);
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.set_amv(OUTPUT, price);
        market.goods.insert(OUTPUT, MarketGood::new());
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        // The push is off by default, so these tests turn it on.
        factuals.config.firm.margin_push_max = 0.15;
        firm.property.insert(
            OUTPUT,
            FirmPRow { sold_trend: Some(4.0), made_trend: Some(8.0), ..FirmPRow::new() },
        );
        firm.unmet_trend = Some(unmet);
        (firm, factuals, market)
    }

    fn review(firm: &mut Firm, factuals: &Factuals, market: &Market) {
        let process = factuals.get_process(firm.production_line_at(0).process).unwrap().clone();
        firm.review_strategy(7, 14.0, 3, 4.0, &process, Some(market), factuals);
    }

    #[test]
    fn push_a_big_margin_line_with_lasting_unmet_demand_though_its_sales_trail() {
        // A run of 2 sells for 20 against an input of 1: a margin of 1900%,
        // past the 200% the push asks for.
        // Unmet demand of 3 a day is 1.5 runs of 2, so the push is 0.05 a
        // run, 0.075, and the line grows from 4 to 4.3 although it sold only
        // half of what it made.
        let (mut firm, factuals, market) = pushing(10.0, 3.0);
        review(&mut firm, &factuals, &market);
        assert_eq!(firm.strategy.mode, super::StrategyMode::Grow);
        near(firm.strategy.lines[0].target_runs, 4.3);
        assert!(firm.strategy.pushed);
        assert_eq!((firm.strategy.reviews, firm.strategy.pushes), (1, 1));
        // Without the push the same firm holds.
        let (mut firm, mut factuals, market) = pushing(10.0, 3.0);
        factuals.config.firm.margin_push_max = 0.0;
        review(&mut firm, &factuals, &market);
        assert_eq!(firm.strategy.mode, super::StrategyMode::Hold);
        near(firm.strategy.lines[0].target_runs, 4.0);
        assert!(!firm.strategy.pushed);
        assert_eq!((firm.strategy.reviews, firm.strategy.pushes), (1, 0));
    }

    #[test]
    fn leave_the_push_off_until_it_is_switched_on() {
        // The default `firm.margin_push_max` is 0: a line that would be pushed
        // with the push on gets nothing.
        let (firm, mut factuals, market) = pushing(10.0, 100.0);
        let process = factuals.get_process(1).unwrap().clone();
        near(firm.margin_push(&process, Some(&market), &factuals), 0.15);
        factuals.config.firm.margin_push_max = crate::game::config::FIRM_MARGIN_PUSH_MAX;
        near(crate::game::config::FIRM_MARGIN_PUSH_MAX, 0.0);
        near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        near(crate::game::config::FirmConfig::default().margin_push_max, 0.0);
    }

    #[test]
    fn hold_the_push_to_its_most_and_to_the_margin_and_the_unmet_trend() {
        // A trend of 100 would add 2.5 a run of weight, but the push stops at 0.15.
        let (firm, factuals, market) = pushing(10.0, 100.0);
        let process = factuals.get_process(1).unwrap().clone();
        near(firm.margin_push(&process, Some(&market), &factuals), 0.15);
        // No market gives nothing to price a margin with.
        near(firm.margin_push(&process, None, &factuals), 0.0);
        // A run worth 1.6 against 1 of input is a margin of 60%, under 200%.
        let (firm, factuals, market) = pushing(0.8, 3.0);
        near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        // Unmet demand of 1 a day is half a run, which is not lasting.
        let (firm, factuals, market) = pushing(10.0, 1.0);
        near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        // A falling output price is a glut, not a shortage.
        let (firm, factuals, mut market) = pushing(10.0, 3.0);
        market.goods.get_mut(&OUTPUT).unwrap().price_trend = -0.02;
        near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        // Each knob turns it off alone.
        for off in [|cfg: &mut Factuals| cfg.config.firm.margin_push_weight = 0.0, |cfg: &mut Factuals| cfg.config.firm.margin_push_max = 0.0] {
            let (firm, mut factuals, market) = pushing(10.0, 3.0);
            off(&mut factuals);
            near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        }
    }

    #[test]
    fn keep_a_pushed_line_off_its_demand_cap_and_its_loss_step_down() {
        // The firm sold little, so demand would pull its target back down.
        // The push grows it instead, and a day with no profit does not
        // take a run off it.
        let (mut firm, factuals, mut market) = pushing(10.0, 3.0);
        market.currencies.push(1);
        market.goods.get_mut(&OUTPUT).unwrap().sought = 30.0;
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        assert!(firm.strategy.pushed);
        near(firm.production_line_at(0).target.unwrap(), 4.6);
        // The same day with the push off is cut to what it sold.
        let (mut firm, mut factuals, mut market) = pushing(10.0, 3.0);
        factuals.config.firm.margin_push_max = 0.0;
        market.currencies.push(1);
        market.goods.get_mut(&OUTPUT).unwrap().sought = 30.0;
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        assert!(!firm.strategy.pushed);
        assert!(firm.production_line_at(0).target.unwrap() <= 4.0 + 1e-9);
    }

    #[test]
    fn grow_into_a_shortage_only_when_it_lasts() {
        // A short good frees the line, but one day's unmet demand of 3 moves
        // a trend of 0 to 3/7, under the 2 units a run makes, so it holds 4.
        let mut market = Market::new(1);
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.currencies.push(1);
        market.goods.insert(OUTPUT, MarketGood::new());
        market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
        market.goods.get_mut(&OUTPUT).expect("row").sought = 3.0;
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.unmet_trend = Some(0.0);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        near(firm.unmet_trend.unwrap(), 3.0 / 7.0);
        near(firm.production_line_at(0).target.unwrap(), 4.0);

        // Unmet demand that has averaged 3 a day grows the line.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.unmet_trend = Some(3.0);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 5.0);

        // Runs that have been making 4 each, not the recipe's 2, need 4
        // unmet a day, so the same 3 holds 4.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.unmet_trend = Some(3.0);
        firm.yields.insert(0, 4.0);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 4.0);
    }

    #[test]
    fn grow_only_with_coin_for_the_runway() {
        // Five runs need 5 input a day at a price of 1, plus a 1 coin wage:
        // 6 a day, 60 for ten days. 50 coins hold 4 runs; 70 grow to 5.
        let mut market = Market::new(1);
        market.currencies.push(1);
        // The input is on offer, so growth can buy it, see [`Firm::expansion_funded`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.set_amv(INPUT, 1.0);
        for (coin, runs) in [(50.0, 4.0), (70.0, 5.0)] {
            let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
            factuals.config.firm.growth_runway_days = 10.0;
            firm.property.remove(&INPUT);
            firm.property.insert(1, FirmPRow::new().with_quantity(coin));
            lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 4.0, 10.5, 10.5);
            firm.budget.wage = 1.0;
            firm.planning(&factuals, Some(&market));
            near(firm.production_line_at(0).target.unwrap(), runs);
        }
    }

    #[test]
    fn a_losing_firm_gives_up_a_run_unless_its_good_is_short() {
        // Three marks make 5, but sales of 10.5 do not cover inputs of 10
        // and a wage of 1, and buyers had enough, so the line drops to 4.
        let mut market = Market::new(1);
        market.currencies.push(1);
        // The input is on offer, so growth can buy it, see [`Firm::expansion_funded`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.goods.insert(OUTPUT, MarketGood::new());
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.budget.wage = 1.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 4.0);

        // A short good keeps the run.
        market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
        market.goods.get_mut(&OUTPUT).expect("row").sought = 10.0;
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.budget.wage = 1.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 5.0);
    }

    #[test]
    fn a_step_is_one_run_from_one_up_and_proportional_under_it() {
        // Above one run a step is 1. Under one a step up doubles the line and
        // a step down halves it, never under the minimum target.
        near(run_step(3.0, true), 1.0);
        near(run_step(3.0, false), 1.0);
        near(run_step(0.5, true), 0.5);
        near(run_step(0.5, false), 0.25);
        near(run_step(0.06, false), 0.05);
        near(run_step(0.0, true), 0.05);
    }

    #[test]
    fn a_short_good_keeps_a_firm_at_its_starting_size() {
        // Nothing sold, so the line would idle to the minimum. With the
        // output short on the market it holds at the founding target of 3.
        let mut market = Market::new(1);
        let mut row = MarketGood::new();
        row.short_days = 5;
        market.goods.insert(OUTPUT, row);
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.05));
        factuals.config.firm.found_target = 3.0;
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        ran(&mut firm, 0.05, 0.05, 0.1, 0.1, 0.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 3.0);
        // Not short, the same firm keeps the small plan.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.05));
        factuals.config.firm.found_target = 3.0;
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        ran(&mut firm, 0.05, 0.05, 0.1, 0.1, 0.0);
        firm.planning(&factuals, Some(&Market::new(1)));
        near(firm.production_line_at(0).target.unwrap(), FIRM_MIN_LINE_TARGET);
    }

    #[test]
    fn a_demand_under_one_run_plans_a_fraction() {
        // Sales of 1 with a tenth of headroom want 1.1 units, and a run
        // makes 4, so the line plans 0.275 runs, not the one it ran.
        let (mut firm, factuals) = workshop(4.0, 1.0, Some(1.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(1.0), ..FirmPRow::new() });
        ran(&mut firm, 1.0, 1.0, 2.0, 4.4, 4.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 0.275);
    }

    #[test]
    fn a_firm_that_funds_its_fraction_of_a_run_lives() {
        // A run takes 4 of the input. A firm planning a quarter run needs 1
        // and holds the coin for 1.5, so it lives. The same coin cannot pay
        // for the 4 a whole run takes, so a firm planning 2 runs dies.
        let mut market = Market::new(1);
        market.currencies.push(1);
        let price = market.price(INPUT);
        for (target, lives) in [(0.25, true), (2.0, false)] {
            let (mut firm, factuals) = workshop(2.0, 4.0, Some(target));
            firm.property.remove(&INPUT);
            firm.property.insert(1, FirmPRow::new().with_quantity(price * 1.5));
            // A firm that cannot fund a run dies after [`super::STARVE_DAYS`] such days.
            for _ in 0..super::STARVE_DAYS {
                firm.planning(&factuals, Some(&market));
            }
            assert_eq!(!firm.is_dead(), lives, "target {target}");
        }
    }

    #[test]
    fn keep_one_line_running_when_nothing_sells() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), FIRM_MIN_LINE_TARGET);

        // A firm-wide minimum of one run keeps that many.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.min_line_target = 1.0;
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 1.0);

        // Another line still working lets the first one idle.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.processes.insert(
            2,
            Process::new(2, "kiln", 0).with_output(ProcessOutput::new(OTHER, 1.0, false)),
        );
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        firm.add_production_line(ProductionLine { process: 2, ..line(Some(3.0)) });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 0.0);
        near(firm.production_line_at(1).target.unwrap(), 3.0);
    }

    #[test]
    fn average_sales_over_the_window() {
        let factuals = Factuals::new();
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(OUTPUT, FirmPRow { sold: 6.0, ..FirmPRow::new() });
        firm.record_keeping(&factuals);
        near(firm.property[&OUTPUT].sold_avg.unwrap(), 6.0);
        firm.property.get_mut(&OUTPUT).unwrap().sold = 0.0;
        firm.record_keeping(&factuals);
        // One third of the way from 6 to 0.
        near(firm.property[&OUTPUT].sold_avg.unwrap(), 4.0);
    }

    #[test]
    fn no_marks_step_down_and_stop_at_the_least_target() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        ran(&mut firm, 4.0, 0.0, 0.0, 0.0, 0.0);
        firm.planning(&factuals, None);
        // No marks shrink the line to [`FIRM_SHRINK_AIM`] of its runs.
        near(firm.production_line_at(0).target.unwrap(), 4.0 * FIRM_SHRINK_AIM);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(1.0));
        ran(&mut firm, 1.0, 0.0, 0.0, 0.0, 0.0);
        firm.planning(&factuals, None);
        // A line may plan under one run, so one run shrinks too.
        near(firm.production_line_at(0).target.unwrap(), FIRM_SHRINK_AIM);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.0));
        ran(&mut firm, 0.0, 0.0, 0.0, 0.0, 0.0);
        firm.planning(&factuals, None);
        // An idle firm keeps its first line at the least target.
        near(firm.production_line_at(0).target.unwrap(), FIRM_MIN_LINE_TARGET);
    }

    #[test]
    fn a_near_finish_counts_and_a_short_one_does_not() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 3.6, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 5.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 3.5, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0);
    }

    #[test]
    fn a_sale_has_to_clear_the_higher_bar() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 4.0, 10.0, 8.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 5.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 4.0, 10.0, 7.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 12.0, 13.0, 12.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 5.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 12.0, 13.0, 11.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 0.0, 0.0, 0.0, 5.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0 * FIRM_SHRINK_AIM);
    }

    #[test]
    fn an_open_line_plans_from_the_ask() {
        let (mut firm, factuals) = workshop(2.0, 1.0, None);
        lasting(&mut firm);
        ran(&mut firm, 1.0, 1.0, 1.0, 2.0, 0.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 1.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, None);
        lasting(&mut firm);
        ran(&mut firm, 2.0, 2.0, 1.0, 2.0, 3.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 3.0);
    }

    #[test]
    fn run_all_its_land_when_capital_is_all_a_line_needs() {
        // Rent land holds 2 land a run. 7 land is 3.5 runs, whatever the day
        // sold, while buyers want more than it makes, and a mill that also spends input is planned as before.
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 2.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(7.0));
        firm.add_production_line(line(Some(1.0)));
        ran(&mut firm, 1.0, 1.0, 0.0, 2.0, 0.0);
        // Buyers seek far more than the land makes. With no unmet demand a
        // capital line holds where it is, see [`Firm::planning`].
        let mut market = Market::new(1);
        market.goods.insert(OUTPUT, MarketGood { sought: 100.0, ..MarketGood::new() });
        firm.planning(&factuals, Some(&market));
        // Current was 1. A 2.5 gap closes a tenth, at least 1, so it steps to 2.
        near(firm.production_line_at(0).target.unwrap(), 2.0);
        let (mill, factuals) = workshop(2.0, 1.0, Some(4.0));
        assert_eq!(mill.capital_runs(&factuals.processes[&1]), None);
    }

    #[test]
    fn plan_land_runs_at_what_kept_land_yields() {
        // Unkept land yields 0.25, and upkeep listed on the line adds 3
        // shares, so a kept run yields 1. Buyers sought 5, so 5 of the 7
        // land run, not the 20 unkept runs 5 would take.
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 1.0, true, InputType::Capital, false))
                .with_input(
                    ProcessInput::new(INPUT, 0.5, true, InputType::Destroyed, true)
                        .with_optional(crate::game::process::InputEffect::Output(3.0)),
                )
                .with_output(ProcessOutput::new(OUTPUT, 0.25, false)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(7.0));
        firm.add_production_line(ProductionLine { inputs: vec![INPUT], ..line(Some(1.0)) });
        let mut market = Market::new(1);
        let mut row = MarketGood::new();
        row.sought = 5.0;
        market.goods.insert(OUTPUT, row);
        market.set_amv(OUTPUT, 1.0);
        market.set_amv(INPUT, 0.1);
        // The upkeep is on offer. An optional input nobody offers holds the
        // aim to one run past what is offered, see [`Firm::planning`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        firm.planning(&factuals, Some(&market));
        // Current was 1, aim 5. A tenth of the gap is under 1, so it steps 1.
        near(firm.production_line_at(0).target.unwrap(), 2.0);
        // Upkeep that costs more than it adds is not counted. Aim is the 7
        // land. Current is now 2, and a gap over half the aim ramps at
        // `firm.gap_step_fast`, a quarter of the 5 gap, so it steps to 3.25.
        market.set_amv(INPUT, 10.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 2.0 + 5.0 * factuals.config.firm.gap_step_fast);
    }

    #[test]
    fn hold_back_the_land_buyers_did_not_seek() {
        // Buyers sought 5 land use, so the land runs 2.5 times for 5 of it,
        // and the rest of the 7 land is held back.
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 2.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(7.0));
        firm.add_production_line(line(Some(1.0)));
        let mut market = Market::new(1);
        let mut row = MarketGood::new();
        row.sought = 5.0;
        market.goods.insert(OUTPUT, row);
        firm.planning(&factuals, Some(&market));
        // Current was 1, aim 2.5. It steps 1.
        near(firm.production_line_at(0).target.unwrap(), 2.0);
        // Half that share offers half as much. Aim is 1.25, so it steps down.
        factuals.config.firm.rent_offer_share = 0.5;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 1.25);
        // A share of 0 sets no limit. Aim is the 3.5 land. Current is 1.25,
        // so it steps 1.
        factuals.config.firm.rent_offer_share = 0.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 2.25);
    }

    #[test]
    fn plan_land_from_what_a_run_made() {
        // A run is listed to make 2 land use, but runs have been making 1,
        // so 2 runs offer the 2 buyers sought.
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 2.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(7.0));
        firm.add_production_line(line(Some(1.0)));
        firm.yields.insert(0, 1.0);
        let mut market = Market::new(1);
        let mut row = MarketGood::new();
        row.sought = 2.0;
        market.goods.insert(OUTPUT, row);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line_at(0).target.unwrap(), 2.0);
    }

    #[test]
    fn a_run_moves_the_yield_toward_what_it_made() {
        // Each run makes 2. The first day sets the yield, and a later day
        // moves a window's share of the way from a yield of 1.
        let mut factuals = Factuals::new();
        factuals.config.firm.demand_window_days = 4.0;
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 2.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(8.0));
        firm.add_production_line(line(Some(2.0)));
        firm.produce(&factuals, None);
        near(firm.yields[&0], 2.0);
        firm.yields.insert(0, 1.0);
        firm.produce(&factuals, None);
        near(firm.yields[&0], 1.25);
    }

    #[test]
    fn one_mark_holds() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 0.0, 10.0, 10.0, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0);
    }

    #[test]
    fn a_worn_tool_still_funds_the_run_and_a_missing_one_does_not() {
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(0, 5.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(9, 1.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property
            .insert(INPUT, FirmPRow::new().with_quantity(1.0));
        firm.property
            .insert(9, FirmPRow::new().with_quantity(0.5));
        firm.add_production_line(line(Some(3.0)));
        firm.planning(&factuals, None);
        assert!(!firm.is_dead());
        // With no unmet demand Strategy shrinks to [`FIRM_SHRINK_AIM`] of 3,
        // and a run step down is more than that gap, so it lands on 2.85.
        near(firm.production_line_at(0).target.unwrap(), 3.0 * FIRM_SHRINK_AIM);

        let mut broke = Firm::new(2, "broke".into());
        broke.property
            .insert(INPUT, FirmPRow::new().with_quantity(1.0));
        broke.add_production_line(line(Some(3.0)));
        for _ in 0..super::STARVE_DAYS {
            broke.planning(&factuals, None);
        }
        assert!(broke.is_dead());
        near(broke.production_line_at(0).target.unwrap(), 3.0);
    }

    #[test]
    fn a_tool_worn_to_a_trace_is_bought_again_while_the_purse_covers_it() {
        // A tool worn to a trace has a gap just under one step, so no whole tool fits it.
        // With coin, the firm buys a whole tool and lives. Without coin, it dies
        // once its grace runs out.
        let mut market = Market::new(1);
        market.currencies.push(1);
        let tool_price = market.price(9);
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(9, 1.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let traced = |coin: f64| {
            let mut firm = Firm::new(1, "mill".into());
            firm.property.insert(INPUT, FirmPRow::new().with_quantity(1.0));
            firm.property.insert(9, FirmPRow::new().with_quantity(1e-12));
            firm.property.insert(1, FirmPRow::new().with_quantity(coin));
            firm.add_production_line(line(Some(1.0)));
            firm
        };
        let mut paid = traced(tool_price * 2.0);
        paid.planning(&factuals, Some(&market));
        assert!(!paid.is_dead());

        let mut broke = traced(tool_price * 0.5);
        // It dies after failing to fund a run [`super::STARVE_DAYS`] days in a row.
        for _ in 0..super::STARVE_DAYS {
            broke.planning(&factuals, Some(&market));
        }
        assert!(broke.is_dead());
    }

    #[test]
    fn coins_fund_one_run_and_a_short_purse_does_not() {
        let mut market = Market::new(1);
        market.currencies.push(1);
        // The input is on offer, so growth can buy it, see [`Firm::expansion_funded`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(2.0));
        firm.property.remove(&INPUT);
        firm.property
            .insert(1, FirmPRow::new().with_quantity(10.0));
        lasting(&mut firm);
        ran(&mut firm, 2.0, 2.0, 1.0, 2.0, 2.0);
        firm.planning(&factuals, Some(&market));
        assert!(!firm.is_dead());
        near(firm.production_line_at(0).target.unwrap(), 3.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(2.0));
        firm.property.remove(&INPUT);
        firm.property
            .insert(1, FirmPRow::new().with_quantity(0.4));
        // It dies after failing to fund a run [`super::STARVE_DAYS`] days in a row.
        for _ in 0..super::STARVE_DAYS {
            firm.planning(&factuals, Some(&market));
        }
        assert!(firm.is_dead());
        near(firm.production_line_at(0).target.unwrap(), 2.0);
    }

    #[test]
    fn a_dead_firm_and_a_missing_process_keep_their_targets() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 1.0, 2.0, 2.0);
        firm.dead = true;
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 4.0);
        assert!(firm.is_dead());

        firm.econ_modules.push(crate::game::econ_module::EconomicModule::new_production(ProductionLine {
            process: 1,
            target: Some(7.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        }));
        firm.dead = false;
        firm.planning(&factuals, None);
        near(firm.production_line_at(0).target.unwrap(), 5.0);
        near(firm.production_line_at(1).target.unwrap(), 7.0);

        let mut idle = Firm::new(2, "idle".into());
        idle.add_production_line(ProductionLine {
            process: 99,
            target: Some(3.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        idle.planning(&factuals, None);
        near(idle.production_line_at(0).target.unwrap(), 3.0);
        assert!(!idle.is_dead());

        let mut empty = Firm::new(3, "empty".into());
        empty.planning(&factuals, None);
        assert!(!empty.has_production_lines());
        assert!(!empty.is_dead());
    }

    #[test]
    fn no_stock_and_no_market_is_dead() {
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.add_production_line(line(Some(4.0)));
        // A firm dies after it fails to fund a run [`super::STARVE_DAYS`] days in a row.
        for _ in 0..super::STARVE_DAYS {
            firm.planning(&factuals, None);
        }
        assert!(firm.is_dead());
        near(firm.production_line_at(0).target.unwrap(), 4.0);
    }
}

#[cfg(test)]
pub(crate) mod lines_should {
    use crate::game::util::{HashMap, HashSet};

    use super::{Firm, FirmPRow, ProductionLine};
    use crate::game::factuals::Factuals;
    use crate::game::good::Good;
    use crate::game::market::Market;
    use crate::game::pop::{can_fund_one, purchase_cost};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};

    pub(crate) const COIN: usize = 1;
    pub(crate) const GRAIN: usize = 2;
    pub(crate) const FLOUR: usize = 3;
    pub(crate) const BREAD: usize = 4;
    pub(crate) const MILL: usize = 5;
    pub(crate) const BAKE: usize = 6;
    const KILN: usize = 7;
    const CLAY: usize = 8;
    const BRICK: usize = 9;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn good(id: usize) -> Good {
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

    /// # Step
    ///
    /// An industrial process that turns one `input` into one `output`.
    pub(crate) fn step(id: usize, name: &str, input: usize, output: usize) -> Process {
        let mut process = Process::new(id, name, 0)
            .with_input(ProcessInput::new(input, 1.0, true, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(output, 1.0, true));
        process.process_tags.push(ProcessTag::Industrial);
        process
    }

    /// # Line
    ///
    /// A production line running `process` at `target` runs.
    pub(crate) fn line(process: usize, target: f64) -> ProductionLine {
        ProductionLine {
            process,
            target: Some(target),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        }
    }

    /// # Mill And Bakery
    ///
    /// A firm whose bakery line, listed first, bakes two loaves from two
    /// flour, and whose mill line grinds two flour from two grain. It holds
    /// 5 grain, no flour and no coin. Grain costs 1, flour 3 and bread 3.5
    /// on a market whose principal is the coin. Returns the firm, the
    /// factuals and the market.
    pub(crate) fn mill_and_bakery() -> (Firm, Factuals, Market) {
        let mut factuals = Factuals::new();
        for id in [COIN, GRAIN, FLOUR, BREAD] {
            factuals.goods.insert(id, good(id));
        }
        factuals.processes.insert(MILL, step(MILL, "mill", GRAIN, FLOUR));
        factuals.processes.insert(BAKE, step(BAKE, "bake", FLOUR, BREAD));
        let mut firm = Firm::new(1, "mill and bakery".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(5.0));
        firm.add_production_line(line(BAKE, 2.0));
        firm.add_production_line(line(MILL, 2.0));
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.set_amv(GRAIN, 1.0);
        market.set_amv(FLOUR, 3.0);
        market.set_amv(BREAD, 3.5);
        (firm, factuals, market)
    }

    #[test]
    fn step_a_line_up_faster_when_its_part_of_the_gap_is_large() {
        let (firm, factuals, mut market) = mill_and_bakery();
        let bake = factuals.processes[&BAKE].clone();
        assert_eq!(firm.gap_ratio(0, &bake, Some(&market), &factuals), 0.0);
        let slow = firm.ramp_step(0, &bake, Some(&market), &factuals);
        near(slow, super::FIRM_GAP_STEP);
        // A gap of 4 loaves a day against 2 runs of 1 is twice the output.
        let mut row = crate::game::market::MarketGood::new();
        row.unmet = 4.0;
        row.makers = 1;
        market.goods.insert(BREAD, row);
        near(firm.gap_ratio(0, &bake, Some(&market), &factuals), 2.0);
        near(firm.ramp_step(0, &bake, Some(&market), &factuals), factuals.config.firm.gap_step_fast);
        // Shared with a second maker, the ratio halves.
        market.goods.get_mut(&BREAD).unwrap().makers = 2;
        near(firm.gap_ratio(0, &bake, Some(&market), &factuals), 1.0);
    }

    #[test]
    fn run_a_supplier_line_before_the_line_that_spends_its_output() {
        let (firm, factuals, _) = mill_and_bakery();
        assert_eq!(firm.line_order(&factuals), vec![1, 0]);
        // Lines that feed each other in a loop keep their own order.
        let mut looped = factuals.clone();
        looped.processes.insert(MILL, step(MILL, "mill", BREAD, FLOUR));
        assert_eq!(firm.line_order(&looped), vec![0, 1]);
    }

    #[test]
    fn bake_with_todays_flour_and_buy_none_of_it() {
        let (mut firm, factuals, market) = mill_and_bakery();
        // The mill's two flour cover the bakery, so its runs cost nothing
        // to buy and it can run with no flour on hand and no coin.
        near(firm.own_supply(&factuals)[&FLOUR], 2.0);
        near(purchase_cost(&firm, &factuals.processes[&BAKE], &market, &factuals, 2.0), 0.0);
        assert!(can_fund_one(&firm, &factuals.processes[&BAKE], Some(&market), &factuals, 1.0));
        firm.produce(&factuals, Some(&market));
        near(firm.property[&BREAD].quantity, 2.0);
        near(firm.property[&FLOUR].quantity, 0.0);
        near(firm.property[&GRAIN].quantity, 3.0);
        near(firm.production_line_at(0).completed, 2.0);
        near(firm.production_line_at(1).completed, 2.0);
    }

    #[test]
    fn leave_stock_free_to_sell_when_a_line_makes_the_input_today() {
        // Two flour in stock are not held for the bakery, since the mill
        // makes its two, so the firm still offers some of that stock.
        let (mut firm, factuals, _) = mill_and_bakery();
        firm.property.insert(FLOUR, FirmPRow::new().with_quantity(2.0));
        let offers = firm.post_sale_offers(&factuals);
        assert!(offers.iter().any(|offer| offer.good == FLOUR && offer.amount > 0.0), "{offers:?}");
        near(firm.property[&FLOUR].reserve, 0.0);
    }

    #[test]
    fn count_own_use_as_neither_a_cost_nor_a_sale() {
        let (mut firm, factuals, market) = mill_and_bakery();
        // Only the grain is bought: two runs at 1. Three days of it need 6
        // grain past the 5 held; the flour is the mill's own.
        near(firm.planned_input_cost(&factuals, &market, 1.0), 2.0);
        near(firm.input_reserve(&factuals, &market, 1.0, 3.0), 1.0);
        firm.produce(&factuals, Some(&market));
        near(firm.budget.input_cost, 2.0);
        near(firm.budget.internal_value, 6.0);
        near(firm.budget.output_value, 7.0);
        // Selling the bread for 7 clears the grain's 2. Costing the flour
        // too would be a loss of 1.
        firm.budget.sold_value = 7.0;
        assert!(firm.made_a_profit());
    }

    #[test]
    fn drop_a_later_line_that_stays_idle() {
        let (mut firm, mut factuals, _) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 2;
        factuals.goods.insert(CLAY, good(CLAY));
        factuals.goods.insert(BRICK, good(BRICK));
        factuals.processes.insert(KILN, step(KILN, "kiln", CLAY, BRICK));
        // The mill leads, the kiln has no clay, and the bakery holds flour.
        firm.set_production_lines(vec![line(MILL, 2.0), line(KILN, 2.0), line(BAKE, 3.0)]);
        firm.property.insert(FLOUR, FirmPRow::new().with_quantity(10.0));
        firm.yields = [(0, 1.0), (1, 2.0), (2, 5.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        firm.planning(&factuals, None);
        assert_eq!(firm.production_line_count(), 3);
        assert_eq!(firm.line_idle_days.get(&KILN), Some(&1));
        firm.planning(&factuals, None);
        let processes: Vec<usize> = firm.production_lines().map(|line| line.process).collect();
        assert_eq!(processes, vec![MILL, BAKE]);
        assert!(!firm.is_dead());
        // The kiln's counts went with it. The bakery, held at its least
        // target with nothing sold, keeps counting idle days of its own.
        assert!(!firm.line_idle_days.contains_key(&KILN));
        assert_eq!(firm.yields, [(0, 1.0), (1, 5.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>());
    }

    #[test]
    fn drop_a_later_line_whose_goods_were_made_but_not_sold() {
        // The mill leads. The bakery's loaves, worth over 10 at market, are
        // made and left unsold, and its flour is the mill's own. Its share of
        // the wage is 5, so it does not pay. It is neither idle nor short of
        // funds, so only the loss counts.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 2;
        firm.set_production_lines(vec![line(MILL, 6.0), line(BAKE, 6.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.yields = [(0, 1.0), (1, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        for day in 1..=2 {
            firm.budget = super::FirmBudget::default();
            firm.budget.wage = 10.0;
            firm.produce(&factuals, Some(&market));
            let book = firm.line_books[&BAKE];
            assert!(book.made_value > 10.0 && book.bought == 0.0, "{book:?}");
            firm.planning(&factuals, Some(&market));
            if day == 1 {
                assert_eq!(firm.production_line_count(), 2);
                assert_eq!(firm.line_loss_days.get(&BAKE), Some(&1));
                assert!(firm.line_idle_days.is_empty());
            }
        }
        let processes: Vec<usize> = firm.production_lines().map(|line| line.process).collect();
        assert_eq!(processes, vec![MILL]);
        assert_eq!((firm.lines_dropped_loss, firm.lines_dropped_idle), (1, 0));
        assert_eq!(firm.yields, [(0, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>());
        assert!(!firm.is_dead());
        assert_eq!(firm.line_log.len(), 1);
        assert_eq!(firm.line_log[0].kind, super::LineEventKind::DroppedLoss);
    }

    /// The unsold bakery of
    /// [`drop_a_later_line_whose_goods_were_made_but_not_sold`] on a market
    /// whose bread row lists `makers` firms making bread, with
    /// `firm.line_drop_days` at 2, run for `days` days. Returns the firm.
    fn unsold_bakery(makers: u32, hold_days: u32, days: u32) -> Firm {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 2;
        factuals.config.firm.last_supplier_hold_days = hold_days;
        factuals.config.firm.last_supplier_burn_share = 0.10;
        firm.set_production_lines(vec![line(MILL, 6.0), line(BAKE, 6.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(500.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.yields = [(0, 1.0), (1, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        let row = crate::game::market::MarketGood { makers, firm_production: 100.0, ..crate::game::market::MarketGood::new() };
        market.goods.insert(BREAD, row);
        for _ in 0..days {
            firm.budget = super::FirmBudget::default();
            firm.budget.wage = 10.0;
            firm.produce(&factuals, Some(&market));
            firm.planning(&factuals, Some(&market));
        }
        firm
    }

    #[test]
    fn hold_the_last_supplier_at_the_least_target_instead_of_dropping_it() {
        // The bakery reaches its loss count on day 2, but no other firm
        // makes bread, so it steps down to the least target and stays.
        let firm = unsold_bakery(1, 90, 2);
        assert_eq!(firm.production_line_count(), 2);
        near(firm.production_line_at(1).target.unwrap(), crate::game::config::FIRM_MIN_TARGET);
        let held = firm.held_lines[&BAKE];
        assert_eq!(held.days, 1);
        // Its share of the wage, 5, went unpaid by sales.
        near(held.burned, 5.0);
        assert_eq!(firm.lines_dropped_loss, 0);
    }

    #[test]
    fn drop_a_held_line_once_it_burns_its_share_of_the_purse() {
        // Losing 5 a day against a burn limit of a tenth of a purse near
        // 100, it is held no more than two days and then dropped.
        let firm = unsold_bakery(1, 90, 12);
        let processes: Vec<usize> = firm.production_lines().map(|line| line.process).collect();
        assert_eq!(processes, vec![MILL]);
        // At the least target with nothing sold it also counts as idle.
        assert_eq!(firm.lines_dropped_loss + firm.lines_dropped_idle, 1);
        assert!(firm.held_lines.is_empty());
    }

    #[test]
    fn drop_a_losing_line_another_firm_also_supplies_or_with_holding_off() {
        // Another firm makes bread and made more of it than this one did.
        let shared = unsold_bakery(2, 90, 2);
        assert_eq!(shared.production_line_count(), 1);
        assert!(shared.held_lines.is_empty());
        // A hold of 0 days drops the last supplier as any other line.
        let off = unsold_bakery(1, 0, 2);
        assert_eq!(off.production_line_count(), 1);
    }

    #[test]
    fn release_a_resting_held_line_at_the_hold_limit() {
        // The bakery is held from day 2, as in
        // [`hold_the_last_supplier_at_the_least_target_instead_of_dropping_it`].
        // It then rests between batch runs every day, with no wage charged.
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 2;
        factuals.config.firm.last_supplier_hold_days = 5;
        factuals.config.firm.last_supplier_burn_share = 1.0;
        firm.set_production_lines(vec![line(MILL, 6.0), line(BAKE, 6.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(500.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.yields = [(0, 1.0), (1, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        let row = crate::game::market::MarketGood { makers: 1, firm_production: 100.0, ..crate::game::market::MarketGood::new() };
        market.goods.insert(BREAD, row);
        for _ in 0..2 {
            firm.budget = super::FirmBudget::default();
            firm.budget.wage = 10.0;
            firm.produce(&factuals, Some(&market));
            firm.planning(&factuals, Some(&market));
        }
        assert_eq!(firm.held_lines[&BAKE].days, 1);
        let mut days = 1;
        for _ in 0..10 {
            firm.batch_runs.insert(1, 0.0);
            assert!(firm.is_resting(1));
            firm.budget = super::FirmBudget::default();
            firm.planning(&factuals, Some(&market));
            if !firm.held_lines.contains_key(&BAKE) {
                break;
            }
            days += 1;
            assert_eq!(firm.held_lines[&BAKE].days, days);
        }
        // Held on 5 days in all, then dropped on the next resting day.
        assert_eq!(days, 5);
        let processes: Vec<usize> = firm.production_lines().map(|line| line.process).collect();
        assert_eq!(processes, vec![MILL]);
        assert_eq!(firm.lines_dropped_loss + firm.lines_dropped_idle, 1);
    }

    #[test]
    fn give_up_a_run_and_hold_stock_back_when_the_good_sells_below_cost() {
        // Bread at 2.5 is worth less than the 3 of flour a run spends.
        let (mut firm, factuals, mut market) = mill_and_bakery();
        market.set_amv(BREAD, 2.5);
        firm.set_production_lines(vec![line(MILL, 6.0), line(BAKE, 6.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        let mut bread = FirmPRow::new().with_quantity(40.0);
        bread.sold_avg = Some(3.0);
        firm.property.insert(BREAD, bread);
        firm.planning(&factuals, Some(&market));
        assert!(firm.below_cost.contains(&BREAD));
        assert!(firm.production_line_at(1).target.unwrap() < 6.0);
        // It offers a day of its sales, 3, not a share of its 40 loaves.
        let offers = firm.post_sale_offers(&factuals);
        let bread = offers.iter().find(|offer| offer.good == BREAD).unwrap();
        near(bread.amount, 3.0);
        // A short good is not held back.
        let (mut firm, factuals, mut market) = mill_and_bakery();
        market.set_amv(BREAD, 2.5);
        market.goods.entry(BREAD).or_default().short_days = 3;
        firm.set_production_lines(vec![line(MILL, 6.0), line(BAKE, 6.0)]);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.planning(&factuals, Some(&market));
        assert!(!firm.below_cost.contains(&BREAD));
    }

    #[test]
    fn keep_a_later_line_whose_goods_were_sold() {
        // The same bakery sells its six loaves at 3.5, so it earns 21 against
        // its share of the wage of 5 and stays.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 1;
        firm.set_production_lines(vec![line(MILL, 6.0), line(BAKE, 6.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.budget.wage = 10.0;
        firm.produce(&factuals, Some(&market));
        firm.property.get_mut(&BREAD).unwrap().sold = 6.0;
        firm.planning(&factuals, Some(&market));
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.lines_dropped_loss, 0);
    }

    #[test]
    fn count_goods_a_later_line_used_as_the_suppliers_revenue() {
        // The mill's six flour go to the bakery and none is sold, so the
        // mill earns their market value, 18, through own use. That beats
        // its grain and its share of the wage.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 1;
        firm.set_production_lines(vec![line(BAKE, 6.0), line(MILL, 6.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.budget.wage = 4.0;
        firm.produce(&factuals, Some(&market));
        let book = firm.line_books[&MILL];
        near(book.internal, 18.0);
        near(book.bought, 6.0);
        firm.planning(&factuals, Some(&market));
        assert_eq!(firm.production_line_count(), 2);
        assert_eq!(firm.lines_dropped_loss, 0);
    }

    #[test]
    fn hold_the_first_lines_next_run_before_a_later_line_is_funded() {
        // Grain costs 1 and the purse holds 3, with no grain in stock. The
        // first line, the mill, wants 2 runs and takes 2 of the purse. The
        // later kiln line wants 4 runs but has only the 1 left.
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.config.firm.wage_reserve_days = 0.0;
        factuals.goods.insert(CLAY, good(CLAY));
        factuals.goods.insert(BRICK, good(BRICK));
        factuals.processes.insert(KILN, step(KILN, "kiln", CLAY, BRICK));
        market.set_amv(CLAY, 1.0);
        firm.property.clear();
        firm.property.insert(COIN, FirmPRow::new().with_quantity(3.0));
        firm.set_production_lines(vec![line(MILL, 2.0), line(KILN, 4.0)]);
        near(firm.first_line_cost(&factuals, &market), 2.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line_at(0).target.unwrap(), 2.0);
        near(firm.production_line_at(1).target.unwrap(), 1.0);
        // A purse of 1 cannot fund both: the first line keeps what it can.
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1.0));
        firm.production_line_at_mut(0).target = Some(2.0);
        firm.production_line_at_mut(1).target = Some(4.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line_at(0).target.unwrap(), 1.0);
        near(firm.production_line_at(1).target.unwrap(), 0.0);
    }

    #[test]
    fn track_what_the_firm_sought_and_did_not_get() {
        let (mut firm, _, _) = mill_and_bakery();
        firm.day_sought.insert(FLOUR, 10.0);
        firm.day_bought.insert(FLOUR, 2.0);
        firm.note_input_gap(4.0);
        near(firm.input_shortfall(FLOUR), 0.8);
        near(firm.input_gap_units(FLOUR), 8.0);
        // A day with no bid moves the smoothed figures a quarter toward 0.
        firm.day_sought.clear();
        firm.day_bought.clear();
        firm.note_input_gap(4.0);
        near(firm.input_gap.get(&FLOUR).unwrap().0, 7.5);
        near(firm.input_gap_units(FLOUR), 6.0);
        // A good never sought has no shortfall.
        near(firm.input_shortfall(GRAIN), 0.0);
        near(firm.input_gap_units(GRAIN), 0.0);
    }

    #[test]
    fn grow_a_supplier_line_toward_what_the_lines_after_it_spend() {
        // The bakery leads at 6 runs and spends 6 flour a day, but the mill
        // behind it, which has sold nothing, runs 2. It steps up toward 6.
        let (mut firm, factuals, _) = mill_and_bakery();
        firm.set_production_lines(vec![line(BAKE, 6.0), line(MILL, 2.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.planning(&factuals, None);
        let mill = firm.production_line_at(1).target.unwrap();
        assert!(mill > 2.0 && mill <= 6.0, "{mill}");
    }

    #[test]
    fn grow_a_first_supplier_line_toward_what_the_lines_after_it_spend() {
        // The mill leads at 2 runs, the bakery spends 6 flour a day, so the
        // first line steps up too instead of waiting on sales marks.
        let (mut firm, factuals, _) = mill_and_bakery();
        firm.set_production_lines(vec![line(MILL, 2.0), line(BAKE, 6.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.planning(&factuals, None);
        let mill = firm.production_line_at(0).target.unwrap();
        assert!(mill > 2.0 && mill <= 6.0, "{mill}");
    }

    /// A mill and a kiln that both spend grain, two runs each, with `grain`
    /// on hand and plenty of coin. Returns the firm, the factuals and the
    /// market.
    fn mill_and_kiln(grain: f64) -> (Firm, Factuals, Market) {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.goods.insert(BRICK, good(BRICK));
        factuals.processes.insert(KILN, step(KILN, "kiln", GRAIN, BRICK));
        market.set_amv(BRICK, 3.0);
        firm.set_production_lines(vec![line(MILL, 2.0), line(KILN, 2.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(grain));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        (firm, factuals, market)
    }

    #[test]
    fn split_a_short_shared_input_evenly_between_the_lines() {
        // Both lines need 2 grain and only 2 is on hand, so each runs 1,
        // not the first line 2 and the second none.
        let (mut firm, factuals, market) = mill_and_kiln(2.0);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line_at(0).completed, 1.0);
        near(firm.production_line_at(1).completed, 1.0);
        near(firm.property[&FLOUR].quantity, 1.0);
        near(firm.property[&BRICK].quantity, 1.0);
        // With all 4 on hand both run in full.
        let (mut firm, factuals, market) = mill_and_kiln(4.0);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line_at(0).completed, 2.0);
        near(firm.production_line_at(1).completed, 2.0);
    }

    const WOOD_TOOL: usize = 10;
    const IRON_TOOL: usize = 11;

    /// # Tooled Mill
    ///
    /// The mill of [`mill_and_bakery`] alone at 2 runs, with a required
    /// tool slot of wood or iron tools, one a run, and grain and coin to
    /// spare. Wood is the slot's current good. Returns the firm, the
    /// factuals and the market.
    fn tooled_mill() -> (Firm, Factuals, Market) {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        for id in [WOOD_TOOL, IRON_TOOL] {
            factuals.goods.insert(id, good(id));
            market.set_amv(id, 1.0);
        }
        let tools = ProcessInput::new(WOOD_TOOL, 1.0, false, InputType::Capital, false)
            .with_bucket(vec![WOOD_TOOL, IRON_TOOL]);
        factuals.processes.insert(MILL, step(MILL, "mill", GRAIN, FLOUR).with_input(tools));
        firm.set_production_lines(vec![line(MILL, 2.0)]);
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        (firm, factuals, market)
    }

    #[test]
    fn seek_only_the_current_member_of_a_bucket_and_count_the_others_held() {
        use rand::SeedableRng;
        // With no tool the gap is two wood tools, and none of it lands on iron.
        let (mut firm, factuals, market) = tooled_mill();
        firm.reserve_inputs(&factuals);
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let book = firm.market_day(&market, &factuals, &mut Vec::new(), &mut Vec::new(), &mut [], &mut [], &mut rng);
        near(book.sought.get(&WOOD_TOOL).copied().unwrap_or(0.0), 2.0);
        assert!(!book.sought.contains_key(&IRON_TOOL), "{:?}", book.sought);
        // The firm's own input gap, read by its makers' demand, is on wood alone.
        near(firm.day_sought.get(&WOOD_TOOL).copied().unwrap_or(0.0), 2.0);
        assert!(!firm.day_sought.contains_key(&IRON_TOOL), "{:?}", firm.day_sought);
        firm.note_input_gap(1.0);
        near(firm.input_gap_units(WOOD_TOOL), 2.0);
        near(firm.input_gap_units(IRON_TOOL), 0.0);
        // Two iron tools held cover the slot, so no tool is sought, and the
        // mill runs both runs on them.
        let (mut firm, factuals, market) = tooled_mill();
        firm.property.insert(IRON_TOOL, FirmPRow::new().with_quantity(2.0));
        firm.reserve_inputs(&factuals);
        near(firm.property[&IRON_TOOL].reserve, 2.0);
        let book = firm.market_day(&market, &factuals, &mut Vec::new(), &mut Vec::new(), &mut [], &mut [], &mut rng);
        near(book.sought.get(&WOOD_TOOL).copied().unwrap_or(0.0), 0.0);
        assert!(!book.sought.contains_key(&IRON_TOOL), "{:?}", book.sought);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line_at(0).completed, 2.0);
        near(firm.property[&IRON_TOOL].used, 2.0);
    }

    #[test]
    fn count_every_member_held_for_a_required_bucket_slot() {
        // Two iron tools held cover the mill's tool slot though wood is its
        // current good, so nothing is bought, funded or missing for them.
        let (mut firm, factuals, market) = tooled_mill();
        let mill = factuals.processes[&MILL].clone();
        assert!(!super::inputs_obtainable(&mill, 2.0, Some(&firm), &market, None, &factuals));
        near(purchase_cost(&firm, &mill, &market, &factuals, 2.0), 2.0);
        firm.property.insert(IRON_TOOL, FirmPRow::new().with_quantity(2.0));
        assert!(super::inputs_obtainable(&mill, 2.0, Some(&firm), &market, None, &factuals));
        near(purchase_cost(&firm, &mill, &market, &factuals, 2.0), 0.0);
        near(purchase_cost(&firm, &mill, &market, &factuals, 3.0), 1.0);
        assert!(can_fund_one(&firm, &mill, Some(&market), &factuals, 1.0));
        // With no coin the firm funds the run only because it holds the tool.
        firm.property.insert(COIN, FirmPRow::new().with_quantity(0.0));
        assert!(can_fund_one(&firm, &mill, Some(&market), &factuals, 1.0));
        assert!(can_fund_one(&firm, &mill, None, &factuals, 1.0));
        let (mut empty, _, _) = tooled_mill();
        empty.property.insert(COIN, FirmPRow::new().with_quantity(0.0));
        assert!(!can_fund_one(&empty, &mill, Some(&market), &factuals, 1.0));
        // A process of capital alone runs as many times as every member covers.
        let tools = ProcessInput::new(WOOD_TOOL, 1.0, false, InputType::Capital, false)
            .with_bucket(vec![WOOD_TOOL, IRON_TOOL]);
        let rental = Process::new(77, "rental", 0).with_input(tools).with_output(ProcessOutput::new(FLOUR, 1.0, true));
        firm.property.insert(WOOD_TOOL, FirmPRow::new().with_quantity(1.0));
        near(firm.capital_runs(&rental).expect("capital alone"), 3.0);
        assert!(firm.capital_runs(&factuals.processes[&MILL]).is_none());
    }

    #[test]
    fn keep_a_required_bucket_slot_depreciated_and_needed_by_member() {
        let (mut firm, mut factuals, _) = tooled_mill();
        for id in [WOOD_TOOL, IRON_TOOL] {
            factuals.goods.get_mut(&id).expect("tool").decay_rate = 0.1;
        }
        // Neither member is made here, and both are the slot's capital.
        assert!(firm.is_depreciated(&factuals, WOOD_TOOL));
        assert!(firm.is_depreciated(&factuals, IRON_TOOL));
        assert!(!firm.is_depreciated(&factuals, GRAIN));
        assert!(!firm.is_own_capital(&factuals, IRON_TOOL));
        // A line that makes iron tools makes them for itself, not to depreciate.
        let forge = step(88, "forge", GRAIN, IRON_TOOL);
        factuals.processes.insert(88, forge);
        firm.add_production_line(line(88, 1.0));
        assert!(!firm.is_depreciated(&factuals, IRON_TOOL));
        assert!(firm.is_own_capital(&factuals, IRON_TOOL));
        assert!(firm.is_depreciated(&factuals, WOOD_TOOL));
        // The slot's two runs fall on wood, and on iron only past the wood held.
        near(firm.capital_need(&factuals, WOOD_TOOL), 2.0);
        near(firm.capital_need(&factuals, IRON_TOOL), 2.0);
        firm.property.insert(WOOD_TOOL, FirmPRow::new().with_quantity(1.0));
        near(firm.capital_need(&factuals, IRON_TOOL), 1.0);
        firm.property.insert(WOOD_TOOL, FirmPRow::new().with_quantity(5.0));
        near(firm.capital_need(&factuals, IRON_TOOL), 0.0);
        near(firm.capital_need(&factuals, GRAIN), 0.0);
    }

    #[test]
    fn buy_the_summed_need_of_lines_that_share_an_input() {
        // Each line needs 2 grain, so the firm bids for 4, not 2.
        let (mut firm, factuals, market) = mill_and_kiln(0.0);
        use rand::SeedableRng;
        let mut seller = crate::game::pop::Pop::new(9);
        seller.property.insert(GRAIN, crate::game::pop::PopPRow::new(20.0));
        let mut pops = vec![seller];
        let mut offers = vec![crate::game::pop::SellOffer { seller: crate::game::actor::Actor::Pop(9), good: GRAIN, amount: 20.0 }];
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let book = firm.market_day(&market, &factuals, &mut offers, &mut pops, &mut [], &mut [], &mut rng);
        let sought = book.sought.get(&GRAIN).copied().unwrap_or(0.0);
        assert!(sought >= 4.0 - 1e-9, "{sought}");
        assert!(firm.property[&GRAIN].quantity >= 4.0 - 1e-9, "{:?}", firm.property[&GRAIN]);
    }

    /// The bakery at 1 run behind a mill, with 20 bread sought past what
    /// was offered, `sold` bread a day sold on average, and `makers` live
    /// firms making bread. Returns the bakery's planned target.
    fn chase_bread(sold: Option<f64>, makers: u32) -> f64 {
        let (mut firm, factuals, market) = bread_chaser(sold, makers);
        firm.planning(&factuals, Some(&market));
        firm.production_line_at(1).target.unwrap()
    }

    /// The bakery line of [`chase_bread`]: a mill and a bakery at 1 run
    /// with plenty of coin and grain, selling `sold` bread a day into a
    /// 20 bread gap shared by `makers` makers.
    fn bread_chaser(sold: Option<f64>, makers: u32) -> (Firm, Factuals, Market) {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.config.firm.line_chase_share = 0.5;
        firm.set_production_lines(vec![line(MILL, 2.0), line(BAKE, 1.0)]);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        if let Some(sold) = sold {
            let mut bread = FirmPRow::new();
            bread.sold_avg = Some(sold);
            bread.sold_trend = Some(sold);
            bread.made_trend = Some(sold);
            firm.property.insert(BREAD, bread);
        }
        let mut bread = crate::game::market::MarketGood::new();
        bread.unmet = 20.0;
        bread.sought = 20.0;
        bread.makers = makers;
        market.goods.insert(BREAD, bread);
        market.currencies.push(COIN);
        (firm, factuals, market)
    }

    #[test]
    fn chase_the_markets_unmet_demand_only_as_far_as_the_line_sells() {
        // Half of the 20 bread gap is 10, but a line that has sold nothing
        // chases only one run's output, so it does not climb toward 10.
        let unsold = chase_bread(None, 1);
        assert!(unsold <= 1.0 + 1e-9, "{unsold}");
        // A line selling 4 bread a day chases up to 4 more, so it steps up.
        let selling = chase_bread(Some(4.0), 1);
        assert!(selling > 1.0 && selling <= 8.0, "{selling}");
    }

    #[test]
    fn split_the_chased_gap_with_the_other_makers_of_the_good() {
        // Selling 8 a day, alone it may chase 8 of its 10 share. With three
        // other bakers it chases 10 / 4 = 2.5. A day's step is at most one
        // run either way, so this reads the chase itself.
        let chased = |makers| {
            let (firm, factuals, market) = bread_chaser(Some(8.0), makers);
            firm.chase_gap(1, &factuals.processes[&BAKE], Some(&market), &factuals)
        };
        let (alone, crowded) = (chased(1), chased(4));
        assert!(crowded < alone, "{crowded} {alone}");
    }

    #[test]
    fn write_down_how_a_firm_died_and_whether_it_had_extra_lines() {
        let (mut firm, factuals, market) = mill_and_bakery();
        firm.set_production_lines(vec![line(BAKE, 2.0)]);
        firm.property.clear();
        firm.lines_added = 1;
        // It dies after failing to fund a run [`super::STARVE_DAYS`] days in a row.
        for _ in 0..super::STARVE_DAYS {
            firm.planning(&factuals, Some(&market));
        }
        assert!(firm.is_dead());
        let record = firm.death.unwrap();
        assert_eq!(record.lines, 1);
        assert_eq!(record.lines_added, 1);
        assert!(record.need > 0.0 && record.purse == 0.0, "{record:?}");
    }

    #[test]
    fn age_a_new_line_out_of_the_ramp() {
        let (mut firm, mut factuals, _) = mill_and_bakery();
        factuals.config.firm.line_ramp_days = 3;
        firm.line_age.insert(MILL, 0);
        assert!(firm.is_new_line(MILL, 3));
        assert!(!firm.is_new_line(BAKE, 3), "a line with no age is a normal one");
        firm.line_age.insert(MILL, 2);
        assert!(firm.is_new_line(MILL, 3));
        firm.line_age.insert(MILL, 3);
        assert!(!firm.is_new_line(MILL, 3));
        assert!(!firm.is_new_line(MILL, 0));
        // Planning adds a day.
        firm.line_age.insert(MILL, 0);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.planning(&factuals, None);
        assert_eq!(firm.line_age.get(&MILL), Some(&1));
    }

    #[test]
    fn take_the_new_lines_spend_and_sales_out_of_the_profit_average() {
        // The day made 10 of sales and bought 4 of inputs: a profit of 6.
        // The mill is new, bought 3 of that and sold 2 units at 3. Without
        // it the other lines cleared 6 + 3 - 6 = 3.
        let (mut firm, factuals, market) = mill_and_bakery();
        firm.line_age.insert(MILL, 0);
        firm.budget.sold_value = 10.0;
        firm.budget.input_cost = 4.0;
        firm.line_books.insert(MILL, super::LineBook { bought: 3.0, ..Default::default() });
        firm.property.insert(FLOUR, FirmPRow { sold: 2.0, ..FirmPRow::new() });
        firm.note_base_profit(&factuals, Some(&market));
        near(firm.profit_avg.unwrap(), 3.0);
        near(firm.profit_surplus(), 3.0);
        // The new line's spend today takes the same amount off the free part.
        near(firm.free_surplus(30), 0.0);
        near(firm.free_surplus(0), 3.0);
        // A loss leaves no surplus. The next day moves one window toward it.
        firm.budget.sold_value = 0.0;
        firm.line_books.clear();
        firm.property.get_mut(&FLOUR).unwrap().sold = 0.0;
        firm.note_base_profit(&factuals, Some(&market));
        let window = factuals.config.firm.growth_window_days;
        near(firm.profit_avg.unwrap(), 3.0 + (-4.0 - 3.0) / window);
    }

    #[test]
    fn hold_a_new_line_to_the_profit_surplus_and_fund_the_others_first() {
        // The bakery leads and the mill, behind it, is new. The purse is
        // ample, but the surplus is 1 coin a day: the mill's two runs of grain
        // cost 2, so it is held to one. With no surplus it is held to 0, and
        // the bakery keeps its runs either way. A mill that is not new
        // takes both runs from the purse.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_ramp_days = 30;
        firm.set_production_lines(vec![line(BAKE, 2.0), line(MILL, 2.0)]);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(0.0));
        firm.reserve_target = 0.0;
        firm.line_age.insert(MILL, 0);
        firm.profit_avg = Some(1.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line_at(0).target.unwrap(), 2.0);
        near(firm.production_line_at(1).target.unwrap(), 1.0);
        firm.production_line_at_mut(1).target = Some(2.0);
        firm.profit_avg = Some(0.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line_at(1).target.unwrap(), 0.0);
        firm.production_line_at_mut(1).target = Some(2.0);
        firm.line_age.insert(MILL, 30);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line_at(1).target.unwrap(), 2.0);
    }

    #[test]
    fn give_the_new_lines_one_pool_and_leave_the_reserve() {
        // The surplus is 3 and would pay for both mill runs (cost 2), but
        // the reserve of 999 leaves 1 of the 1000 purse, so the pool is 1
        // and only one run is bought.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_ramp_days = 30;
        firm.set_production_lines(vec![line(BAKE, 2.0), line(MILL, 2.0)]);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(0.0));
        firm.reserve_target = 999.0;
        firm.line_age.insert(MILL, 0);
        firm.profit_avg = Some(3.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        let mill = firm.production_line_at(1).target.unwrap();
        assert!(mill <= 1.0 + 1e-9, "{mill}");
    }

    #[test]
    fn forget_the_age_of_a_dropped_line() {
        let (mut firm, mut factuals, _) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 1;
        factuals.goods.insert(CLAY, good(CLAY));
        factuals.goods.insert(BRICK, good(BRICK));
        factuals.processes.insert(KILN, step(KILN, "kiln", CLAY, BRICK));
        firm.set_production_lines(vec![line(MILL, 2.0), line(KILN, 2.0), line(BAKE, 3.0)]);
        firm.property.insert(FLOUR, FirmPRow::new().with_quantity(10.0));
        firm.line_age.insert(KILN, 0);
        firm.planning(&factuals, None);
        assert_eq!(firm.production_line_count(), 2);
        assert!(!firm.line_age.contains_key(&KILN));
    }
}

#[cfg(test)]
mod margin_cut_should {
    use super::{Firm, ProductionLine};
    use crate::game::factuals::Factuals;
    use crate::game::personality::FirmGoal;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    const INPUT: usize = 2;
    const OUTPUT: usize = 3;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// A firm with one mill line at four runs, and the days its output has
    /// sold under break-even.
    fn mill(under: u32) -> (Firm, Factuals) {
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.add_production_line(ProductionLine {
            process: 1,
            target: Some(4.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.deal.under_cost_days.insert(OUTPUT, under);
        (firm, factuals)
    }

    #[test]
    fn step_a_line_down_a_run_once_its_loss_fills_the_window() {
        let window = Factuals::new().config.deal.margin_window_days;
        let (mut firm, factuals) = mill(window - 1);
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line_at(0).target.unwrap(), 4.0);
        let (mut firm, factuals) = mill(window);
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line_at(0).target.unwrap(), 3.0);
        // The count starts over, so the next cut waits a whole window.
        assert_eq!(firm.deal.under_cost_days[&OUTPUT], 0);
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line_at(0).target.unwrap(), 3.0);
    }

    #[test]
    fn leave_a_line_an_add_goal_grows_and_one_the_below_cost_check_cut() {
        let window = Factuals::new().config.deal.margin_window_days;
        let (mut firm, factuals) = mill(window);
        firm.plan.steps = vec![FirmGoal::AddLine { process: 1 }];
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line_at(0).target.unwrap(), 4.0);
        // A drop goal only goes lower, so the cut still runs.
        firm.plan.steps = vec![FirmGoal::DropLine { process: 1 }];
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line_at(0).target.unwrap(), 3.0);
        let (mut firm, factuals) = mill(window);
        firm.below_cost.insert(OUTPUT);
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line_at(0).target.unwrap(), 4.0);
    }
}

#[cfg(test)]
mod optional_efficiency_should {
    use super::{Firm, FirmPRow, ProductionLine};
    use crate::game::factuals::Factuals;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};

    const STEEL: usize = 20;
    const MACHINE: usize = 21;
    const INPUT: usize = 2;
    const OUTPUT: usize = 3;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// One input makes two output. The optional slot is steel tools at
    /// efficiency 1 or machine tools at 1.5, with an output bonus of 0.5.
    fn world(kind: InputType, amount: f64) -> Factuals {
        let tools = ProcessInput::new(STEEL, amount, false, kind, true)
            .with_bucket(vec![STEEL, MACHINE])
            .with_efficiency(vec![1.0, 1.5])
            .with_optional(InputEffect::Output(0.5));
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "make", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, false, InputType::Destroyed, false))
                .with_input(tools)
                .with_output(ProcessOutput::new(OUTPUT, 2.0, false)),
        );
        factuals
    }

    fn firm_holding(held: Option<usize>) -> Firm {
        let mut firm = Firm::new(1, "maker".into());
        firm.add_production_line(ProductionLine {
            process: 1,
            target: Some(2.0),
            inputs: vec![STEEL, MACHINE],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(10.0));
        if let Some(good) = held {
            firm.property.insert(good, FirmPRow::new().with_quantity(10.0));
        }
        firm
    }

    #[test]
    fn plan_a_run_at_the_efficiency_of_the_lead_member_held() {
        // An output bonus of 0.5 counts 0.75 at efficiency 1.5: 2 a run
        // becomes 3.5 on machine tools and 3 on steel or none held.
        let factuals = world(InputType::Capital, 1.0);
        let process = &factuals.processes[&1];
        near(firm_holding(Some(MACHINE)).planned_per_run(0, process, None), 3.5);
        near(firm_holding(Some(STEEL)).planned_per_run(0, process, None), 3.0);
        near(firm_holding(None).planned_per_run(0, process, None), 3.0);
        // With both held, the current good, steel, leads.
        let mut both = firm_holding(Some(MACHINE));
        both.property.insert(STEEL, FirmPRow::new().with_quantity(1.0));
        near(both.planned_per_run(0, process, None), 3.0);
    }

    #[test]
    fn judge_whether_the_optional_keeps_its_value_by_the_lead_member() {
        // A spent tool costs 1.2 a use. Steel adds 1 and does not keep its
        // value. Machine tools add 1.5 and do.
        let factuals = world(InputType::Destroyed, 1.2);
        let process = &factuals.processes[&1];
        near(firm_holding(Some(STEEL)).planned_per_run(0, process, None), 2.0);
        near(firm_holding(Some(MACHINE)).planned_per_run(0, process, None), 3.5);
    }

    #[test]
    fn reserve_the_optional_by_the_lead_member_held() {
        let factuals = world(InputType::Destroyed, 1.2);
        let mut machine = firm_holding(Some(MACHINE));
        machine.reserve_inputs(&factuals);
        near(machine.property[&MACHINE].reserve, 2.4);
        let mut steel = firm_holding(Some(STEEL));
        steel.reserve_inputs(&factuals);
        near(steel.property[&STEEL].reserve, 0.0);
    }

    #[test]
    fn plan_a_run_on_an_unlisted_member_the_firm_holds() {
        // The line lists only steel tools, but the firm holds only machine
        // tools. The run draws the machine tools the listed slot admits, at
        // efficiency 1.5, so the plan counts 3.5 a run, as the run makes.
        let factuals = world(InputType::Capital, 1.0);
        let process = &factuals.processes[&1];
        let mut firm = firm_holding(Some(MACHINE));
        firm.production_line_at_mut(0).inputs = vec![STEEL];
        let inputs = firm.line_inputs(process, &firm.production_line_at(0).inputs);
        let result = process.do_process(&inputs, Some(1.0), &factuals);
        near(result.iterations, 1.0);
        near(result.changes[&OUTPUT], 3.5);
        near(firm.planned_per_run(0, process, None), result.changes[&OUTPUT] / result.iterations);
    }
}
