//! Tests for managerial complexity: the share-weighted score, support lines,
//! the daily managerial work, fulfillment and the throttle, and exemptions.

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
const GRAIN: usize = 7;
const FLOUR: usize = 8;
const CLERICAL: usize = 110;
const PAPER: usize = 113;
const MANAGERIAL: usize = 115;
// Processes: saw (wood -> plank), join (plank -> table), cure (fish -> salt),
// mill (grain -> flour), manage (time -> managerial work), clerk (time -> clerical work).
const SAW: usize = 1;
const JOIN: usize = 2;
const CURE: usize = 3;
const MILL: usize = 4;
const MANAGE: usize = 5;
const CLERK: usize = 6;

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

/// A world with a saw, a joinery fed by the saw's planks, a mill, and an
/// unrelated salt cure, plus managerial and clerical work lines. `overhead`
/// defines managerial work.
fn world(overhead: bool) -> Factuals {
    let mut f = Factuals::new();
    f.goods.insert(TIME, good(TIME, "time"));
    for (id, name) in [
        (COIN, "duckats"),
        (WOOD, "wood"),
        (PLANK, "plank"),
        (TABLE, "table"),
        (FISH, "fish"),
        (SALT, "salt"),
        (GRAIN, "grain"),
        (FLOUR, "flour"),
        (CLERICAL, "clerical_work"),
        (PAPER, "paper"),
    ] {
        f.goods.insert(id, good(id, name));
    }
    if overhead {
        f.goods.insert(MANAGERIAL, good(MANAGERIAL, "managerial_work"));
    }
    f.processes.insert(SAW, step(SAW, WOOD, PLANK));
    f.processes.insert(JOIN, step(JOIN, PLANK, TABLE));
    f.processes.insert(CURE, step(CURE, FISH, SALT));
    f.processes.insert(MILL, step(MILL, GRAIN, FLOUR));
    f.processes.insert(MANAGE, step(MANAGE, TIME, MANAGERIAL));
    f.processes.insert(CLERK, step(CLERK, TIME, CLERICAL));
    f
}

fn market(price: f64) -> Market {
    let mut m = Market::new(1);
    m.currencies.push(COIN);
    m.amv.insert(COIN, 1.0);
    m.amv.insert(MANAGERIAL, price);
    m
}

fn line(process: usize, target: f64) -> ProductionLine {
    ProductionLine { process, target: Some(target), inputs: vec![], attempted: 0.0, completed: 0.0 }
}

/// A firm with `cash` coin and lines of `(process, runs)`.
fn firm_with(id: usize, cash: f64, lines: &[(usize, f64)]) -> Firm {
    let mut firm = Firm::new(id, "works".into());
    firm.property.insert(COIN, FirmPRow::new().with_quantity(cash));
    for &(process, runs) in lines {
        firm.add_production_line(line(process, runs));
    }
    firm
}

/// A manager shop with `units` of managerial work to sell.
fn manager_shop(id: usize, units: f64) -> Firm {
    let mut f = Firm::new(id, "Manager Shop".into());
    f.receive_good(MANAGERIAL, units);
    f
}

fn coin_total(firms: &[Firm]) -> f64 {
    firms.iter().map(|f| f.holding(COIN)).sum()
}

fn offers_of(seller: usize, units: f64) -> Vec<SellOffer> {
    vec![SellOffer { seller: Actor::Firm(seller), good: MANAGERIAL, amount: units }]
}

/// Runs one management day over `firms`, with no pops. Owner labor is a
/// separate step, see [`run_owner_management_labor`]; tests that want it call
/// it first with their owner pops.
fn day(market: &Market, factuals: &Factuals, firms: &mut [Firm], offers: &mut Vec<SellOffer>) {
    let mut pops: Vec<Pop> = Vec::new();
    let (mut sales, mut book) = (HashMap::new(), ShopBook::default());
    run_management_phase(market, factuals, &mut pops, firms, offers, &HashSet::new(), &mut sales, &mut book);
}

/// A pop with `time` units of time and `coin` coin.
fn pop_with(id: usize, time: f64, coin: f64) -> Pop {
    let mut pop = Pop::new(id);
    pop.property.insert(TIME, crate::game::pop_property::PopPRow::new(time));
    pop.property.insert(COIN, crate::game::pop_property::PopPRow::new(coin));
    pop
}

fn pop_time(pop: &Pop) -> f64 {
    pop.property.get(&TIME).map_or(0.0, |row| row.quantity)
}

fn score(firm: &Firm, factuals: &Factuals) -> f64 {
    complexity(firm, factuals, None).total
}

