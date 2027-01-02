//! Unit and PlayState ledger tests for Basic Banking (`EconomicModule::Bank`),
//! sovereign bonds, dynamic foreign debt, and edge-case liquidation/pop-prune hooks.

use crate::game::util::{HashMap, HashSet};

use crate::game::actors::Actors;
use crate::game::demographic_source::DemographicSource;
use crate::game::desire::{DesireTarget, DesireTargetType};
use crate::game::ledger::CoinLedger;
use crate::game::scalingfactor::ScalingFactor;

use crate::game::actor::Actor;
use crate::game::desire::Desire;
use crate::game::econ_module::{
    early_paydown_share, firm_min_deposit_rate, grant_investment_loan, line_boost, investment_debt, investment_offer, investment_pays, investment_safety_margin,
    pop_min_deposit_rate, run_bank_phase, Bank, EconomicModule, Loan, LoanKind, LOAN_INVESTMENT_MAX_LEVERAGE,
    LOAN_INVESTMENT_MIN_AGGRESSION, LOAN_INVESTMENT_TERM_DAYS, LOAN_DEFAULT_TERM_DAYS,
    BANK_DEFAULT_RESERVE_RATIO, BANK_FOUNDING_MIN_RETURN, BANK_MIN_DEPOSIT_RATE, BANK_RATE_WITHDRAW_SHARE,
    BANK_RATE_WITHDRAW_ZERO_SHARE, BANK_WITHDRAW_HYSTERESIS_MULT,
    BANK_LIQUIDITY_BUFFER, BANK_MIN_SPREAD, BANK_RESERVE_BUFFER, LOAN_DEFAULT_DAYS,
};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::Good;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::nation::Nation;
use crate::game::pop::{Pop, SellOffer, ShopBook};
use crate::game::econ_module::run_market_phase;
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
        decay_result: HashMap::default(),
        mass: 1.0,
        volume: 0.0,
        tags: HashSet::default(),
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
    let mut market = base_market();
    // Pop 1 has 100 coin and needs 1 bread/day (day_savings = 10, keep = 30 -> spare 70 -> deposits 35).
    let mut pops = vec![pop_with_coin(1, 100.0, 10.0)];
    let mut firms = vec![bank_firm(10, 50.0)];
    let total_before = total_coin_slice(&pops, &firms);

    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_before);
    let bank = firms[0].bank().expect("bank");
    let dep = bank.deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0);
    assert!(dep > 30.0, "pop should deposit spare coin, got {dep}");
    assert!(bank.stats.interest_paid > 0.0, "bank should pay deposit interest");

    // Drain pop's cash below withdraw threshold (1.5 * 10 = 15) -> pop withdraws from bank.
    let pop_cash = pops[0].holding(COIN);
    pops[0].pay_out(COIN, pop_cash - 2.0);
    let total_mid = total_coin_slice(&pops, &firms);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_mid);
    assert!(pops[0].holding(COIN) >= 14.9, "pop should withdraw to cover basic needs, got {}", pops[0].holding(COIN));
    assert!(firms[0].bank().unwrap().stats.withdrawals_paid > 0.0);
}

#[test]
fn cash_tight_bank_capitalizes_deposit_interest_without_minting() {
    let factuals = base_factuals();
    let mut market = base_market();
    // Pop 1 has exact buffer so it neither deposits nor withdraws.
    let mut pops = vec![pop_with_coin(1, 20.0, 10.0)];
    // Bank has 100 in deposits, reserve_ratio 0.25 (req = 25), but only 25 cash (zero excess).
    let mut firms = vec![bank_firm(10, 25.0)];
    firms[0].bank_mut().unwrap().deposits.insert(Actor::Pop(1), 100.0);
    let total_before = total_coin_slice(&pops, &firms);

    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_before);
    let bank = firms[0].bank().unwrap();
    let new_dep = bank.deposits[&Actor::Pop(1)];
    assert!((new_dep - 100.0).abs() < 1e-6, "cash-tight interest must not capitalize into the deposit balance: {new_dep}");
    near(firms[0].holding(COIN), 25.0);
}

#[test]
fn pro_rata_bank_run_queuing_never_overdraws_and_clears_when_cash_returns() {
    let factuals = base_factuals();
    let mut market = base_market();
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

    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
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
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_mid);
    let b2 = firms[0].bank().unwrap();
    assert!(b2.deposit_rate <= 1e-12, "a bank with no loan income should not keep a deposit rate");
    assert!(b2.pending_withdrawals.values().all(|v| *v >= 0.0));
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
    let mut market = base_market();
    // Pop 1 is short of basic needs (0 cash, needs 10). Firm 20 is short of working capital.
    let mut pops = vec![pop_with_coin(1, 0.0, 1.0)];
    let mut borrower_firm = Firm::new(20, "Bakery".into());
    borrower_firm.reserve_target = 30.0;
    let mut firms = vec![bank_firm(10, 200.0), borrower_firm];
    let total_before = total_coin_slice(&pops, &firms);

    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_before);
    let b = firms[0].bank().unwrap();
    assert!(b.loans.iter().any(|l| l.borrower == Actor::Firm(20)), "firm loan should originate");
    assert!(b.loans.iter().any(|l| l.borrower == Actor::Pop(1)), "pop loan should originate");
    assert!(firms[1].holding(COIN) > 0.0);
    assert!(pops[0].holding(COIN) > 0.0);

    // Day 2: both borrowers have cash and make an amortized payment.
    let prin_before = firms[0].bank().unwrap().total_loans();
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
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
        run_bank_phase(&mut market, &factuals, &mut pops2, &mut firms2, None);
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
    // 120 lent out gives deposit capacity 200, so 100 of deposits is neither full nor starved.
    b.loans.push(Loan::new(Actor::Pop(2), 120.0, 0.0015, 30));
    let dep0 = b.deposit_rate;
    let loan0 = b.loan_rate;
    // Tight cash -> rates move up.
    b.adjust_rates(26.0, 0.0);
    assert!(b.deposit_rate <= dep0 + 1e-12, "thin reserves without queued withdrawals must not raise the deposit rate");
    assert!(b.loan_rate > loan0);
    assert!(b.loan_rate >= b.deposit_rate + BANK_MIN_SPREAD - 1e-12);

    // Flush cash -> rates move down.
    let dep1 = b.deposit_rate;
    let loan1 = b.loan_rate;
    b.adjust_rates(95.0, 0.0);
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
    let mut firms = HashMap::default();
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
    let mut firms_b = HashMap::default();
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
    let mut firms = HashMap::default();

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
        player_pop: None,
        player_firm: None,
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
    crate::game::econ_module::run_bank_closure(
        &state.market,
        state.turn,
        &state.factuals,
        &mut state.actors.pops,
        &mut state.actors.firms,
        &mut state.actors.institutions,
        &mut state.actors.nations,
    );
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
        player_pop: None,
        player_firm: None,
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
        player_pop: None,
        player_firm: None,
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

