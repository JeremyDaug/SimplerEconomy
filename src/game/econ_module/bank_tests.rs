//! Unit and PlayState ledger tests for Basic Banking (`EconomicModule::Bank`),
//! sovereign bonds, dynamic foreign debt, and edge-case liquidation/pop-prune hooks.

use std::collections::{HashMap, HashSet};

use crate::game::actors::Actors;
use crate::game::demographic_source::DemographicSource;
use crate::game::desire::{DesireTarget, DesireTargetType};
use crate::game::ledger::CoinLedger;
use crate::game::scalingfactor::ScalingFactor;

use crate::game::actor::Actor;
use crate::game::desire::Desire;
use crate::game::econ_module::{
    run_bank_phase, Bank, EconomicModule, Loan, BANK_DEFAULT_RESERVE_RATIO,
    BANK_LIQUIDITY_BUFFER, BANK_MIN_SPREAD, BANK_RESERVE_BUFFER, LOAN_DEFAULT_DAYS,
};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::Good;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::nation::Nation;
use crate::game::pop::Pop;
use crate::game::pop_property::PopPRow;
use crate::playstate::PlayState;

const COIN: usize = 1;
const BREAD: usize = 2;

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "expected {a} ≈ {b} (diff {})", (a - b).abs());
}

fn make_good(id: usize, name: &str) -> Good {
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

fn base_factuals() -> Factuals {
    let mut f = Factuals::new();
    f.goods.insert(crate::game::good::TIME, make_good(crate::game::good::TIME, "time"));
    f.goods.insert(COIN, make_good(COIN, "duckats"));
    f.goods.insert(BREAD, make_good(BREAD, "bread"));
    f
}

fn base_market() -> Market {
    let mut m = Market::new(1);
    m.currencies.push(COIN);
    m.amv.insert(COIN, 1.0);
    m.amv.insert(BREAD, 1.0);
    m
}

fn pop_with_coin(id: usize, coin: f64, bread_need: f64) -> Pop {
    let mut p = Pop::new(id);
    p.demographics.household.count = 10.0;
    if coin > 0.0 {
        p.property.insert(COIN, PopPRow::new(coin));
    }
    if bread_need > 0.0 {
        p.desires[0].push(Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(BREAD, DesireTargetType::Consume, 1.0)],
            amount: bread_need,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay: 1.0,
        });
    }
    p
}

fn bank_firm(id: usize, cash: f64) -> Firm {
    let mut f = Firm::new(id, "First Bank".into());
    f.receive_good(COIN, cash);
    f.econ_modules.push(EconomicModule::new_bank());
    f
}

fn total_coin_slice(pops: &[Pop], firms: &[Firm]) -> f64 {
    let p: f64 = pops.iter().map(|p| p.holding(COIN)).sum();
    let f: f64 = firms.iter().map(|f| f.holding(COIN)).sum();
    p + f
}

#[test]
fn deposits_withdrawals_interest_and_coin_conservation() {
    let factuals = base_factuals();
    let market = base_market();
    // Pop 1 has 100 coin and needs 1 bread/day (day_savings = 10, keep = 30 -> spare 70 -> deposits 35).
    let mut pops = vec![pop_with_coin(1, 100.0, 10.0)];
    let mut firms = vec![bank_firm(10, 50.0)];
    let total_before = total_coin_slice(&pops, &firms);

    run_bank_phase(&market, &factuals, &mut pops, &mut firms);
    near(total_coin_slice(&pops, &firms), total_before);
    let bank = firms[0].bank().expect("bank");
    let dep = bank.deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0);
    assert!(dep > 30.0, "pop should deposit spare coin, got {dep}");
    assert!(bank.stats.interest_paid > 0.0, "bank should pay deposit interest");

    // Drain pop's cash below withdraw threshold (1.5 * 10 = 15) -> pop withdraws from bank.
    let pop_cash = pops[0].holding(COIN);
    pops[0].pay_out(COIN, pop_cash - 2.0);
    let total_mid = total_coin_slice(&pops, &firms);
    run_bank_phase(&market, &factuals, &mut pops, &mut firms);
    near(total_coin_slice(&pops, &firms), total_mid);
    assert!(pops[0].holding(COIN) >= 14.9, "pop should withdraw to cover basic needs, got {}", pops[0].holding(COIN));
    assert!(firms[0].bank().unwrap().stats.withdrawals_paid > 0.0);
}