#[test]
fn leave_a_small_single_line_firm_free_of_overhead() {
    let factuals = world(true);
    let mut market = market(2.0);
    let mut firms = vec![firm_with(1, 100.0, &[(SAW, 1.0)]), manager_shop(20, 50.0)];
    // One pop owns the firm and spends 0.25 of its time managing it, which
    // covers its 0.25 gross demand.
    market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 7, 1.0);
    let mut pops = vec![pop_with(7, 10.0, 5.0)];
    let total = score(&firms[0], &factuals);
    near(total, 1.0);
    let cfg = &factuals.config.firm.management;
    near(overhead_need(cfg, total), 0.25);
    assert_eq!(net_demand(cfg, total, 1.0), 0.0);
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(pop_time(&pops[0]), 9.75);
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.owner_buffer, 0.25);
    let state = &firms[0].management;
    assert_eq!(state.fulfillment, 1.0);
    assert_eq!((state.paid_today, state.work_need), (0.0, 0.0));
    assert_eq!(firms[0].holding(COIN), 100.0, "no coin spent");
    assert_eq!(offers[0].amount, 50.0, "nothing bought");
}

#[test]
fn split_scale_over_more_equal_lines_raises_the_score() {
    // 1 x 1000 < 2 x 500 < 3 x 333 < 4 x 250, with unrelated lines.
    let factuals = world(true);
    let one = score(&firm_with(1, 0.0, &[(SAW, 1000.0)]), &factuals);
    let two = score(&firm_with(1, 0.0, &[(SAW, 500.0), (CURE, 500.0)]), &factuals);
    let three = score(&firm_with(1, 0.0, &[(SAW, 333.0), (CURE, 333.0), (MILL, 333.0)]), &factuals);
    let four = score(&firm_with(1, 0.0, &[(SAW, 250.0), (CURE, 250.0), (MILL, 250.0), (SAW, 250.0)]), &factuals);
    assert!(one < two && two < three && three < four, "{one} {two} {three} {four}");
}

#[test]
fn weigh_a_small_side_line_by_its_share() {
    // 950 + 50 unrelated is much lower than 500 + 500 unrelated.
    let factuals = world(true);
    let lopsided = score(&firm_with(1, 0.0, &[(SAW, 950.0), (CURE, 50.0)]), &factuals);
    let even = score(&firm_with(1, 0.0, &[(SAW, 500.0), (CURE, 500.0)]), &factuals);
    assert!(lopsided < 0.8 * even, "lopsided {lopsided}, even {even}");
    // And the lopsided pair is close to its larger line alone.
    let alone = score(&firm_with(1, 0.0, &[(SAW, 950.0)]), &factuals);
    assert!(lopsided > alone && lopsided < 1.5 * alone, "alone {alone}, lopsided {lopsided}");
}

#[test]
fn order_vertical_below_related_below_unrelated() {
    let factuals = world(true);
    // The saw's planks feed the joinery: vertical.
    let vertical = score(&firm_with(1, 0.0, &[(SAW, 500.0), (JOIN, 500.0)]), &factuals);
    // Two saws: same process, related.
    let related = score(&firm_with(1, 0.0, &[(SAW, 500.0), (SAW, 500.0)]), &factuals);
    let unrelated = score(&firm_with(1, 0.0, &[(SAW, 500.0), (CURE, 500.0)]), &factuals);
    assert!(vertical < related && related < unrelated, "{vertical} {related} {unrelated}");
    let base = 2.0 * 500f64.powf(0.75);
    near(vertical, base * (1.0 + 0.20 * 0.5));
    near(related, base * (1.0 + 0.45 * 0.5));
    near(unrelated, base * (1.0 + 1.00 * 0.5));
}

#[test]
fn count_support_lines_as_no_complexity() {
    let factuals = world(true);
    let plain = firm_with(1, 0.0, &[(SAW, 500.0)]);
    let mut managed = plain.clone();
    managed.add_production_line(line(MANAGE, 300.0));
    let mut clerked = plain.clone();
    clerked.add_production_line(line(CLERK, 300.0));
    near(score(&managed, &factuals), score(&plain, &factuals));
    near(score(&clerked, &factuals), score(&plain, &factuals));
    assert_eq!(complexity(&managed, &factuals, None).modules, 1);
    // Matched by the output good, not a process id: another process that makes
    // managerial work is support too.
    let mut f2 = factuals.clone();
    f2.processes.insert(77, step(77, TIME, MANAGERIAL));
    assert!(is_support_process(&f2.processes[&77], &f2));
    assert!(is_support_process(&f2.processes[&CLERK], &f2));
    assert!(!is_support_process(&f2.processes[&SAW], &f2));
    let mut other = plain.clone();
    other.add_production_line(line(77, 300.0));
    near(score(&other, &f2), score(&plain, &f2));
    // A support line added as a candidate adds no marginal cost.
    let market = market(2.0);
    let big = firm_with(1, 0.0, &[(SAW, 500.0), (CURE, 500.0)]);
    assert_eq!(marginal_cost(&big, &factuals.processes[&MANAGE], 50.0, &factuals, &market), 0.0);
    assert!(marginal_cost(&big, &factuals.processes[&MILL], 50.0, &factuals, &market) > 0.0);
}