// ---------------------------------------------------------------------------
// Deposit capacity, minimum deposit rates, rate-triggered withdrawals, and
// deposits counted as savings.
// ---------------------------------------------------------------------------

fn bank_at_rate(firm: &mut Firm, rate: f64) {
    firm.bank_mut().expect("bank").deposit_rate = rate;
}

#[test]
fn bank_refuses_deposits_beyond_its_capacity_but_a_new_bank_takes_a_seed_pool() {
    let factuals = base_factuals();
    let mut market = base_market();
    // Three rich pops would each deposit ~485. A brand-new bank (equity 20, no loans)
    // has a seed capacity of max(2 * 20, 40) = 40 and refuses the rest.
    let mut pops = vec![
        pop_with_coin(1, 1000.0, 10.0),
        pop_with_coin(2, 1000.0, 10.0),
        pop_with_coin(3, 1000.0, 10.0),
    ];
    let mut firms = vec![bank_firm(10, 20.0)];
    let total_before = total_coin_slice(&pops, &firms);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_before);
    let bank = firms[0].bank().unwrap();
    let total = bank.total_deposits();
    assert!(total > 39.0 && total <= 40.0 + 1e-6, "seed pool should fill to 40, got {total}");
    // The first depositor (lowest id) fills the pool, the later ones are refused.
    assert!(bank.deposits.get(&Actor::Pop(3)).copied().unwrap_or(0.0) < 1e-6);
    assert!(pops[2].holding(COIN) > 999.0);

    // A second bank takes the overflow, but never beyond its own capacity.
    let mut pops = vec![
        pop_with_coin(1, 1000.0, 10.0),
        pop_with_coin(2, 1000.0, 10.0),
        pop_with_coin(3, 1000.0, 10.0),
    ];
    let mut firms = vec![bank_firm(10, 20.0), bank_firm(11, 20.0)];
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    for f in &firms {
        assert!(f.bank().unwrap().total_deposits() <= 40.0 + 1e-6);
    }
    near(firms.iter().map(|f| f.bank().unwrap().total_deposits()).sum::<f64>(), 80.0);
}

#[test]
fn deposit_capacity_scales_with_earning_assets_and_bonds() {
    let mut b = Bank::new();
    b.deposits.insert(Actor::Pop(1), 80.0);
    b.loans.push(Loan::new(Actor::Pop(2), 100.0, 0.0015, 30));
    // Equity = 0 + 100 - 80 = 20 -> seed 40. Operating cap = 100 / 0.6.
    let cap = b.deposit_capacity(0.0, 0.0);
    near(cap, 100.0 / 0.6);
    near(b.deposit_room(0.0, 0.0), 0.0); // cash below deposits: do not take more
    // Held bonds are earning assets too.
    let with_bonds = b.deposit_capacity(0.0, 30.0);
    near(with_bonds, 130.0 / 0.6);
    // A full bank has no room.
    b.deposits.insert(Actor::Pop(3), 200.0);
    near(b.deposit_room(0.0, 0.0), 0.0);
    // No loans or bonds: only the seed capacity applies.
    let fresh = Bank::new();
    near(fresh.deposit_capacity(20.0, 0.0), 40.0);
    near(fresh.deposit_capacity(100.0, 0.0), 200.0);
}

#[test]
fn full_bank_cuts_deposit_rate_all_the_way_to_zero() {
    assert_eq!(BANK_MIN_DEPOSIT_RATE, 0.0);
    let mut b = Bank::new();
    b.deposits.insert(Actor::Pop(1), 100.0);
    for _ in 0..40 {
        b.adjust_rates(95.0, 0.0);
    }
    assert_eq!(b.deposit_rate, 0.0, "deposit rate should bottom out at exactly 0");
    assert!(b.loan_rate >= b.deposit_rate + BANK_MIN_SPREAD - 1e-12);
}

#[test]
fn nobody_deposits_below_their_minimum_rate_and_patient_pops_accept_less() {
    let factuals = base_factuals();
    let mut market = base_market();
    let mut patient = pop_with_coin(1, 100.0, 10.0);
    patient.time_preference = 2.0;
    let neutral = pop_with_coin(2, 100.0, 10.0);
    let mut impatient = pop_with_coin(3, 100.0, 10.0);
    impatient.time_preference = 0.5;
    impatient.personality.aggression = 1.0;
    let mut passive_patient = pop_with_coin(4, 100.0, 10.0);
    passive_patient.time_preference = 2.0;
    passive_patient.personality.aggression = -1.0;

    let (p, n, i, pp) = (
        pop_min_deposit_rate(&patient),
        pop_min_deposit_rate(&neutral),
        pop_min_deposit_rate(&impatient),
        pop_min_deposit_rate(&passive_patient),
    );
    assert!(pp > 0.0 && pp <= p && p < n && n < i, "{pp} {p} {n} {i}");
    near(n * 1e6, 250.0);
    assert!(i <= 0.0008 + 1e-12 && pp >= 0.0001 - 1e-12);

    // A bank paying 0.0002 sits between patient (0.000125) and neutral (0.00025).
    let mut pops = vec![patient, neutral, impatient];
    let mut firms = vec![bank_firm(10, 500.0)];
    bank_at_rate(&mut firms[0], 0.0002);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    let bank = firms[0].bank().unwrap();
    assert!(bank.deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0) > 30.0, "patient pop deposits");
    assert!(bank.deposits.get(&Actor::Pop(2)).is_none(), "neutral pop refuses 0.02%/day");
    assert!(bank.deposits.get(&Actor::Pop(3)).is_none(), "impatient pop refuses");

    // A zero rate attracts nobody.
    let mut pops = vec![pop_with_coin(1, 100.0, 10.0), pop_with_coin(2, 100.0, 10.0)];
    pops[0].time_preference = 2.0;
    pops[0].personality.aggression = -1.0;
    let mut firms = vec![bank_firm(10, 500.0)];
    bank_at_rate(&mut firms[0], 0.0);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(firms[0].bank().unwrap().total_deposits(), 0.0);
}

#[test]
fn firm_minimum_rate_rises_with_aggression() {
    let mut passive = Firm::new(1, "Passive".into());
    passive.personality.aggression = -1.0;
    let mut aggressive = Firm::new(2, "Aggressive".into());
    aggressive.personality.aggression = 1.0;
    let neutral = Firm::new(3, "Neutral".into());
    let (a, b, c) = (
        firm_min_deposit_rate(&passive),
        firm_min_deposit_rate(&neutral),
        firm_min_deposit_rate(&aggressive),
    );
    near(a * 1e6, 100.0);
    near(c * 1e6, 600.0);
    assert!(a > 0.0 && a < b && b < c);
}