#[test]
fn cash_tight_bank_capitalizes_deposit_interest_without_minting() {
    let factuals = base_factuals();
    let market = base_market();
    // Pop 1 has exact buffer so it neither deposits nor withdraws.
    let mut pops = vec![pop_with_coin(1, 20.0, 10.0)];
    // Bank has 100 in deposits, reserve_ratio 0.25 (req = 25), but only 25 cash (zero excess).
    let mut firms = vec![bank_firm(10, 25.0)];
    firms[0].bank_mut().unwrap().deposits.insert(Actor::Pop(1), 100.0);
    let total_before = total_coin_slice(&pops, &firms);

    run_bank_phase(&market, &factuals, &mut pops, &mut firms);
    near(total_coin_slice(&pops, &firms), total_before);
    let bank = firms[0].bank().unwrap();
    let new_dep = bank.deposits[&Actor::Pop(1)];
    assert!(new_dep > 100.0, "interest should capitalize into deposit balance when cash-tight: {new_dep}");
    near(firms[0].holding(COIN), 25.0);
}

#[test]
fn pro_rata_bank_run_queuing_never_overdraws_and_clears_when_cash_returns() {
    let factuals = base_factuals();
    let market = base_market();
    // Two pops with 0 cash each need 15 coin (1.5 * 10), total requested = 30.
    // Bank holds only 12 coin -> pays 40% pro rata (6 each) and queues 9 each.
    let mut pops = vec![pop_with_coin(1, 0.0, 10.0), pop_with_coin(2, 0.0, 10.0)];
    let mut firms = vec![bank_firm(10, 12.0)];
    {
        let b = firms[0].bank_mut().unwrap();
        b.deposits.insert(Actor::Pop(1), 50.0);
        b.deposits.insert(Actor::Pop(2), 50.0);
    }
    let total_before = total_coin_slice(&pops, &firms);

    run_bank_phase(&market, &factuals, &mut pops, &mut firms);
    near(total_coin_slice(&pops, &firms), total_before);
    near(firms[0].holding(COIN), 0.0);
    near(pops[0].holding(COIN), 6.0);
    near(pops[1].holding(COIN), 6.0);
    let b = firms[0].bank().unwrap();
    near(b.pending_withdrawals.get(&Actor::Pop(1)).copied().unwrap_or(0.0), 9.0);
    near(b.pending_withdrawals.get(&Actor::Pop(2)).copied().unwrap_or(0.0), 9.0);

    // Liquidity returns to bank -> queued withdrawals clear.
    firms[0].receive_good(COIN, 40.0);
    let total_mid = total_coin_slice(&pops, &firms);
    run_bank_phase(&market, &factuals, &mut pops, &mut firms);
    near(total_coin_slice(&pops, &firms), total_mid);
    let b2 = firms[0].bank().unwrap();
    assert!(b2.pending_withdrawals.is_empty(), "queued withdrawals must clear once liquidity returns");
    assert!(pops[0].holding(COIN) >= 14.9);
    assert!(pops[1].holding(COIN) >= 14.9);
}

