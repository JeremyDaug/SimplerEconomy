//! Tests for managerial complexity: the score, the daily clerical work and
//! paper, fulfillment and the throttle, and the exemptions.

use std::collections::{HashMap, HashSet};

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, FirmPRow, ProductionLine};
use crate::game::good::{Good, TIME};
use crate::game::market::Market;
use crate::game::pop::{Pop, SellOffer, ShopBook};
use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
use crate::game::trade::FOREIGN_TRADER_ID;

use super::*;

const COIN: usize = 1;
const WOOD: usize = 2;
const PLANK: usize = 3;
const TABLE: usize = 4;
const FISH: usize = 5;
const SALT: usize = 6;
const CLERICAL: usize = 110;
const PAPER: usize = 113;
// Processes: saw (wood -> plank), join (plank -> table), cure (fish -> salt).
const SAW: usize = 1;
const JOIN: usize = 2;
const CURE: usize = 3;

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "expected {a} ~ {b}");
}

fn good(id: usize, name: &str) -> Good {
    Good {
        id,
        name: name.into(),
        class: None,
        decay_rate: 0.0,
        wear_rate: 0.0,
        decay_result: HashMap::new(),
        mass: 1.0,
        volume: 0.0,
        tags: HashSet::new(),
        categories: vec![],
        storage: Default::default(),
    }
}

fn step(id: usize, from: usize, to: usize) -> Process {
    let mut process = Process::new(id, "step", 0)
        .with_input(ProcessInput::new(from, 1.0, false, InputType::Destroyed, false))
        .with_output(ProcessOutput::new(to, 1.0, false));
    process.process_tags.push(ProcessTag::Industrial);
    process
}

/// A world with a saw, a joinery fed by the saw's planks, and an unrelated
/// salt cure, and with clerical work and paper if `overhead`.
fn world(overhead: bool) -> Factuals {
    let mut f = Factuals::new();
    f.goods.insert(TIME, good(TIME, "time"));
    for (id, name) in [(COIN, "duckats"), (WOOD, "wood"), (PLANK, "plank"), (TABLE, "table"), (FISH, "fish"), (SALT, "salt")] {
        f.goods.insert(id, good(id, name));
    }
    if overhead {
        f.goods.insert(CLERICAL, good(CLERICAL, "clerical_work"));
        f.goods.insert(PAPER, good(PAPER, "paper"));
    }
    f.processes.insert(SAW, step(SAW, WOOD, PLANK));
    f.processes.insert(JOIN, step(JOIN, PLANK, TABLE));
    f.processes.insert(CURE, step(CURE, FISH, SALT));
    f
}

fn market(clerical: f64, paper: f64) -> Market {
    let mut m = Market::new(1);
    m.currencies.push(COIN);
    m.amv.insert(COIN, 1.0);
    m.amv.insert(CLERICAL, clerical);
    m.amv.insert(PAPER, paper);
    m
}

fn line(process: usize, target: f64) -> ProductionLine {
    ProductionLine { process, target: Some(target), inputs: vec![], attempted: 0.0, completed: 0.0 }
}

/// A firm with `cash` coin and one line at 1 run for each process.
fn firm_with(id: usize, cash: f64, processes: &[usize]) -> Firm {
    let mut firm = Firm::new(id, "works".into());
    firm.property.insert(COIN, FirmPRow::new().with_quantity(cash));
    for &process in processes {
        firm.add_production_line(line(process, 1.0));
    }
    firm
}

/// A clerk shop with `units` of clerical work and paper to sell.
fn clerk_shop(id: usize, units: f64) -> Firm {
    let mut f = Firm::new(id, "Clerk Shop".into());
    f.receive_good(CLERICAL, units);
    f.receive_good(PAPER, units);
    f
}

fn coin_total(pops: &[Pop], firms: &[Firm]) -> f64 {
    pops.iter().map(|p| p.holding(COIN)).sum::<f64>() + firms.iter().map(|f| f.holding(COIN)).sum::<f64>()
}

fn offers_of(seller: usize, units: f64) -> Vec<SellOffer> {
    vec![
        SellOffer { seller: Actor::Firm(seller), good: CLERICAL, amount: units },
        SellOffer { seller: Actor::Firm(seller), good: PAPER, amount: units },
    ]
}

/// Runs one management day over `firms` against the shop's offers.
fn day(market: &Market, factuals: &Factuals, firms: &mut [Firm], offers: &mut Vec<SellOffer>) {
    let mut pops: Vec<Pop> = Vec::new();
    let (mut sales, mut book) = (HashMap::new(), ShopBook::default());
    run_management_phase(market, factuals, &mut pops, firms, offers, &HashSet::new(), &mut sales, &mut book);
}