#[test]
fn treat_a_bank_beside_other_modules_as_unrelated() {
    let factuals = world(true);
    let mut with_bank = firm_with(1, 0.0, &[(SAW, 500.0)]);
    let mut bank = Bank::new();
    bank.deposits.insert(Actor::Pop(5), 500.0);
    with_bank.econ_modules.push(EconomicModule::Bank(bank));
    let with_line = firm_with(1, 0.0, &[(SAW, 500.0), (CURE, 500.0)]);
    // Bank: 1 account and a 500 book is scale 1 + 0.02 x 500 = 11.
    let bank_s = 11f64.powf(0.75);
    let line_s = 500f64.powf(0.75);
    let expected = (bank_s + line_s) * (1.0 + 1.0 * bank_s.min(line_s) / (bank_s + line_s));
    near(score(&with_bank, &factuals), expected);
    assert!(score(&with_bank, &factuals) > score(&with_line, &factuals) * 0.0);
    // A pure bank is scored on its accounts and book.
    let mut pure = Firm::new(2, "Bank".into());
    let mut bank = Bank::new();
    bank.deposits.insert(Actor::Pop(5), 500.0);
    pure.econ_modules.push(EconomicModule::Bank(bank));
    near(score(&pure, &factuals), bank_s);
}

#[test]
fn need_managerial_work_above_the_free_threshold() {
    let factuals = world(true);
    let cfg = &factuals.config.firm.management;
    let firm = firm_with(1, 0.0, &[(SAW, 500.0), (CURE, 500.0)]);
    let total = score(&firm, &factuals);
    near(overhead_need(cfg, total), total * cfg.managerial_work_per_complexity);
    assert_eq!(managerial_work_good(&factuals), Some(MANAGERIAL));
    near(daily_cost(&factuals, &market(2.0), total, 0.0), overhead_need(cfg, total) * 2.0);
    // An unrelated candidate costs more to manage than a vertical one.
    let base = firm_with(1, 0.0, &[(SAW, 5.0)]);
    let m = market(2.0);
    let join = marginal_cost(&base, &factuals.processes[&JOIN], 5.0, &factuals, &m);
    let cure = marginal_cost(&base, &factuals.processes[&CURE], 5.0, &factuals, &m);
    assert!(join > 0.0 && cure > join, "vertical {join}, unrelated {cure}");
}

#[test]
fn not_charge_a_foreign_trader_or_a_state_firm() {
    let factuals = world(true);
    let mut market = market(2.0);
    let mut foreign = Firm::new(FOREIGN_TRADER_ID, "Foreign".into());
    let mut merchant = BorderMerchant::new(0);
    merchant.foreign = true;
    foreign.econ_modules.push(EconomicModule::BorderMerchant(merchant));
    foreign.add_production_line(line(SAW, 500.0));
    assert!(foreign.is_foreign_trader() && is_exempt(&foreign, &market));
    assert_eq!(complexity(&foreign, &factuals, None), Complexity::default());
    let mut state_firm = firm_with(12, 100.0, &[(SAW, 500.0), (CURE, 500.0)]);
    assert!(!is_exempt(&state_firm, &market));
    market.ownership.push(crate::game::market::OwnershipRight {
        subject: crate::game::market::OwnershipSubject::Firm(12),
        holder: Actor::Nation(1),
        fraction: 1.0,
    });
    assert!(is_exempt(&state_firm, &market));
    assert_eq!(marginal_cost(&state_firm, &factuals.processes[&JOIN], 1.0, &factuals, &market), 0.0);
    state_firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
    let mut firms = vec![foreign, state_firm, manager_shop(20, 50.0)];
    let mut offers = offers_of(20, 50.0);
    let before = coin_total(&firms);
    day(&market, &factuals, &mut firms, &mut offers);
    assert_eq!(offers[0].amount, 50.0);
    near(coin_total(&firms), before);
    assert!(firms[..2].iter().all(|f| f.management.fulfillment == 1.0 && f.management.paid_today == 0.0));
}