#[test]
fn depositors_drain_gradually_at_a_zero_rate_and_take_dust_whole() {
    let factuals = base_factuals();
    let mut market = base_market();
    let mut pops = vec![pop_with_coin(1, 100.0, 10.0)];
    let mut firms = vec![bank_firm(10, 50.0)];
    let total_before = total_coin_slice(&pops, &firms);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    let dep = firms[0].bank().unwrap().deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0);
    assert!(dep > 30.0);

    // The bank slashes its deposit rate to zero: the depositor pulls 35% of its balance a day,
    // not everything at once.
    bank_at_rate(&mut firms[0], 0.0);
    let cash_before = pops[0].holding(COIN);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_before);
    let left = firms[0].bank().unwrap().deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0);
    near(left, dep * (1.0 - BANK_RATE_WITHDRAW_ZERO_SHARE));
    near(pops[0].holding(COIN), cash_before + dep * BANK_RATE_WITHDRAW_ZERO_SHARE);
    near(pops[0].bank_deposits(), left);

    // It keeps draining day after day and the last dust leaves whole.
    for _ in 0..30 {
        bank_at_rate(&mut firms[0], 0.0);
        run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    }
    assert!(firms[0].bank().unwrap().deposits.get(&Actor::Pop(1)).is_none(), "dust should leave whole");
    near(total_coin_slice(&pops, &firms), total_before);
    assert!(firms[0].bank().unwrap().total_pending_withdrawals() < 1e-6);
}

#[test]
fn withdrawal_hysteresis_keeps_depositors_in_the_buffer_band() {
    let factuals = base_factuals();
    let mut market = base_market();
    // Neutral pop minimum is 0.00025. It leaves only below 0.75 of that (0.0001875).
    assert!(BANK_WITHDRAW_HYSTERESIS_MULT < 1.0);
    let mut pops = vec![pop_with_coin(1, 100.0, 10.0)];
    let mut firms = vec![bank_firm(10, 500.0)];
    firms[0].bank_mut().unwrap().deposits.insert(Actor::Pop(1), 50.0);
    // Inside the band (0.00020 < min but above 0.75 * min): no withdrawal, and no new deposit either.
    bank_at_rate(&mut firms[0], 0.0002);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(firms[0].bank().unwrap().deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0), 50.0);
    near(firms[0].bank().unwrap().stats.withdrawals_paid, 0.0);
    near(firms[0].bank().unwrap().stats.deposits_received, 0.0);

    // Below the band: a partial 20% pull.
    bank_at_rate(&mut firms[0], 0.00015);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    let left = firms[0].bank().unwrap().deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0);
    near(left, 50.0 * (1.0 - BANK_RATE_WITHDRAW_SHARE));
}

#[test]
fn shortfall_withdrawals_stay_urgent_and_are_not_throttled_by_the_rate_share() {
    let factuals = base_factuals();
    let mut market = base_market();
    // Pop is short on needs (needs 15 on hand, has 2) and the bank rate is fine:
    // the full shortfall comes out at once.
    let mut pops = vec![pop_with_coin(1, 2.0, 10.0)];
    let mut firms = vec![bank_firm(10, 500.0)];
    firms[0].bank_mut().unwrap().deposits.insert(Actor::Pop(1), 100.0);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    assert!(pops[0].holding(COIN) >= 14.9, "got {}", pops[0].holding(COIN));
}

#[test]
fn rate_triggered_withdrawal_queues_pro_rata_when_the_bank_is_short_of_cash() {
    let factuals = base_factuals();
    let mut market = base_market();
    let mut pops = vec![pop_with_coin(1, 20.0, 10.0)];
    let mut firms = vec![bank_firm(10, 10.0)];
    {
        let b = firms[0].bank_mut().unwrap();
        b.deposits.insert(Actor::Pop(1), 100.0);
        b.deposit_rate = 0.0;
    }
    // 35% of 100 is requested, but the bank only has 10 coin: coin is conserved and the rest queues.
    let total_before = total_coin_slice(&pops, &firms);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_before);
    let bank = firms[0].bank().unwrap();
    near(bank.total_deposits(), 90.0);
    near(bank.total_pending_withdrawals(), 25.0);
}

#[test]
fn loan_rate_does_not_ratchet_on_a_lone_late_loan_but_rises_on_broad_arrears() {
    let mut b = Bank::new();
    b.deposits.insert(Actor::Pop(1), 100.0);
    for i in 0..20 {
        b.loans.push(Loan::new(Actor::Pop(10 + i), 10.0, 0.0015, 30));
    }
    b.loans[0].arrears = 3; // 5% of principal late
    near(b.arrears_share(), 0.05);
    let start = b.loan_rate;
    for _ in 0..200 {
        b.adjust_rates(95.0, 0.0);
    }
    assert!(b.loan_rate <= start + 1e-12, "lone late loan must not push the rate up: {}", b.loan_rate);

    // Broad arrears (more than 10% of principal) do push it up.
    let mut b = Bank::new();
    b.deposits.insert(Actor::Pop(1), 100.0);
    for i in 0..20 {
        b.loans.push(Loan::new(Actor::Pop(10 + i), 10.0, 0.0015, 30));
    }
    for l in b.loans.iter_mut().take(5) {
        l.arrears = 2;
    }
    let start = b.loan_rate;
    for _ in 0..10 {
        b.adjust_rates(95.0, 0.0);
    }
    assert!(b.loan_rate > start);

    // Transient squeezes relax back: a high loan rate falls toward the initial rate with no pressure.
    let mut b = Bank::new();
    b.deposits.insert(Actor::Pop(1), 100.0);
    b.loans.push(Loan::new(Actor::Pop(2), 120.0, 0.0015, 30));
    b.loan_rate = 0.01;
    for _ in 0..400 {
        b.adjust_rates(95.0, 0.0);
    }
    assert!(b.loan_rate < 0.0016, "{}", b.loan_rate);
}

#[test]
fn pop_bank_deposits_are_cached_from_the_books_without_touching_coin() {
    let factuals = base_factuals();
    let mut market = base_market();
    let mut pops = vec![pop_with_coin(1, 100.0, 10.0), pop_with_coin(2, 0.0, 0.0)];
    let mut firms = vec![bank_firm(10, 50.0)];
    let total_before = total_coin_slice(&pops, &firms);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_before);
    let bank = firms[0].bank().unwrap();
    let book = bank.deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0);
    assert!(book > 30.0);
    near(pops[0].bank_deposits(), book);
    near(pops[1].bank_deposits(), 0.0);
}

#[test]
fn rates_rise_freely_above_the_old_ceilings_and_keep_their_floors() {
    // Queued withdrawals keep the bank squeezed: both rates keep climbing, with no ceiling.
    let mut b = Bank::new();
    b.deposits.insert(Actor::Pop(1), 100.0);
    b.pending_withdrawals.insert(Actor::Pop(1), 50.0);
    for _ in 0..700 {
        b.adjust_rates(10.0, 0.0);
    }
    assert!(b.deposit_rate <= 0.0005 + 1e-12, "deposit rate stays capped: {}", b.deposit_rate);
    assert!(b.loan_rate > 0.015, "loan rate should pass the old 1.5% cap: {}", b.loan_rate);
    assert!(b.deposit_rate.is_finite() && b.loan_rate.is_finite());
    assert!(b.loan_rate >= b.deposit_rate + BANK_MIN_SPREAD - 1e-12);
    assert!(b.bond_rate() > 0.0 && b.bond_rate().is_finite());
    assert!(b.bond_rate() >= b.deposit_rate + BANK_MIN_SPREAD * 0.5 - 1e-12);
    // And the floors still hold when rates fall.
    let mut f = Bank::new();
    f.deposits.insert(Actor::Pop(1), 100.0);
    f.loans.push(Loan::new(Actor::Pop(2), 120.0, 0.0015, 30));
    for _ in 0..2000 {
        f.adjust_rates(95.0, 0.0);
    }
    assert!(f.deposit_rate >= 0.0);
    assert!(f.loan_rate >= (f.deposit_rate + BANK_MIN_SPREAD).max(0.0005) - 1e-12);
}