#[test]
fn leave_a_small_single_line_firm_free_of_overhead() {
    let factuals = world(true);
    let market = market(2.0, 1.0);
    let mut firms = vec![firm_with(1, 100.0, &[SAW]), clerk_shop(20, 50.0)];
    let score = complexity(&firms[0], &factuals, None);
    assert!(score.total > 0.0 && score.total <= factuals.config.firm.management.free_threshold, "{score:?}");
    assert_eq!(overhead_need(&factuals.config.firm.management, score.total), (0.0, 0.0));
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    let state = &firms[0].management;
    assert_eq!(state.fulfillment, 1.0);
    assert_eq!((state.paid_today, state.clerical_need, state.paper_need), (0.0, 0.0, 0.0));
    assert_eq!(firms[0].holding(COIN), 100.0, "no coin spent");
    assert_eq!(offers[0].amount, 50.0, "nothing bought");
}

#[test]
fn score_breadth_superlinearly_and_scale_mildly() {
    let factuals = world(true);
    let cfg = &factuals.config.firm.management;
    let one = complexity(&firm_with(1, 0.0, &[SAW]), &factuals, None);
    near(one.units, 1.0);
    near(one.breadth, 1.0);
    let two = complexity(&firm_with(1, 0.0, &[SAW, JOIN]), &factuals, None);
    // Related: the saw feeds the joinery, no unrelated surcharge.
    assert_eq!(two.unrelated, 0);
    near(two.units, 2.0);
    near(two.breadth, 2f64.powf(cfg.breadth_exponent));
    // Each extra module costs more than the one before it.
    let mut three_lines = firm_with(1, 0.0, &[SAW, JOIN]);
    three_lines.add_production_line(line(SAW, 1.0));
    let step_up = |a: Complexity, b: Complexity| b.breadth - a.breadth;
    let three = complexity(&three_lines, &factuals, None);
    assert!(step_up(two, three) > step_up(one, two), "{one:?} {two:?} {three:?}");
    // Merchants count like lines, a bank counts for nothing.
    let mut mixed = firm_with(1, 0.0, &[SAW]);
    mixed.econ_modules.push(EconomicModule::new_domestic_merchant());
    near(complexity(&mixed, &factuals, None).units, 2.0);
    mixed.econ_modules.push(EconomicModule::new_bank());
    near(complexity(&mixed, &factuals, None).units, 2.0);
    // Scale adds a mild amount: 100 runs of one line adds 0.05 x 10 - 0.05 x 1.
    let mut big = firm_with(1, 0.0, &[SAW]);
    big.production_line_at_mut(0).target = Some(100.0);
    let big = complexity(&big, &factuals, None);
    near(big.scale - one.scale, cfg.scale_weight * 9.0);
    assert!(big.total - one.total < 1.0, "mild");
    // A huge line is eventually over the free threshold alone.
    let mut huge = firm_with(1, 0.0, &[SAW]);
    huge.production_line_at_mut(0).target = Some(10_000.0);
    assert!(complexity(&huge, &factuals, None).total > cfg.free_threshold);
}

#[test]
fn weigh_an_unrelated_line_above_a_related_one() {
    let factuals = world(true);
    let related = complexity(&firm_with(1, 0.0, &[SAW, JOIN]), &factuals, None);
    let unrelated = complexity(&firm_with(1, 0.0, &[SAW, CURE]), &factuals, None);
    assert_eq!((related.unrelated, unrelated.unrelated), (0, 2));
    assert!(unrelated.total > related.total + 0.5, "{related:?} {unrelated:?}");
    // A single line is never unrelated to anything.
    assert_eq!(complexity(&firm_with(1, 0.0, &[CURE]), &factuals, None).unrelated, 0);
    // The marginal cost of a third line is higher for the unrelated one.
    let market = market(2.0, 1.0);
    let base = firm_with(1, 0.0, &[SAW]);
    let join = marginal_cost(&base, &factuals.processes[&JOIN], 1.0, &factuals, &market);
    let cure = marginal_cost(&base, &factuals.processes[&CURE], 1.0, &factuals, &market);
    assert!(join > 0.0 && cure > join, "related {join}, unrelated {cure}");
}

#[test]
fn need_clerical_work_and_paper_above_the_free_threshold() {
    let factuals = world(true);
    let cfg = &factuals.config.firm.management;
    let firm = firm_with(1, 0.0, &[SAW, CURE, JOIN]);
    let total = complexity(&firm, &factuals, None).total;
    assert!(total > cfg.free_threshold);
    let (clerical, paper) = overhead_need(cfg, total);
    near(clerical, (total - cfg.free_threshold) * cfg.clerical_per_excess);
    near(paper, clerical * cfg.paper_per_clerical);
    assert!(clerical > 0.0 && paper > 0.0);
}