#[test]
fn reserve_need_and_reserve_ratio_shield_depositor_funds_from_dividends() {
    let factuals = base_factuals();
    let mut market = base_market();
    let mut b = Bank::new();
    b.deposits.insert(Actor::Pop(1), 200.0);
    // Lendable cash respects reserve_ratio + liquidity buffer.
    let expected_floor = 200.0 * (BANK_DEFAULT_RESERVE_RATIO + BANK_LIQUIDITY_BUFFER);
    near(b.lendable_cash(100.0), 100.0 - expected_floor);
    near(b.lendable_cash(expected_floor - 5.0), 0.0);
    // reserve_need protects deposits * (1 + buffer) capped at firm cash.
    near(b.reserve_need(300.0), 200.0 * (1.0 + BANK_RESERVE_BUFFER));
    near(b.reserve_need(150.0), 150.0);

    // Market::pay_owners must not pay out depositor funds as shareholder dividends.
    let mut pops = vec![pop_with_coin(1, 0.0, 10.0)];
    let mut firms = vec![bank_firm(10, 200.0)];
    firms[0].bank_mut().unwrap().deposits.insert(Actor::Pop(1), 200.0);
    market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);
    let paid = market.pay_owners(&factuals, &mut pops, &mut firms);
    let total_paid: f64 = paid.values().sum();
    near(total_paid, 0.0);
    near(firms[0].holding(COIN), 200.0);
}

#[test]
fn firm_and_pop_loans_originate_amortize_and_default_after_missed_days() {
    let factuals = base_factuals();
    let market = base_market();
    // Pop 1 is short of basic needs (0 cash, needs 10). Firm 20 is short of working capital.
    let mut pops = vec![pop_with_coin(1, 0.0, 1.0)];
    let mut borrower_firm = Firm::new(20, "Bakery".into());
    borrower_firm.reserve_target = 30.0;
    let mut firms = vec![bank_firm(10, 200.0), borrower_firm];
    let total_before = total_coin_slice(&pops, &firms);

    run_bank_phase(&market, &factuals, &mut pops, &mut firms);
    near(total_coin_slice(&pops, &firms), total_before);
    let b = firms[0].bank().unwrap();
    assert!(b.loans.iter().any(|l| l.borrower == Actor::Firm(20)), "firm loan should originate");
    assert!(b.loans.iter().any(|l| l.borrower == Actor::Pop(1)), "pop loan should originate");
    assert!(firms[1].holding(COIN) > 0.0);
    assert!(pops[0].holding(COIN) > 0.0);

    // Day 2: both borrowers have cash and make an amortized payment.
    let prin_before = firms[0].bank().unwrap().total_loans();
    run_bank_phase(&market, &factuals, &mut pops, &mut firms);
    near(total_coin_slice(&pops, &firms), total_before);
    let b2 = firms[0].bank().unwrap();
    assert!(b2.stats.interest_earned > 0.0, "bank should earn loan interest");
    assert!(b2.stats.loans_repaid > 0.0, "bank should collect principal repayment");
    assert!(b2.total_loans() < prin_before + 1e-6);

    // Force a borrower to have 0 cash for LOAN_DEFAULT_DAYS -> loan defaults and is written off.
    let mut pops2 = vec![pop_with_coin(1, 0.0, 0.0)]; // bread_need=0 so no new pop loan
    let mut firms2 = vec![bank_firm(10, 100.0)];
    firms2[0].bank_mut().unwrap().loans.push(Loan::new(Actor::Pop(1), 20.0, 0.002, 30));
    let total2 = total_coin_slice(&pops2, &firms2);
    for _ in 0..LOAN_DEFAULT_DAYS {
        run_bank_phase(&market, &factuals, &mut pops2, &mut firms2);
    }
    near(total_coin_slice(&pops2, &firms2), total2);
    let b_def = firms2[0].bank().unwrap();
    assert!(b_def.loans.is_empty(), "defaulted loan must be written off after LOAN_DEFAULT_DAYS");
    near(b_def.stats.loan_defaults, 20.0);
}