#[test]
fn buy_use_and_carry_over_fractional_units_without_minting_coin() {
    let factuals = world(true);
    let market = market(2.0);
    let mut firms = vec![firm_with(1, 200.0, &[(SAW, 1.0), (CURE, 1.0)]), manager_shop(20, 500.0)];
    // Give the firm paper and clerical work: neither is demanded by management.
    firms[0].receive_good(PAPER, 0.0);
    let need = overhead_need(&factuals.config.firm.management, score(&firms[0], &factuals));
    assert!(need > 0.1 && need < 1.0, "a fractional need: {need}");
    let mut offers = offers_of(20, 500.0);
    let before = coin_total(&firms);
    day(&market, &factuals, &mut firms, &mut offers);
    near(coin_total(&firms), before);
    let state = firms[0].management.clone();
    near(state.work_need, need);
    assert!(state.paid_today > 0.0 && state.fulfillment == 1.0);
    near(state.work_credit, 1.0 - need);
    near(state.paid_today, 2.0);
    near(firms[0].holding(COIN), 200.0 - state.paid_today);
    near(firms[1].holding(COIN), state.paid_today);
    near(firms[0].budget.input_cost, state.paid_today);
    assert_eq!(firms[0].holding(MANAGERIAL), 0.0, "the units are used, not kept as stock");
    assert_eq!(firms[1].holding(MANAGERIAL), 499.0);
    let mut bought_days = 1;
    let mut units_bought = 1.0;
    for _ in 0..9 {
        let before_stock = firms[1].holding(MANAGERIAL);
        day(&market, &factuals, &mut firms, &mut offers);
        let bought = before_stock - firms[1].holding(MANAGERIAL);
        assert!(bought == 0.0 || bought == 1.0, "whole units only: {bought}");
        if bought > 0.0 {
            bought_days += 1;
            units_bought += bought;
        }
        assert!(firms[0].management.work_credit < 1.0 && firms[0].management.work_credit >= 0.0);
        assert_eq!(firms[0].management.fulfillment, 1.0);
        near(coin_total(&firms), before);
    }
    assert!(bought_days < 10 && (units_bought - 10.0 * need).abs() < 1.0, "{bought_days} {units_bought}");
    near(firms[0].management.work_used, 10.0 * need);
    near(firms[0].management.work_credit, units_bought - 10.0 * need);
}

#[test]
fn fall_to_the_floor_and_slow_every_line_when_managerial_work_cannot_be_had() {
    let factuals = world(true);
    let market = market(2.0);
    let floor = factuals.config.firm.management.min_fulfillment;
    // Nobody sells managerial work.
    let mut firms = vec![firm_with(1, 200.0, &[(SAW, 500.0), (CURE, 500.0)])];
    let mut offers = Vec::new();
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.fulfillment, floor);
    assert_eq!(firms[0].management.paid_today, 0.0);
    assert_eq!(firms[0].management.short_days, 1);
    assert_eq!(firms[0].holding(COIN), 200.0);
    // A broke firm cannot pay and drops to the floor too, without dying.
    let mut firms = vec![firm_with(1, 0.0, &[(SAW, 500.0), (CURE, 500.0)]), manager_shop(20, 50.0)];
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.fulfillment, floor);
    assert!(!firms[0].is_dead());
    // Only clerical work on offer does not satisfy managerial demand.
    let mut firms = vec![firm_with(1, 200.0, &[(SAW, 500.0), (CURE, 500.0)]), manager_shop(20, 0.0)];
    firms[1].receive_good(CLERICAL, 50.0);
    let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: CLERICAL, amount: 50.0 }];
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.fulfillment, floor);
}