#[test]
fn non_finite_rates_reset_instead_of_poisoning_the_books() {
    let mut b = Bank::new();
    b.deposit_rate = f64::NAN;
    b.loan_rate = f64::INFINITY;
    b.adjust_rates(100.0, 0.0);
    assert!(b.deposit_rate.is_finite() && b.deposit_rate >= 0.0);
    assert!(b.loan_rate.is_finite() && b.loan_rate >= b.deposit_rate + BANK_MIN_SPREAD - 1e-12);
    b.loan_rate = f64::INFINITY;
    assert!(b.bond_rate().is_finite());
}

fn founding_world(
    rich: usize,
    poor: usize,
    banks: usize,
    bank_ema: f64,
) -> (Market, HashMap<usize, Pop>, HashMap<usize, Firm>) {
    let mut market = base_market();
    market.goods.entry(BREAD).or_default().volume = 10.0;
    let mut pops: HashMap<usize, Pop> = HashMap::default();
    let mut firms: HashMap<usize, Firm> = HashMap::default();
    // Rich pops have spare coin to deposit. Poor pops are short of a day of needs (10) and want credit.
    for id in 1..=(rich + poor) {
        let is_rich = id <= rich;
        let mut p = pop_with_coin(id, if is_rich { 500.0 } else { 1.0 }, 10.0);
        p.demographics.household.count = 1.0;
        pops.insert(id, p);
        market.pops.insert(id);
    }
    for k in 0..banks {
        let bid = 1000 + k;
        let mut f = bank_firm(bid, 50.0);
        f.bank_mut().unwrap().ema_profit = bank_ema;
        firms.insert(bid, f);
        market.firms.insert(bid);
    }
    (market, pops, firms)
}

#[test]
fn founding_is_allowed_with_no_banks_when_there_is_spare_coin_and_credit_demand() {
    let (market, pops, firms) = founding_world(30, 30, 0, 0.0);
    let terms = Bank::founding_terms(&market, &pops, &firms, &base_factuals()).expect("first bank should be viable");
    assert!(terms.profit > terms.batch * BANK_FOUNDING_MIN_RETURN);
    assert!(terms.batch >= 20.0 && terms.batch <= 200.0);
    // No spare coin: nothing to deposit, no bank.
    let (market, pops, firms) = founding_world(0, 30, 0, 0.0);
    assert!(Bank::founding_terms(&market, &pops, &firms, &base_factuals()).is_none());
    // No credit demand: nobody to lend to, no bank.
    let (market, pops, firms) = founding_world(30, 0, 0, 0.0);
    assert!(Bank::founding_terms(&market, &pops, &firms, &base_factuals()).is_none());
}

#[test]
fn founding_is_blocked_when_existing_banks_have_idle_lendable_cash_covering_demand() {
    // Demand is 30 poor pops x 9 = 270. Ten banks hold 50 idle lendable coin each (500), covering it.
    let (market, pops, firms) = founding_world(30, 30, 10, 5.0);
    assert!(Bank::founding_terms(&market, &pops, &firms, &base_factuals()).is_none());
    // Six banks hold 300 idle lendable coin, still more than the 270 demanded.
    let (market, pops, firms) = founding_world(30, 30, 6, 5.0);
    assert!(Bank::founding_terms(&market, &pops, &firms, &base_factuals()).is_none());
}

#[test]
fn founding_reopens_when_demand_outstrips_existing_lendable_capacity_with_no_count_cap() {
    // Demand is 200 poor pops x 9 = 1,800 against 10 banks x 50 = 500 lendable: 1,300 unmet.
    // Ten live banks (above the old cap of 3) do not stop a new one.
    let (market, pops, firms) = founding_world(30, 200, 10, 5.0);
    let terms = Bank::founding_terms(&market, &pops, &firms, &base_factuals());
    assert!(terms.is_some(), "unmet demand reopens founding without a count cap");
    let t = terms.unwrap();
    assert!(t.profit > t.batch * BANK_FOUNDING_MIN_RETURN);
}

#[test]
fn founding_is_blocked_when_existing_banks_are_losing_money_or_barely_breaking_even() {
    // Plenty of unmet demand, but the sector is losing money.
    let (market, pops, firms) = founding_world(30, 200, 10, -1.0);
    assert!(Bank::founding_terms(&market, &pops, &firms, &base_factuals()).is_none());
    // Or earning less than the return hurdle on viable capital (0.001 x 20 = 0.02 a day each).
    let (market, pops, firms) = founding_world(30, 200, 10, 0.01);
    assert!(Bank::founding_terms(&market, &pops, &firms, &base_factuals()).is_none());
    // Earning a real return: allowed.
    let (market, pops, firms) = founding_world(30, 200, 10, 0.05);
    assert!(Bank::founding_terms(&market, &pops, &firms, &base_factuals()).is_some());
}

const CLERICAL: usize = 110;
const PAPER: usize = 113;

/// Base goods plus clerical work and paper.
fn overhead_factuals() -> Factuals {
    let mut f = base_factuals();
    f.goods.insert(CLERICAL, make_good(CLERICAL, "clerical_work"));
    f.goods.insert(PAPER, make_good(PAPER, "paper"));
    f
}

fn overhead_market(clerical_price: f64, paper_price: f64) -> Market {
    let mut m = base_market();
    m.amv.insert(CLERICAL, clerical_price);
    m.amv.insert(PAPER, paper_price);
    m
}

/// A firm selling `units` of clerical work and of paper.
fn clerk_shop(id: usize, units: f64) -> Firm {
    let mut f = Firm::new(id, "Clerk Shop".into());
    f.receive_good(CLERICAL, units);
    f.receive_good(PAPER, units);
    f
}

/// A bank with `cash`, depositors and `loans` loans, so it has books to run.
fn bank_with_books(id: usize, cash: f64, depositors: usize, loans: usize) -> Firm {
    let mut f = bank_firm(id, cash);
    let b = f.bank_mut().unwrap();
    for k in 0..depositors {
        b.deposits.insert(Actor::Pop(500 + k), 1.0);
    }
    for k in 0..loans {
        b.loans.push(Loan::new(Actor::Pop(900 + k), 1.0, 0.01, 20));
    }
    f
}