#[test]
fn rate_adjustment_preserves_spread_and_responds_to_liquidity() {
    let mut b = Bank::new();
    b.deposits.insert(Actor::Pop(1), 100.0);
    let dep0 = b.deposit_rate;
    let loan0 = b.loan_rate;
    // Tight cash -> rates move up.
    b.adjust_rates(26.0);
    assert!(b.deposit_rate > dep0);
    assert!(b.loan_rate > loan0);
    assert!(b.loan_rate >= b.deposit_rate + BANK_MIN_SPREAD - 1e-12);

    // Flush cash -> rates move down.
    let dep1 = b.deposit_rate;
    let loan1 = b.loan_rate;
    b.adjust_rates(95.0);
    assert!(b.deposit_rate < dep1);
    assert!(b.loan_rate < loan1);
    assert!(b.loan_rate >= b.deposit_rate + BANK_MIN_SPREAD - 1e-12);
}

#[test]
fn government_lender_selection_prefers_cheaper_source_and_falls_back_to_printed() {
    let mut nation = Nation::new(1, "TestRealm");
    nation.revenue_ema = 10.0; // debt_cap = 10 * gov_debt_cap_days (~600)
    let cap = nation.debt_cap();

    // Case A: domestic bank bond_rate < foreign_rate -> bank first, then foreign, then printed.
    let mut bank = bank_firm(10, 100.0);
    bank.bank_mut().unwrap().loan_rate = 0.0008; // bond_rate ~ 0.00068 < foreign_rate (0.001)
    let mut firms = HashMap::new();
    firms.insert(10, bank);

    let out_a = nation.borrow_shortfall_capped_map(COIN, cap, &mut firms);
    assert!(out_a.from_banks > 0.0, "cheaper domestic bank must lend first");
    assert!(out_a.from_foreign > 0.0, "foreign lenders fill second");
    assert!(out_a.minted > 0.0, "printed debt fills last-resort remainder");
    near(out_a.total(), cap);
    near(nation.bonds_principal(), out_a.from_banks);
    near(nation.foreign_debt, out_a.from_foreign);
    near(nation.debt, out_a.minted);
    near(firms[&10].holding(COIN), 100.0 - out_a.from_banks);

    // Case B: foreign_rate < domestic bank bond_rate -> foreign first, bank untouched if foreign covers it.
    let mut nation_b = Nation::new(2, "CheapForeign");
    nation_b.revenue_ema = 10.0;
    nation_b.foreign_rate = 0.0005;
    let mut pricey_bank = bank_firm(11, 200.0);
    pricey_bank.bank_mut().unwrap().loan_rate = 0.005; // bond_rate = 0.00425 >> 0.0005
    let mut firms_b = HashMap::new();
    firms_b.insert(11, pricey_bank);

    let out_b = nation_b.borrow_shortfall_capped_map(COIN, 50.0, &mut firms_b);
    near(out_b.from_foreign, 50.0);
    near(out_b.from_banks, 0.0);
    near(out_b.minted, 0.0);
    near(firms_b[&11].holding(COIN), 200.0);
}

#[test]
fn dynamic_foreign_rate_rises_on_draws_relaxes_on_repayment_and_spikes_on_default() {
    let mut nation = Nation::new(1, "DynamicRealm");
    nation.revenue_ema = 10.0;
    let r0 = nation.foreign_rate;
    let mut firms = HashMap::new();

    // Drawing foreign funds pushes foreign_rate up like a price.
    let out = nation.borrow_shortfall_capped_map(COIN, 200.0, &mut firms);
    assert!(out.from_foreign > 0.0);
    let r_after_draw = nation.foreign_rate;
    assert!(r_after_draw > r0, "foreign_rate must rise on foreign draw: {r_after_draw} vs {r0}");

    // Repaying foreign debt with low utilization relaxes foreign_rate back toward base.
    nation.receive(COIN, 500.0);
    let svc = nation.service_debt_with_firms(COIN, 0.0, &mut firms);
    assert!(svc.foreign_paid > 0.0);
    assert!(nation.foreign_rate < r_after_draw, "foreign_rate must relax on repayment");

    // Sovereign default wipes bonds & foreign debt, books bank loss, and spikes foreign_rate.
    let mut bank = bank_firm(10, 100.0);
    bank.bank_mut().unwrap().loan_rate = 0.0006;
    firms.insert(10, bank);
    let b_out = nation.borrow_shortfall_capped_map(COIN, 150.0, &mut firms);
    assert!(b_out.from_banks > 0.0 && b_out.from_foreign > 0.0);
    let rate_pre_default = nation.foreign_rate;
    nation.complete_default_with_firms(50, &mut firms);
    near(nation.debt, 0.0);
    near(nation.foreign_debt, 0.0);
    assert!(nation.bonds.is_empty());
    assert!(nation.foreign_rate > rate_pre_default, "default must spike foreign_rate");
    near(firms[&10].bank().unwrap().stats.bond_defaults, b_out.from_banks);
}