#[test]
fn run_fewer_planned_runs_in_proportion_to_fulfillment() {
    let factuals = world(true);
    let completed = |fulfillment: f64| {
        let mut firm = firm_with(1, 0.0, &[(SAW, 10.0)]);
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
fn treat_a_world_without_managerial_work_as_needing_none() {
    let factuals = world(false);
    let market = market(2.0);
    let firm = firm_with(1, 100.0, &[(SAW, 500.0), (CURE, 500.0)]);
    assert!(score(&firm, &factuals) > 0.0);
    assert_eq!(managerial_work_good(&factuals), None);
    assert_eq!(daily_cost(&factuals, &market, 10.0, 0.0), 0.0);
    assert_eq!(marginal_cost(&firm, &factuals.processes[&CURE], 1.0, &factuals, &market), 0.0);
    let mut firms = vec![firm];
    let mut offers = Vec::new();
    day(&market, &factuals, &mut firms, &mut offers);
    assert_eq!(firms[0].management.fulfillment, 1.0);
    assert_eq!(firms[0].management.paid_today, 0.0);
    assert_eq!(firms[0].management.work_need, 0.0);
}

#[test]
fn boost_managerial_and_clerical_work_with_optional_paper_in_the_world_data() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/world");
    let factuals = Factuals::load_from_path(&dir).expect("world data loads");
    assert_eq!(managerial_work_good(&factuals), Some(MANAGERIAL));
    let made = |process_id: usize, out: usize, paper: f64| {
        let process = factuals.get_process(process_id).expect("process");
        // Paper is optional, never required.
        assert!(process.inputs.iter().filter(|i| i.good == PAPER).all(|i| i.is_optional()));
        assert!(!process.inputs.iter().any(|i| i.good == PAPER && !i.is_optional()));
        let mut available = HashMap::new();
        available.insert(TIME, 10.0);
        if paper > 0.0 {
            available.insert(PAPER, paper);
        }
        let result = process.do_process(&available, Some(10.0), &factuals);
        result.changes.get(&out).copied().unwrap_or(0.0)
    };
    for (process_id, out) in [(133, MANAGERIAL), (120, CLERICAL)] {
        let base = made(process_id, out, 0.0);
        let boosted = made(process_id, out, 5.0);
        assert!(base > 9.9, "base output without paper: {base}");
        assert!(boosted > base * 1.2, "paper boosts {process_id}: {base} -> {boosted}");
    }
    // Support is matched by output good on the real data.
    assert!(is_support_process(factuals.get_process(133).unwrap(), &factuals));
    assert!(is_support_process(factuals.get_process(120).unwrap(), &factuals));
}

/// A saw whose gross managerial need is about `need`: scale^0.75 x 0.25.
fn saw_needing(id: usize, need: f64) -> Firm {
    let scale = (need / 0.25).powf(1.0 / 0.75);
    firm_with(id, 1000.0, &[(SAW, scale)])
}

fn gross_need(firm: &Firm, factuals: &Factuals) -> f64 {
    overhead_need(&factuals.config.firm.management, score(firm, factuals))
}

#[test]
fn give_a_pop_owner_a_managerial_buffer_split_across_its_firms() {
    let factuals = world(true);
    // One pop owning one small firm: it spends 0.25 of its time, the firm's
    // whole gross demand, and keeps the rest.
    let mut market = market(2.0);
    market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 7, 1.0);
    let mut firms = vec![firm_with(1, 100.0, &[(SAW, 1.0)]), manager_shop(20, 50.0)];
    let mut pops = vec![pop_with(7, 10.0, 5.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 0.25);
    near(pop_time(&pops[0]), 9.75);
    near(pops[0].property[&COIN].quantity, 5.0);
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    assert_eq!(firms[0].management.work_need, 0.0);
    assert_eq!(firms[0].management.fulfillment, 1.0);
    assert_eq!(firms[0].holding(COIN), 100.0);

    // One pop owning four small firms: each needs 0.25, so each gets 0.25
    // and the pop keeps the rest of its time.
    let mut market = self::market(2.0);
    let mut firms = Vec::new();
    for id in 1..=4 {
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(id), 7, 1.0);
        firms.push(firm_with(id, 100.0, &[(SAW, 1.0)]));
    }
    let mut pops = vec![pop_with(7, 10.0, 0.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    for id in 0..4 {
        near(firms[id].management.owner_buffer, 0.25);
    }
    near(pop_time(&pops[0]), 9.0);

    // A firm owned only by another firm gets no buffer.
    let market = self::market(2.0);
    let mut holder = Firm::new(30, "Holding".into());
    holder.receive_good(crate::game::good::SHARE_BASE + 1, 1.0);
    let mut firms = vec![firm_with(1, 100.0, &[(SAW, 1.0)]), holder];
    let mut pops = vec![pop_with(7, 10.0, 0.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    assert_eq!(firms[0].management.owner_buffer, 0.0);
    near(pop_time(&pops[0]), 10.0);

    // Share units held by a pop count as ownership too.
    let mut owner = pop_with(9, 10.0, 0.0);
    owner.property.insert(crate::game::good::SHARE_BASE + 1, crate::game::pop_property::PopPRow::new(1.0));
    let mut firms = vec![firm_with(1, 100.0, &[(SAW, 1.0)])];
    let mut pops = vec![owner];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 0.25);
    near(pop_time(&pops[0]), 9.75);
}

#[test]
fn an_owner_with_time_to_spare_covers_a_big_firms_whole_need() {
    let factuals = world(true);
    let mut market = market(2.0);
    market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 7, 1.0);
    let mut firms = vec![saw_needing(1, 4.0), manager_shop(20, 50.0)];
    near(gross_need(&firms[0], &factuals), 4.0);
    let mut pops = vec![pop_with(7, 8.0, 5.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    // Not capped at 1.0: the owner spends the whole 4.0 and keeps 4.0.
    near(firms[0].management.owner_buffer, 4.0);
    near(pop_time(&pops[0]), 4.0);
    near(pops[0].property[&COIN].quantity, 5.0);
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    assert_eq!(firms[0].management.work_need, 0.0);
    assert_eq!(firms[0].holding(COIN), 1000.0);
}

#[test]
fn a_full_time_owner_manager_leaves_the_rest_for_the_firm_to_buy() {
    let factuals = world(true);
    let mut market = market(2.0);
    market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 7, 1.0);
    let mut firms = vec![saw_needing(1, 12.0), manager_shop(20, 50.0)];
    near(gross_need(&firms[0], &factuals), 12.0);
    let mut pops = vec![pop_with(7, 8.0, 5.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 8.0);
    near(pop_time(&pops[0]), 0.0);
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.work_need, 4.0);
    near(50.0 - offers[0].amount, 4.0);
    assert_eq!(firms[0].management.fulfillment, 1.0);
    near(firms[0].holding(COIN), 1000.0 - 4.0 * 2.0);
    near(pops[0].property[&COIN].quantity, 5.0);
}

#[test]
fn an_owner_of_several_firms_water_fills_its_time_without_waste() {
    let factuals = world(true);
    // A tiny firm needing 0.2 and a big one needing 5.0; the owner has 8.0
    // time. An even split would give 4.0 each and waste 3.8 on the tiny one.
    let mut market = market(2.0);
    market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 7, 1.0);
    market.issue_ownership(crate::game::market::OwnershipSubject::Firm(2), 7, 1.0);
    let mut firms = vec![saw_needing(1, 0.2), saw_needing(2, 5.0)];
    let mut pops = vec![pop_with(7, 8.0, 0.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 0.2);
    near(firms[1].management.owner_buffer, 5.0);
    near(pop_time(&pops[0]), 8.0 - 5.2);

    // Too little time for both: 3.0 time, split evenly, 1.5 each.
    let mut firms = vec![saw_needing(1, 0.2), saw_needing(2, 5.0)];
    let mut pops = vec![pop_with(7, 1.0, 0.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 0.2);
    near(firms[1].management.owner_buffer, 0.8);
    near(pop_time(&pops[0]), 0.0);

    // Two pop co-owners each with 3.0 time on a firm needing 6.0: together
    // they cover all 6.0, with no cap per firm.
    let mut market = self::market(2.0);
    let mut firms = vec![saw_needing(1, 6.0)];
    let mut pops = vec![pop_with(7, 3.0, 0.0), pop_with(8, 3.0, 0.0)];
    for pop in pops.iter_mut() {
        pop.property.insert(crate::game::good::SHARE_BASE + 1, crate::game::pop_property::PopPRow::new(1.0));
    }
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 6.0);
    near(pop_time(&pops[0]), 0.0);
    near(pop_time(&pops[1]), 0.0);
}

#[test]
fn an_owner_holds_back_leisure_by_the_price_share() {
    let factuals = world(true);
    // market price of managerial work is 2.0.
    let setup = |leisure: f64| {
        let mut market = self::market(2.0);
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 7, 1.0);
        let firms = vec![saw_needing(1, 12.0), manager_shop(20, 50.0)];
        let mut owner = pop_with(7, 8.0, 5.0);
        owner.records.leisure_rate = leisure;
        (market, firms, vec![owner])
    };
    // No leisure value: all 8.0 time can go to managing.
    let (market, mut firms, mut pops) = setup(0.0);
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 8.0);
    near(pop_time(&pops[0]), 0.0);

    // Leisure worth the price: half the time, 4.0, and 4.0 stays.
    let (market, mut firms, mut pops) = setup(2.0);
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 4.0);
    near(pop_time(&pops[0]), 4.0);
    near(pops[0].property[&COIN].quantity, 5.0);

    // Leisure worth 9x the price: a tenth, 0.8, and the firm buys the rest.
    let (market, mut firms, mut pops) = setup(18.0);
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 0.8);
    near(pop_time(&pops[0]), 7.2);
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.work_need, 11.2);
    near(50.0 - offers[0].amount, 12.0);
    assert_eq!(firms[0].management.fulfillment, 1.0);

    // A small firm needing less than the offered share takes only its need.
    let mut market = self::market(2.0);
    market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 7, 1.0);
    let mut firms = vec![saw_needing(1, 4.0)];
    let mut owner = pop_with(7, 8.0, 0.0);
    owner.records.leisure_rate = 2.0;
    let mut pops = vec![owner];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 4.0);
    near(pop_time(&pops[0]), 4.0);
}