#[test]
fn overhead_need_scales_with_accounts_and_book_size() {
    use crate::game::econ_module::{
        BANK_BASE_CLERICAL, BANK_CLERICAL_PER_ACCOUNT, BANK_CLERICAL_PER_SQRT_BOOK,
    };
    let empty = Bank::new();
    let c0 = empty.overhead_need();
    near(c0, BANK_BASE_CLERICAL);
    // More accounts cost more, linearly.
    let c_few = bank_with_books(1, 0.0, 5, 5).bank().unwrap().overhead_need();
    let c_many = bank_with_books(1, 0.0, 50, 50).bank().unwrap().overhead_need();
    assert!(c_many > c_few && c_few > c0);
    let book = |n: usize| (n as f64) * 1.0 + (n as f64) * 1.0;
    near(c_many, BANK_BASE_CLERICAL + BANK_CLERICAL_PER_ACCOUNT * 100.0 + BANK_CLERICAL_PER_SQRT_BOOK * book(50).sqrt());
    // A bigger book on the same accounts costs more, but less than in proportion.
    let mut big = bank_with_books(1, 0.0, 5, 5);
    for v in big.bank_mut().unwrap().deposits.values_mut() {
        *v = 10_000.0;
    }
    let c_big = big.bank().unwrap().overhead_need();
    assert!(c_big > c_few);
    let growth = (c_big - BANK_BASE_CLERICAL - BANK_CLERICAL_PER_ACCOUNT * 10.0)
        / (c_few - BANK_BASE_CLERICAL - BANK_CLERICAL_PER_ACCOUNT * 10.0);
    assert!(growth < 5_000.0 / 10.0, "sqrt, not linear in the book: {growth}");
}

#[test]
fn bank_bids_for_and_consumes_clerical_work_without_minting() {
    let factuals = overhead_factuals();
    let mut market = overhead_market(0.2, 0.15);
    let mut pops = vec![pop_with_coin(1, 0.0, 0.0)];
    // Cash 300 against deposits of 100 and 60 coin of loans: equity is free.
    let mut bank = bank_with_books(10, 300.0, 100, 60);
    bank.bank_mut().unwrap().deposits.insert(Actor::Pop(1), 100.0);
    let mut firms = vec![bank, clerk_shop(20, 50.0)];
    let total_before = total_coin_slice(&pops, &firms);
    let clerical_need = firms[0].bank().unwrap().overhead_need();
    assert!(clerical_need > 0.5, "the test needs a bank with real overhead: {clerical_need}");

    let mut offers = vec![
        SellOffer { seller: Actor::Firm(20), good: CLERICAL, amount: 50.0 },
        SellOffer { seller: Actor::Firm(20), good: PAPER, amount: 50.0 },
    ];
    let (mut sales, mut book) = (HashMap::default(), ShopBook::default());
    run_market_phase(
        &mut market, &factuals, &mut pops, &mut firms, &mut offers, None, &HashSet::default(), &mut sales, &mut book,
    );
    near(total_coin_slice(&pops, &firms), total_before);
    let paid = firms[0].bank().unwrap().overhead_paid_today;
    assert!(paid > 0.0, "the bank paid for its overhead goods");
    assert!(firms[0].holding(CLERICAL) >= clerical_need, "bought at least what it needs");
    // Paper is not a bank overhead any more: none is bought.
    assert_eq!(firms[0].holding(PAPER), 0.0);
    assert_eq!(offers[1].amount, 50.0);
    // The bank's demand shows on the book as sought units.
    assert!(book.sought.get(&CLERICAL).copied().unwrap_or(0.0) >= clerical_need);

    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total_before);
    let bank = firms[0].bank().unwrap();
    near(bank.stats.overhead_spent, paid);
    assert!(bank.day_net <= -paid + 1e-9 + bank.stats.interest_earned, "overhead came off the day's net");
    assert_eq!(bank.overhead_paid_today, 0.0);
    near(bank.stats.clerical_consumed, clerical_need);
    near(bank.fulfillment, 1.0);
}

#[test]
fn bank_never_spends_depositor_principal_on_overhead() {
    let factuals = overhead_factuals();
    let market = overhead_market(0.2, 0.15);
    // Deposits (100) exceed cash (50): no equity of its own in cash, so no bids.
    let mut bank = bank_with_books(10, 50.0, 0, 0);
    bank.bank_mut().unwrap().deposits.insert(Actor::Pop(1), 100.0);
    let b = bank.bank().unwrap();
    assert_eq!(b.overhead_budget(50.0), 0.0);
    assert!(b.overhead_orders(50.0, &market, &factuals, &|_| 0.0).is_empty());
    // Rich in equity: bids, within the budget and for whole units.
    let rich = bank_with_books(11, 500.0, 40, 40);
    let b = rich.bank().unwrap();
    let orders = b.overhead_orders(500.0, &market, &factuals, &|_| 0.0);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].good, CLERICAL);
    for o in &orders {
        assert!(o.units >= 1.0 && o.units.fract() == 0.0);
        assert!(o.units * o.max_price <= b.overhead_budget(500.0) + 1e-9);
    }
    // Clerical work on hand and credit cover the need: nothing is bid for.
    let need = b.overhead_need();
    assert!(b.overhead_orders(500.0, &market, &factuals, &|g| if g == CLERICAL { need + 1.0 } else { 0.0 }).is_empty());
    // Paper on hand is no substitute.
    assert_eq!(b.overhead_orders(500.0, &market, &factuals, &|g| if g == PAPER { 100.0 } else { 0.0 }).len(), 1);
    // A world without the goods bids for nothing.
    assert!(b.overhead_orders(500.0, &market, &base_factuals(), &|_| 0.0).is_empty());
}

#[test]
fn missing_overhead_goods_cut_fulfillment_to_the_floor_but_not_deposits() {
    let factuals = overhead_factuals();
    let mut market = overhead_market(0.2, 0.15);
    let mut run = |stock: f64| {
        // Many rich pops with spare coin, so deposit room is what limits deposits.
        let mut pops: Vec<Pop> = (1..=40).map(|id| pop_with_coin(id, 500.0, 10.0)).collect();
        pops.push(pop_with_coin(99, 0.0, 10.0));
        let mut bank = bank_with_books(1000, 400.0, 0, 0);
        bank.receive_good(CLERICAL, stock);
        bank.receive_good(PAPER, stock);
        let mut firms = vec![bank];
        let total_before = total_coin_slice(&pops, &firms);
        run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
        near(total_coin_slice(&pops, &firms), total_before);
        let b = firms[0].bank().unwrap();
        (b.fulfillment, b.total_deposits())
    };
    let (met, dep_met) = run(100.0);
    let (unmet, dep_unmet) = run(0.0);
    near(met, 1.0);
    near(unmet, crate::game::econ_module::BANK_MIN_OVERHEAD_CAPACITY);
    // Deposits are not throttled: a deposit throttle left banks lending against
    // deposits they could not grow, and their rates spiralled.
    near(dep_unmet, dep_met);
    // Part met sits between the floor and full.
    let half = run(Bank::new().overhead_need() * 0.5).0;
    assert!(half > unmet && half < met, "partial fulfillment {half}");
}