#[test]
fn not_charge_a_bank_a_foreign_trader_or_a_state_firm() {
    let factuals = world(true);
    let mut market = market(2.0, 1.0);
    // A pure bank scores 0: its overhead is its own, see Bank::overhead_need.
    let mut bank = Firm::new(10, "Bank".into());
    bank.property.insert(COIN, FirmPRow::new().with_quantity(500.0));
    bank.econ_modules.push(EconomicModule::new_bank());
    assert_eq!(complexity(&bank, &factuals, None), Complexity::default());
    // A bank beside lines is scored on the lines alone.
    let mut both = firm_with(11, 100.0, &[SAW, CURE]);
    let lines_only = complexity(&both, &factuals, None);
    both.econ_modules.push(EconomicModule::new_bank());
    assert_eq!(complexity(&both, &factuals, None), lines_only);
    // The foreign trader is exempt whatever it carries.
    let mut foreign = Firm::new(FOREIGN_TRADER_ID, "Foreign".into());
    let mut merchant = BorderMerchant::new(0);
    merchant.foreign = true;
    foreign.econ_modules.push(EconomicModule::BorderMerchant(merchant));
    foreign.add_production_line(line(SAW, 1.0));
    foreign.add_production_line(line(CURE, 1.0));
    assert!(foreign.is_foreign_trader() && is_exempt(&foreign, &market));
    assert_eq!(complexity(&foreign, &factuals, None), Complexity::default());
    // A firm the nation owns a share of is exempt.
    let mut state_firm = firm_with(12, 100.0, &[SAW, CURE, JOIN]);
    assert!(!is_exempt(&state_firm, &market));
    market.ownership.push(crate::game::market::OwnershipRight {
        subject: crate::game::market::OwnershipSubject::Firm(12),
        holder: Actor::Nation(1),
        fraction: 1.0,
    });
    assert!(is_exempt(&state_firm, &market));
    assert_eq!(marginal_cost(&state_firm, &factuals.processes[&JOIN], 1.0, &factuals, &market), 0.0);
    // None of them buys anything in the day step.
    state_firm.add_production_line(line(SAW, 1.0));
    let mut firms = vec![bank, foreign, state_firm, clerk_shop(20, 50.0)];
    let mut offers = offers_of(20, 50.0);
    let before = coin_total(&[], &firms);
    day(&market, &factuals, &mut firms, &mut offers);
    assert_eq!(offers[0].amount, 50.0);
    assert_eq!(offers[1].amount, 50.0);
    near(coin_total(&[], &firms), before);
    assert!(firms[..3].iter().all(|f| f.management.fulfillment == 1.0 && f.management.paid_today == 0.0));
}

#[test]
fn buy_use_and_carry_over_fractional_units_without_minting_coin() {
    let factuals = world(true);
    let market = market(2.0, 1.0);
    let mut firms = vec![firm_with(1, 200.0, &[SAW, JOIN]), clerk_shop(20, 500.0)];
    let mut offers = offers_of(20, 500.0);
    let (clerical, paper) = {
        let total = complexity(&firms[0], &factuals, None).total;
        overhead_need(&factuals.config.firm.management, total)
    };
    assert!(clerical > 0.1 && clerical < 1.0, "a fractional need: {clerical}");
    let before = coin_total(&[], &firms);
    // Day 1: whole units are bought, the need is used and the rest is credit.
    day(&market, &factuals, &mut firms, &mut offers);
    near(coin_total(&[], &firms), before);
    let state = firms[0].management.clone();
    assert!(state.paid_today > 0.0 && state.fulfillment == 1.0);
    near(state.clerical_credit, 1.0 - clerical);
    near(state.paper_credit, 1.0 - paper);
    near(state.paid_today, 1.0 * 2.0 + 1.0 * 1.0);
    near(firms[0].holding(COIN), 200.0 - state.paid_today);
    near(firms[1].holding(COIN), state.paid_today);
    near(firms[0].budget.input_cost, state.paid_today);
    assert_eq!(firms[0].holding(CLERICAL), 0.0, "the units are used, not kept as stock");
    assert_eq!(firms[1].holding(CLERICAL), 499.0);
    near(state.clerical_used, clerical);
    // Later days live on the credit until it is short, then buy one more.
    let mut bought_days = 1;
    let mut units_bought = 1.0;
    for _ in 0..9 {
        let before_stock = firms[1].holding(CLERICAL);
        day(&market, &factuals, &mut firms, &mut offers);
        let bought = before_stock - firms[1].holding(CLERICAL);
        assert!(bought == 0.0 || bought == 1.0, "whole units only: {bought}");
        if bought > 0.0 {
            bought_days += 1;
            units_bought += bought;
        }
        assert!(firms[0].management.clerical_credit < 1.0 && firms[0].management.clerical_credit >= 0.0);
        assert_eq!(firms[0].management.fulfillment, 1.0);
        near(coin_total(&[], &firms), before);
    }
    // Ten days of need are paid for with about ten days of units, not ten whole units.
    assert!(bought_days < 10 && (units_bought - 10.0 * clerical).abs() < 1.0, "{bought_days} {units_bought}");
    near(firms[0].management.clerical_used, 10.0 * clerical);
    near(firms[0].management.clerical_credit, units_bought - 10.0 * clerical);
}