#[test]
fn bank_closure_and_dying_borrower_settle_before_shareholders_with_exact_ledger() {
    let mut state = PlayState {
        factuals: base_factuals(),
        market: base_market(),
        actors: Actors::new(),
        ledger: CoinLedger::default(),
        turn: 0,
        is_paused: false,
    };

    // Pops: 1 (shareholder), 2 (depositor A), 3 (depositor B).
    for id in [1usize, 2, 3] {
        let p = pop_with_coin(id, 10.0, 0.0);
        state.actors.pops.insert(id, p);
        state.market.pops.insert(id);
    }

    // Closing bank firm 10 holds 60 coin, owes 50 to pop 2 and 50 to pop 3 (100 total).
    // Pop 1 is shareholder -> depositors get 30 each pro rata, shareholder gets 0!
    let mut dead_bank = bank_firm(10, 60.0);
    dead_bank.bank_mut().unwrap().deposits.insert(Actor::Pop(2), 50.0);
    dead_bank.bank_mut().unwrap().deposits.insert(Actor::Pop(3), 50.0);
    dead_bank.dead = true;
    state.actors.firms.insert(10, dead_bank);
    state.market.firms.insert(10);
    state.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);

    // Live bank firm 11 lent 40 to dying firm 20 (which holds 25 coin, owned by pop 1).
    // Live bank must recover all 25 before shareholder pop 1 gets 0, and write off 15 loss.
    let mut live_bank = bank_firm(11, 50.0);
    live_bank.bank_mut().unwrap().loans.push(Loan::new(Actor::Firm(20), 40.0, 0.002, 30));
    state.actors.firms.insert(11, live_bank);
    state.market.firms.insert(11);
    state.market.issue_ownership(OwnershipSubject::Firm(11), 1, 1.0);

    let mut dying_borrower = Firm::new(20, "Failing Mill".into());
    dying_borrower.receive_good(COIN, 25.0);
    dying_borrower.dead = true;
    state.actors.firms.insert(20, dying_borrower);
    state.market.firms.insert(20);
    state.market.issue_ownership(OwnershipSubject::Firm(20), 1, 1.0);

    let mut day = state.open_ledger_day();
    state.liquidate_dead_firms(&mut day);
    state.close_ledger_day(&mut day);

    assert!(day.coins[&COIN].balances(), "ledger must balance: {:?}", day.coins[&COIN]);
    near(state.actors.pops[&1].holding(COIN), 10.0); // shareholder received 0
    near(state.actors.pops[&2].holding(COIN), 40.0); // 10 + 30 pro rata
    near(state.actors.pops[&3].holding(COIN), 40.0); // 10 + 30 pro rata
    near(state.actors.firms[&11].holding(COIN), 75.0); // 50 + 25 recovered
    let lb = state.actors.firms[&11].bank().unwrap();
    assert!(lb.loans.is_empty());
    near(lb.stats.loans_repaid, 25.0);
    near(lb.stats.loan_defaults, 15.0);
}