#[test]
fn bought_clerical_work_not_used_today_carries_over_as_credit() {
    let factuals = overhead_factuals();
    let mut market = overhead_market(0.2, 0.15);
    let mut pops = vec![pop_with_coin(1, 0.0, 0.0)];
    let mut bank = bank_with_books(10, 300.0, 100, 60);
    let need = bank.bank().unwrap().overhead_need();
    assert!(need > 0.5 && need < 1.0, "the test needs a fractional need: {need}");
    // A whole unit on hand, more than the day's need.
    bank.receive_good(CLERICAL, 1.0);
    let mut firms = vec![bank];
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    let b = firms[0].bank().unwrap();
    near(b.stats.clerical_consumed, need);
    near(b.clerical_credit, 1.0 - need);
    near(firms[0].holding(CLERICAL), 0.0);
    // Tomorrow the credit covers part of the need, so a bid is only for what is short.
    let b = firms[0].bank().unwrap();
    let credit = b.clerical_credit;
    let need = b.overhead_need();
    let orders = b.overhead_orders(300.0, &market, &factuals, &|_| 0.0);
    let clerical_bid = orders.iter().find(|o| o.good == CLERICAL).map_or(0.0, |o| o.units);
    assert_eq!(clerical_bid, (need - credit).max(0.0).ceil());
}

#[test]
fn unmet_overhead_throttles_new_loans() {
    let factuals = overhead_factuals();
    let mut market = overhead_market(0.2, 0.15);
    let mut run = |stock: f64| {
        let mut pops: Vec<Pop> = (1..=30).map(|id| pop_with_coin(id, 0.0, 10.0)).collect();
        let mut firm_bank = bank_with_books(1000, 100.0, 0, 0);
        firm_bank.receive_good(CLERICAL, stock);
        firm_bank.receive_good(PAPER, stock);
        let mut firms = vec![firm_bank];
        run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
        firms[0].bank().unwrap().total_loans()
    };
    let met = run(100.0);
    let unmet = run(0.0);
    assert!(met > 0.0, "the borrower gets a loan with overhead met");
    assert!(unmet < met, "unmet overhead cuts lending: {unmet} vs {met}");
}

#[test]
fn founding_deducts_the_expected_overhead_from_profit() {
    let (market, pops, firms) = founding_world(30, 200, 0, 0.0);
    let free = Bank::founding_terms(&market, &pops, &firms, &base_factuals()).expect("viable with no overhead goods");
    // The same world with clerical work and paper defined at real prices: profit is lower.
    let mut priced = market.clone();
    priced.amv.insert(CLERICAL, 0.2);
    priced.amv.insert(PAPER, 0.15);
    let costly = Bank::founding_terms(&priced, &pops, &firms, &overhead_factuals()).expect("still viable");
    assert!(costly.profit < free.profit, "{} vs {}", costly.profit, free.profit);
    // Dear enough, the overhead eats the whole return and nobody founds.
    priced.amv.insert(CLERICAL, 500.0);
    assert!(Bank::founding_terms(&priced, &pops, &firms, &overhead_factuals()).is_none());
}

// ---------------------------------------------------------------------------
// Investment borrowing
// ---------------------------------------------------------------------------

const INVEST_BANK: usize = 90;
const INVESTOR: usize = 1;

/// A profitable firm (smoothed profit 5/day, running cost 10/day, so an
/// investment debt cap of 100) beside a bank holding `bank_cash`.
fn invest_world(bank_cash: f64, aggression: f64) -> HashMap<usize, Firm> {
    let mut firm = Firm::new(INVESTOR, "Investor".into());
    firm.receive_good(COIN, 20.0);
    firm.costs = vec![10.0];
    firm.profit_avg = Some(5.0);
    firm.personality.aggression = aggression;
    let mut firms = HashMap::default();
    firms.insert(INVESTOR, firm);
    firms.insert(INVEST_BANK, bank_firm(INVEST_BANK, bank_cash));
    firms
}

fn world_coin(firms: &HashMap<usize, Firm>) -> f64 {
    firms.values().map(|f| f.holding(COIN)).sum()
}

#[test]
fn firm_borrows_to_fund_an_expansion_when_the_return_beats_the_loan() {
    let mut firms = invest_world(1000.0, 0.0);
    let before = world_coin(&firms);
    // A line costing 60 with 10 of the firm's own spare leaves a gap of 50. A
    // margin of 1.4 a day beats 1.5 x the 60-day payment on 50 (about 1.31).
    let offer = investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, 1.4).expect("offer");
    assert_eq!(offer.bank, INVEST_BANK);
    assert_eq!(offer.term_days, LOAN_INVESTMENT_TERM_DAYS);
    near(offer.amount, 50.0);
    let cash_before = firms[&INVESTOR].holding(COIN);
    let lent = grant_investment_loan(&mut firms, INVESTOR, COIN, offer);
    near(lent, 50.0);
    // Real coin moved bank -> firm, and the earmark rose by the same amount.
    near(firms[&INVESTOR].holding(COIN), cash_before + 50.0);
    near(firms[&INVEST_BANK].holding(COIN), 950.0);
    near(firms[&INVESTOR].line_fund, 50.0);
    near(world_coin(&firms), before);
    assert!(firms[&INVESTOR].line_fund <= firms[&INVESTOR].holding(COIN), "earmark is a claim on held coin");
    let bank = firms[&INVEST_BANK].bank().unwrap();
    assert_eq!(bank.loans.len(), 1);
    let loan = &bank.loans[0];
    assert_eq!(loan.kind, LoanKind::Investment);
    assert_eq!(loan.term_days, LOAN_INVESTMENT_TERM_DAYS);
    near(loan.principal, 50.0);
    near(bank.stats.investment_loans_originated, 50.0);
    near(bank.stats.loans_originated, 50.0);
    assert_eq!(bank.stats.investment_loan_count, 1);
    near(bank.investment_loans(), 50.0);
    near(investment_debt(&firms, INVESTOR), 50.0);
}

#[test]
fn firm_does_not_borrow_when_the_loan_rate_is_too_dear_for_the_return() {
    let mut firms = invest_world(1000.0, 0.0);
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, 1.4).is_some());
    // At 5% a day the 50 loan's payment is about 2.6, so the same margin fails.
    firms.get_mut(&INVEST_BANK).unwrap().bank_mut().unwrap().loan_rate = 0.05;
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, 1.4).is_none());
    // A cheaper second bank is found instead, since banks are tried cheapest first.
    firms.insert(91, bank_firm(91, 1000.0));
    let offer = investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, 1.4).expect("cheaper bank");
    assert_eq!(offer.bank, 91);
    // No margin, or none the firm can show, never borrows.
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, 0.0).is_none());
    // A firm with nothing to fund borrows nothing.
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 60.0, 5.0).is_none());
    // A firm with no smoothed profit does not borrow, and a bank cannot borrow.
    firms.get_mut(&INVESTOR).unwrap().profit_avg = Some(0.0);
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, 5.0).is_none());
    assert!(investment_offer(&firms, &firms[&91], COIN, 60.0, 10.0, 5.0).is_none());
}