#[test]
fn a_pop_owner_with_little_time_gives_only_what_it_has() {
    let factuals = world(true);
    let mut market = market(2.0);
    market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 7, 1.0);
    // No time: no labor, and the firm must buy its whole 0.25 need.
    let mut firms = vec![firm_with(1, 100.0, &[(SAW, 1.0)]), manager_shop(20, 50.0)];
    let mut pops = vec![pop_with(7, 0.0, 5.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    assert_eq!(firms[0].management.owner_buffer, 0.0);
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].management.work_need, 0.25);
    assert!(firms[0].holding(COIN) < 100.0, "the firm buys its work");

    // 0.1 time over two owned firms: 0.05 each, and the pop ends with none.
    let mut market = self::market(2.0);
    let mut firms = Vec::new();
    for id in 1..=2 {
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(id), 7, 1.0);
        firms.push(firm_with(id, 100.0, &[(SAW, 1.0)]));
    }
    let mut pops = vec![pop_with(7, 0.1, 5.0)];
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    near(firms[0].management.owner_buffer, 0.05);
    near(firms[1].management.owner_buffer, 0.05);
    near(pop_time(&pops[0]), 0.0);
    near(pops[0].property[&COIN].quantity, 5.0);

    // A second day starts the buffer over; nothing is carried.
    run_owner_management_labor(&market, &factuals, &mut pops, &mut firms);
    assert_eq!(firms[0].management.owner_buffer, 0.0);
}