#[test]
fn pop_merge_migrates_and_pop_prune_writes_off_bank_books_with_exact_ledger() {
    let mut state = PlayState {
        factuals: base_factuals(),
        market: base_market(),
        actors: Actors::new(),
        ledger: CoinLedger::default(),
        turn: 0,
        is_paused: false,
    };

    // Pop 1 (healthy) and Pop 2 (dying < 1 household, same species/culture/religion -> merges into Pop 1).
    let p1 = pop_with_coin(1, 20.0, 0.0);
    let mut p2 = pop_with_coin(2, 5.0, 0.0);
    p2.demographics.household.count = 0.5;
    state.actors.pops.insert(1, p1);
    state.actors.pops.insert(2, p2);
    state.market.pops.insert(1);
    state.market.pops.insert(2);

    let mut bank = bank_firm(10, 100.0);
    bank.bank_mut().unwrap().deposits.insert(Actor::Pop(2), 30.0);
    bank.bank_mut().unwrap().loans.push(Loan::new(Actor::Pop(2), 12.0, 0.002, 30));
    state.actors.firms.insert(10, bank);
    state.market.firms.insert(10);

    let mut day = state.open_ledger_day();
    state.prune_pops(&mut day);
    state.close_ledger_day(&mut day);
    assert!(day.coins[&COIN].balances(), "merge ledger must balance");
    let b = state.actors.firms[&10].bank().unwrap();
    near(b.deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0), 30.0);
    assert!(!b.deposits.contains_key(&Actor::Pop(2)));
    assert_eq!(b.loans.len(), 1);
    assert_eq!(b.loans[0].borrower, Actor::Pop(1));

    // Now Pop 1 itself dies with no merge target -> bank writes off deposit & loan, ledger balances.
    state.actors.pops.get_mut(&1).unwrap().demographics.household.count = 0.5;
    let mut day2 = state.open_ledger_day();
    state.prune_pops(&mut day2);
    state.close_ledger_day(&mut day2);
    assert!(day2.coins[&COIN].balances(), "prune ledger must balance: {:?}", day2.coins[&COIN]);
    let b2 = state.actors.firms[&10].bank().unwrap();
    assert!(b2.deposits.is_empty());
    assert!(b2.loans.is_empty());
    near(b2.stats.loan_defaults, 12.0);
}

#[test]
fn multi_turn_playstate_with_bank_bonds_and_foreign_debt_keeps_ledger_exact() {
    let mut state = PlayState {
        factuals: base_factuals(),
        market: base_market(),
        actors: Actors::new(),
        ledger: CoinLedger::default(),
        turn: 0,
        is_paused: false,
    };

    let p1 = pop_with_coin(1, 200.0, 1.0);
    let p2 = pop_with_coin(2, 5.0, 1.0);
    state.actors.pops.insert(1, p1);
    state.actors.pops.insert(2, p2);
    state.market.pops.insert(1);
    state.market.pops.insert(2);

    let bank = bank_firm(10, 100.0);
    state.actors.firms.insert(10, bank);
    state.market.firms.insert(10);
    state.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);

    let mut nation = Nation::new(1, "LedgerRealm");
    nation.revenue_ema = 20.0;
    nation.ruler = Some(1);
    nation.foreign_debt = 15.0;
    nation.bonds.push(crate::game::nation::BondHolding {
        holder: Actor::Firm(10),
        principal: 10.0,
        rate: 0.001,
    });
    nation.receive(COIN, 60.0);
    state.actors.nations.insert(1, nation);

    for _ in 0..15 {
        state.advance_turn();
        let day = state.ledger.days.last().expect("ledger day");
        assert!(
            day.coins[&COIN].imbalance().abs() < 1e-9,
            "turn {} ledger imbalance {}: {:?}",
            day.turn,
            day.coins[&COIN].imbalance(),
            day.coins[&COIN]
        );
    }
}