#[test]
fn passive_firms_need_a_wider_margin_and_the_most_passive_self_fund() {
    near(investment_safety_margin(1.0), 1.0);
    near(investment_safety_margin(0.0), 1.5);
    near(investment_safety_margin(-1.0), 2.0);
    // 50 over 60 days at 0.15% a day costs about 0.872 a day.
    let pay = Loan::amortized_payment(50.0, 0.0015, 60);
    assert!((pay - 0.8720).abs() < 1e-3, "payment {pay}");
    assert!(investment_pays(pay * 1.01, 50.0, 0.0015, 60, 1.0));
    assert!(!investment_pays(pay * 1.4, 50.0, 0.0015, 60, 0.0));
    assert!(investment_pays(pay * 1.6, 50.0, 0.0015, 60, 0.0));
    let margin = 1.4;
    let borrows = |aggression: f64| {
        let firms = invest_world(1000.0, aggression);
        investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, margin).is_some()
    };
    assert!(borrows(1.0), "an aggressive firm takes the thin margin");
    assert!(borrows(0.0));
    assert!(!borrows(-0.5), "a passive firm wants 1.75 x the payment, which 1.4 is not");
    // The most passive firm self-funds however good the return.
    let firms = invest_world(1000.0, LOAN_INVESTMENT_MIN_AGGRESSION - 0.01);
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, 1000.0).is_none());
    let firms = invest_world(1000.0, LOAN_INVESTMENT_MIN_AGGRESSION + 0.01);
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0, 10.0, 1000.0).is_some());
}

#[test]
fn investment_debt_is_capped_apart_from_working_capital_debt() {
    let mut firms = invest_world(100_000.0, 1.0);
    // Cost 10/day -> cap of 10 x 10 = 100 of investment debt.
    near(LOAN_INVESTMENT_MAX_LEVERAGE * 10.0, 100.0);
    let bank = firms.get_mut(&INVEST_BANK).unwrap().bank_mut().unwrap();
    // Working-capital debt does not use the room.
    bank.loans.push(Loan::new(Actor::Firm(INVESTOR), 500.0, 0.0015, LOAN_DEFAULT_TERM_DAYS));
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 100.0, 0.0, 50.0).is_some());
    // Over the cap, nothing; just under it, a loan.
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 100.01, 0.0, 50.0).is_none());
    let bank = firms.get_mut(&INVEST_BANK).unwrap().bank_mut().unwrap();
    bank.loans.push(Loan::investment(Actor::Firm(INVESTOR), 80.0, 0.0015, LOAN_INVESTMENT_TERM_DAYS));
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 20.0, 0.0, 50.0).is_some());
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 21.0, 0.0, 50.0).is_none(), "already at its leverage cap");
}

#[test]
fn bank_without_the_lendable_cash_for_the_whole_gap_does_not_lend() {
    // One loan is at most 25% of lendable cash: a bank with 100 lends up to 25.
    let firms = invest_world(100.0, 1.0);
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 25.0, 0.0, 50.0).is_some());
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 26.0, 0.0, 50.0).is_none());
    // A refused grant moves nothing.
    let mut firms = firms;
    let offer = investment_offer(&firms, &firms[&INVESTOR], COIN, 25.0, 0.0, 50.0).unwrap();
    firms.get_mut(&INVEST_BANK).unwrap().release_good(COIN, 100.0);
    let before = world_coin(&firms);
    near(grant_investment_loan(&mut firms, INVESTOR, COIN, offer), 0.0);
    near(world_coin(&firms), before);
    near(firms[&INVESTOR].line_fund, 0.0);
    assert!(firms[&INVEST_BANK].bank().unwrap().loans.is_empty());
}

#[test]
fn investment_loan_amortizes_over_the_long_term_and_conserves_coin() {
    let factuals = base_factuals();
    let mut market = base_market();
    let mut map = invest_world(1000.0, 1.0);
    // The borrower is rich enough to pay every day without borrowing more.
    map.get_mut(&INVESTOR).unwrap().receive_good(COIN, 480.0);
    let offer = investment_offer(&map, &map[&INVESTOR], COIN, 60.0, 10.0, 5.0).expect("offer");
    near(grant_investment_loan(&mut map, INVESTOR, COIN, offer), 50.0);
    let mut firms: Vec<Firm> = map.into_values().collect();
    firms.sort_by_key(|f| f.id);
    let mut pops: Vec<Pop> = Vec::new();
    let total = total_coin_slice(&pops, &firms);

    let rate = firms.iter().find_map(|f| f.bank()).unwrap().loans[0].rate;
    let level = Loan::amortized_payment(50.0, rate, LOAN_INVESTMENT_TERM_DAYS);
    assert!(level < Loan::amortized_payment(50.0, rate, LOAN_DEFAULT_TERM_DAYS), "longer term, smaller daily payment");
    let mut interest = 0.0;
    let mut repaid = 0.0;
    for day in 1..=LOAN_INVESTMENT_TERM_DAYS {
        run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
        near(total_coin_slice(&pops, &firms), total);
        let bank = firms.iter().find_map(|f| f.bank()).unwrap();
        let loan = bank.loans.iter().find(|l| l.kind == LoanKind::Investment);
        if day < LOAN_INVESTMENT_TERM_DAYS {
            let loan = loan.expect("still owed before the end of the term");
            assert_eq!(loan.term_days, LOAN_INVESTMENT_TERM_DAYS);
            near(loan.daily_payment, level);
            assert_eq!(loan.arrears, 0);
        }
        interest = bank.stats.interest_earned;
        repaid = bank.stats.loans_repaid;
    }
    let bank = firms.iter().find_map(|f| f.bank()).unwrap();
    assert!(bank.loans.iter().all(|l| l.kind != LoanKind::Investment), "repaid in full on day 60");
    near(repaid, 50.0);
    // Sixty level payments are the principal plus the interest.
    near(interest, level * LOAN_INVESTMENT_TERM_DAYS as f64 - 50.0);
    near(bank.stats.loan_defaults, 0.0);
}

#[test]
fn line_boost_needs_demand_and_a_firm_willing_to_grow() {
    // Demand under 1.5 runs: no boost, whatever the firm.
    assert_eq!(line_boost(1.0, 1.49), None);
    assert_eq!(line_boost(0.0, 0.0), None);
    // A neutral or passive firm aims at 1.5x, an aggressive one at 2x.
    near(line_boost(0.0, 5.0).unwrap(), 1.5);
    near(line_boost(-0.5, 5.0).unwrap(), 1.5);
    near(line_boost(0.5, 5.0).unwrap(), 1.75);
    near(line_boost(1.0, 5.0).unwrap(), 2.0);
    // Demand caps it: 1.6 runs of demand lifts an aggressive firm only to 1.6x.
    near(line_boost(1.0, 1.6).unwrap(), 1.6);
    near(line_boost(0.0, 1.5).unwrap(), 1.5);
    // The most passive firms never boost, and bad numbers do not.
    assert_eq!(line_boost(LOAN_INVESTMENT_MIN_AGGRESSION, 5.0), None);
    assert_eq!(line_boost(-1.0, 5.0), None);
    assert_eq!(line_boost(f64::NAN, 5.0), None);
    assert_eq!(line_boost(0.0, f64::NAN), None);
}