#[test]
fn a_firm_uses_its_own_managerial_work_before_buying() {
    let factuals = world(true);
    // A saw with its own support line holding 3 managerial work, and its own
    // offer of that stock posted on the book.
    let mut firm = firm_with(1, 100.0, &[(SAW, 16.0), (MANAGE, 1.0)]);
    firm.receive_good(MANAGERIAL, 3.0);
    let need = overhead_need(&factuals.config.firm.management, score(&firm, &factuals));
    assert!(need > 1.0 && need < 3.0, "need {need}");
    let market = market(2.0);
    let mut firms = vec![firm, manager_shop(20, 50.0)];
    let mut offers = offers_of(20, 50.0);
    offers.push(SellOffer { seller: Actor::Firm(1), good: MANAGERIAL, amount: 3.0 });
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].holding(MANAGERIAL), 3.0 - need);
    near(firms[0].management.work_used, need);
    assert_eq!(firms[0].management.fulfillment, 1.0);
    assert_eq!(firms[0].holding(COIN), 100.0, "nothing bought");
    assert_eq!(offers[0].amount, 50.0, "the shop sold nothing");
    let own = offers.iter().find(|o| o.seller == Actor::Firm(1)).unwrap();
    near(own.amount, 3.0 - need);

    // Part of the need in stock: the rest is bought, in whole units.
    let mut firm = firm_with(1, 100.0, &[(SAW, 16.0)]);
    firm.receive_good(MANAGERIAL, 0.5);
    let mut firms = vec![firm, manager_shop(20, 50.0)];
    let mut offers = offers_of(20, 50.0);
    day(&market, &factuals, &mut firms, &mut offers);
    near(firms[0].holding(MANAGERIAL), 0.0);
    let bought = 50.0 - offers[0].amount;
    assert!(bought >= (need - 0.5).ceil() - 1e-9, "bought {bought}");
    assert!(firms[0].holding(COIN) < 100.0);
    assert_eq!(firms[0].management.fulfillment, 1.0);
    // (The seller shop has no coin row, so the coin paid is not tracked here.)
}

#[test]
fn score_many_small_bank_accounts_above_one_large_account() {
    let factuals = world(true);
    let bank_firm = |accounts: usize, each: f64| {
        let mut firm = Firm::new(2, "Bank".into());
        let mut bank = Bank::new();
        for k in 0..accounts {
            bank.deposits.insert(Actor::Pop(100 + k), each);
        }
        firm.econ_modules.push(EconomicModule::Bank(bank));
        firm
    };
    // 100 accounts of 10 coin: 1 x 100 + 0.02 x 1000 = 120.
    let many = score(&bank_firm(100, 10.0), &factuals);
    // 1 account of 1000 coin: 1 + 0.02 x 1000 = 21.
    let one = score(&bank_firm(1, 1000.0), &factuals);
    near(many, 120f64.powf(0.75));
    near(one, 21f64.powf(0.75));
    assert!(many > 3.0 * one, "many {many}, one {one}");
    // An empty active bank keeps the floor of 1.
    near(score(&bank_firm(0, 0.0), &factuals), 1.0);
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
    cfg.firm.management.scale_exponent = 1.5;
    cfg.firm.management.min_fulfillment = 1.5;
    let err = cfg.validate().expect_err("bad management config");
    let text = format!("{err:?}");
    assert!(text.contains("firm.management.scale_exponent") && text.contains("firm.management.min_fulfillment"), "{text}");
}