#[test]
fn fall_to_the_floor_and_slow_every_line_when_goods_cannot_be_had() {
    let factuals = world(true);
    let market = market(2.0, 1.0);
    // Nobody sells clerical work or paper.
    let mut firms = vec![firm_with(1, 200.0, &[SAW, CURE, JOIN])];
    let mut offers = Vec::new();
    day(&market, &factuals, &mut firms, &mut offers);
    let floor = factuals.config.firm.management.min_fulfillment;
    near(firms[0].management.fulfillment, floor);
    assert_eq!(firms[0].management.paid_today, 0.0);
    assert_eq!(firms[0].management.short_days, 1);
    assert_eq!(firms[0].holding(COIN), 200.0);
    // Clerical work but no paper: 0.7 + 0.3 x 0 = 0.7, above the floor.
    let mut firms = vec![firm_with(1, 200.0, &[SAW, CURE, JOIN]), clerk_shop(20, 50.0)];
    let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: CLERICAL, amount: 50.0 }];
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.fulfillment, factuals.config.firm.management.clerical_weight);
    // A broke firm cannot pay and drops to the floor too, without dying.
    let mut firms = vec![firm_with(1, 0.0, &[SAW, CURE, JOIN]), clerk_shop(20, 50.0)];
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.fulfillment, floor);
    assert!(!firms[0].is_dead());
}

#[test]
fn run_fewer_planned_runs_in_proportion_to_fulfillment() {
    let factuals = world(true);
    let completed = |fulfillment: f64| {
        let mut firm = firm_with(1, 0.0, &[SAW]);
        firm.production_line_at_mut(0).target = Some(10.0);
        firm.receive_good(WOOD, 100.0);
        firm.management.fulfillment = fulfillment;
        firm.produce(&factuals, None);
        firm.production_line_at(0).completed
    };
    near(completed(1.0), 10.0);
    near(completed(0.6), 6.0);
    near(completed(0.5), 5.0);
}

#[test]
fn treat_a_world_without_clerical_work_or_paper_as_needing_none() {
    let factuals = world(false);
    let market = market(2.0, 1.0);
    let firm = firm_with(1, 100.0, &[SAW, CURE, JOIN]);
    assert!(complexity(&firm, &factuals, None).total > factuals.config.firm.management.free_threshold);
    assert_eq!(daily_cost(&factuals, &market, 10.0), 0.0);
    assert_eq!(marginal_cost(&firm, &factuals.processes[&CURE], 1.0, &factuals, &market), 0.0);
    let mut firms = vec![firm];
    let mut offers = Vec::new();
    day(&market, &factuals, &mut firms, &mut offers);
    assert_eq!(firms[0].management.fulfillment, 1.0);
    assert_eq!(firms[0].management.paid_today, 0.0);
    assert_eq!((firms[0].management.clerical_need, firms[0].management.paper_need), (0.0, 0.0));
}

#[test]
fn keep_the_default_state_at_full_fulfillment() {
    let state = ManagementState::default();
    assert_eq!(state.fulfillment, 1.0);
    assert_eq!(Firm::new(1, "f".into()).management, state);
    assert!(crate::game::config::GameConfig::default().validate().is_ok());
}

#[test]
fn reject_out_of_range_management_config() {
    let mut cfg = crate::game::config::GameConfig::default();
    cfg.firm.management.breadth_exponent = 0.5;
    cfg.firm.management.min_fulfillment = 1.5;
    let err = cfg.validate().expect_err("bad management config");
    let text = format!("{err:?}");
    assert!(text.contains("firm.management.breadth_exponent") && text.contains("firm.management.min_fulfillment"), "{text}");
}