#[test]
fn boosted_cost_and_margin_pass_the_same_return_gate() {
    // The gate is on the boosted gap and margin. A 1.5x line on cost 60 with 10
    // spare and margin 1.4 x 1.5 = 2.1 passes where the dear rate fails it.
    let mut firms = invest_world(1000.0, 0.0);
    let boost = line_boost(0.0, 5.0).unwrap();
    let offer = investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0 * boost, 10.0, 1.4 * boost).expect("offer");
    near(offer.amount, 80.0);
    firms.get_mut(&INVEST_BANK).unwrap().bank_mut().unwrap().loan_rate = 0.05;
    assert!(investment_offer(&firms, &firms[&INVESTOR], COIN, 60.0 * boost, 10.0, 1.4 * boost).is_none());
}

#[test]
fn early_paydown_share_falls_with_aggression() {
    near(early_paydown_share(-1.0), 0.75);
    near(early_paydown_share(0.0), 0.25);
    near(early_paydown_share(0.5), 0.0);
    near(early_paydown_share(1.0), 0.0);
    near(early_paydown_share(f64::NAN), 0.25);
    assert!(early_paydown_share(-0.5) > early_paydown_share(0.0));
}

#[test]
fn conservative_firm_prepays_its_dearest_loan_first_from_windfall_cash() {
    let factuals = base_factuals();
    let mut market = base_market();
    let mut borrower = Firm::new(1, "Borrower".into());
    borrower.receive_good(COIN, 200.0);
    borrower.personality.aggression = -1.0;
    let mut dear = bank_firm(10, 500.0);
    let mut cheap = bank_firm(11, 500.0);
    dear.bank_mut().unwrap().loans.push(Loan::new(Actor::Firm(1), 100.0, 0.003, 30));
    cheap.bank_mut().unwrap().loans.push(Loan::new(Actor::Firm(1), 100.0, 0.001, 30));
    let mut firms = vec![borrower, dear, cheap];
    let mut pops: Vec<Pop> = Vec::new();
    let total = total_coin_slice(&pops, &firms);
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(total_coin_slice(&pops, &firms), total);
    // 200 of spare coin x 75% = 150: the 3%-a-month loan (rate 0.003) is paid
    // in full, then 50 goes to the cheaper one.
    let dear = firms[1].bank().unwrap();
    let cheap = firms[2].bank().unwrap();
    near(dear.stats.early_repayments, 100.0);
    near(cheap.stats.early_repayments, 50.0);
    assert!(dear.loans.is_empty(), "paid in full leaves the book");
    assert_eq!(cheap.loans.len(), 1);
    assert!(cheap.loans[0].principal < 50.0, "50 early plus the scheduled payment came off");
    assert_eq!(cheap.loans[0].arrears, 0);
    assert!(dear.stats.loans_repaid >= 100.0 && cheap.stats.loans_repaid > 50.0, "early repayment counts as repaid");
}

#[test]
fn conservative_pop_prepays_dearest_first_and_aggressive_actors_do_not() {
    let factuals = base_factuals();
    let mut market = base_market();
    let mut run = |aggression: f64| {
        // 100 coin and 10 a day of basic needs: 70 spare over 3 days of needs.
        let mut pop = pop_with_coin(1, 100.0, 10.0);
        pop.personality.aggression = aggression;
        let mut a = bank_firm(10, 500.0);
        let mut b = bank_firm(11, 500.0);
        a.bank_mut().unwrap().loans.push(Loan::new(Actor::Pop(1), 30.0, 0.003, 30));
        b.bank_mut().unwrap().loans.push(Loan::new(Actor::Pop(1), 60.0, 0.001, 30));
        let mut pops = vec![pop];
        let mut firms = vec![a, b];
        let total = total_coin_slice(&pops, &firms);
        run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
        near(total_coin_slice(&pops, &firms), total);
        let early_a = firms[0].bank().unwrap().stats.early_repayments;
        let early_b = firms[1].bank().unwrap().stats.early_repayments;
        (early_a, early_b, firms[0].bank().unwrap().loans.len())
    };
    // Conservative: 75% of 70 = 52.5. The dear 30 is cleared, 22.5 goes to the other.
    let (a, b, a_loans) = run(-1.0);
    near(a, 30.0);
    near(b, 22.5);
    assert_eq!(a_loans, 0);
    // Neutral: 25% of 70 = 17.5, all of it to the dearest loan.
    let (a, b, a_loans) = run(0.0);
    near(a, 17.5);
    near(b, 0.0);
    assert_eq!(a_loans, 1);
    // Aggressive (0.5 and over): nothing early.
    for aggression in [0.5, 1.0] {
        let (a, b, _) = run(aggression);
        near(a, 0.0);
        near(b, 0.0);
    }
}

#[test]
fn early_paydown_keeps_the_deposit_buffers_and_a_firm_line_fund() {
    let factuals = base_factuals();
    let mut market = base_market();
    // A firm whose coin is all line fund and reserve has no spare to prepay with.
    let mut borrower = Firm::new(1, "Borrower".into());
    borrower.receive_good(COIN, 200.0);
    borrower.personality.aggression = -1.0;
    borrower.line_fund = 200.0;
    let mut bank = bank_firm(10, 500.0);
    bank.bank_mut().unwrap().loans.push(Loan::new(Actor::Firm(1), 100.0, 0.003, 30));
    let mut firms = vec![borrower, bank];
    let mut pops: Vec<Pop> = Vec::new();
    run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
    near(firms[1].bank().unwrap().stats.early_repayments, 0.0);
}

    #[test]
    fn bank_without_loans_does_not_raise_deposit_rate_or_compound_deposits() {
        let factuals = base_factuals();
        let mut market = base_market();
        let mut pops = vec![pop_with_coin(1, 5.0, 0.0)];
        let mut firms = vec![bank_firm(10, 5.0)];
        firms[0].bank_mut().unwrap().deposits.insert(Actor::Pop(1), 80.0);
        firms[0].bank_mut().unwrap().deposit_rate = 0.0005;
        let start_dep = firms[0].bank().unwrap().total_deposits();
        let start_rate = firms[0].bank().unwrap().deposit_rate;
        let before = total_coin_slice(&pops, &firms);
        for _ in 0..80 {
            run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
        }
        let bank = firms[0].bank().unwrap();
        assert!(bank.deposit_rate <= start_rate + 1e-12, "rate {} from {}", bank.deposit_rate, start_rate);
        assert!(bank.total_deposits() <= start_dep + 1e-6, "deposits {} from {}", bank.total_deposits(), start_dep);
        assert_eq!(bank.deposits.len(), 1);
        near(total_coin_slice(&pops, &firms), before);
    }