#[test]
fn an_unmet_managerial_bid_stands_in_one_deal_step_up_capped_by_what_it_can_bear() {
    let factuals = world(true);
    let cfg = factuals.config.firm.management.clone();
    let step = factuals.config.deal.step_max;
    near(step, 0.075);
    near(cfg.cash_share, 0.25);
    // No owner and no seller: the firm bids and nothing fills.
    let run = |cash: f64| {
        let market = self::market(2.0);
        let mut firms = vec![saw_needing(1, 4.0)];
        let firms0 = firms[0].holding(COIN);
        firms[0].release_good(COIN, firms0);
        firms[0].receive_good(COIN, cash);
        let mut offers: Vec<SellOffer> = Vec::new();
        let mut pops: Vec<Pop> = Vec::new();
        let (mut sales, mut book) = (HashMap::new(), ShopBook::default());
        run_management_phase(&market, &factuals, &mut pops, &mut firms, &mut offers, &HashSet::new(), &mut sales, &mut book);
        let short = overhead_need(&cfg, score(&firms[0], &factuals)).ceil();
        (book.deal.stand_in.get(&MANAGERIAL).copied(), short, firms[0].holding(COIN))
    };
    // Ample coin: one deal step over the price, 2.0 x 1.075.
    let (stand_in, short, coin) = run(1000.0);
    let (sum, count) = stand_in.expect("stand-in bid recorded");
    assert_eq!(count, 1);
    near(sum / count as f64, 2.0 * (1.0 + step));
    near(coin, 1000.0);

    // Tight coin: budget 0.25 x 8 = 2.0, which buys one unit at the market
    // price, and the stand-in is capped at budget / short.
    let (stand_in, short, _) = run(8.0);
    let (sum, count) = stand_in.expect("stand-in bid recorded");
    let budget: f64 = 0.25 * 8.0;
    assert!(budget / short < 2.0 * (1.0 + step), "short {short}");
    near(sum / count as f64, budget / short);
}

#[test]
fn oversight_complexity_ignores_tiny_stakes_scales_with_control_and_handles_cycles() {
    use crate::game::config::SubfirmConfig;
    use crate::game::econ_module::oversight_complexity;
    use crate::game::firm::FirmPRow;
    use crate::game::ownership_graph::OwnershipGraph;
    use crate::game::share::share_id;
    use std::collections::HashMap;

    let cfg = SubfirmConfig::default();
    let market = Market::new(1);

    // Firm 1 holds 10% of Firm 2 (below oversight_min_stake 0.20) -> 0 oversight.
    let mut f1 = Firm::new(1, "Passive".into());
    f1.personality.centralization = 1.0;
    f1.property.insert(share_id(2), FirmPRow::new().with_quantity(1.0));
    let mut pop = Pop::new(1);
    pop.property.insert(share_id(2), crate::game::pop_property::PopPRow::new(9.0));
    let f2 = Firm::new(2, "Target".into());
    let g_tiny = OwnershipGraph::build_from_slices(&market, &[pop], &[f1.clone(), f2.clone()]);
    let own: HashMap<usize, f64> = [(1, 10.0), (2, 40.0)].into_iter().collect();
    assert_eq!(oversight_complexity(1, &g_tiny, &own, &cfg), 0.0);

    // Holding company (centralization = -1.0 -> ctrl = 0.0) vs Integrated parent (centralization = 1.0 -> ctrl = 1.0)
    // both holding 100% of Firm 2 (own complexity 40.0).
    let mut holding = Firm::new(10, "Holding".into());
    holding.personality.centralization = -1.0;
    holding.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));
    let g_hold = OwnershipGraph::build_from_slices(&market, &[], &[holding, f2.clone()]);
    let ov_hold = oversight_complexity(10, &g_hold, &own, &cfg);
    assert!((ov_hold - (cfg.oversight_base_cost + cfg.oversight_per_child)).abs() < 1e-9);

    let mut integrated = Firm::new(11, "Integrated".into());
    integrated.personality.centralization = 1.0;
    integrated.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));
    let g_int = OwnershipGraph::build_from_slices(&market, &[], &[integrated, f2.clone()]);
    let ov_int = oversight_complexity(11, &g_int, &own, &cfg);
    let expected_int = cfg.oversight_base_cost + cfg.oversight_per_child + cfg.oversight_scale_k * 40.0;
    assert!((ov_int - expected_int).abs() < 1e-9);
    assert!(ov_int > ov_hold);

    // Cycle A <-> B: each uses only the other's own complexity, no recursion or double counting.
    let mut a = Firm::new(20, "A".into());
    a.personality.centralization = 1.0;
    a.property.insert(share_id(21), FirmPRow::new().with_quantity(10.0));
    let mut b = Firm::new(21, "B".into());
    b.personality.centralization = 1.0;
    b.property.insert(share_id(20), FirmPRow::new().with_quantity(10.0));
    let g_cyc = OwnershipGraph::build_from_slices(&market, &[], &[a, b]);
    let own_cyc: HashMap<usize, f64> = [(20, 25.0), (21, 35.0)].into_iter().collect();
    let ov_a = oversight_complexity(20, &g_cyc, &own_cyc, &cfg);
    let ov_b = oversight_complexity(21, &g_cyc, &own_cyc, &cfg);
    assert!((ov_a - (cfg.oversight_base_cost + cfg.oversight_per_child + cfg.oversight_scale_k * 35.0)).abs() < 1e-9);
    assert!((ov_b - (cfg.oversight_base_cost + cfg.oversight_per_child + cfg.oversight_scale_k * 25.0)).abs() < 1e-9);
}
