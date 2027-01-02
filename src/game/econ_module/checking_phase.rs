//! Daily checking-bank phase: built-in net settlement, interbank obligations,
//! on-demand deposits and withdrawals, non-fiduciary lending, and checking
//! payment bookkeeping.

use std::collections::{BTreeMap, BTreeSet};

use crate::game::actor::Actor;
use crate::game::econ_module::{
    allocate_finance_labor, CheckingBank, InterbankObligation, Loan, LoanKind,
    LOAN_DEFAULT_DAYS, LOAN_DEFAULT_TERM_DAYS, LOAN_MAX_SINGLE_SHARE, BANK_MIN_AMOUNT,
    BANK_VIABLE_CAPITAL, CHECKING_INTERBANK_SINGLE_LIMIT, CHECKING_INTERBANK_SPREAD,
    CHECKING_INTERBANK_TERM_DAYS, CHECKING_INTERBANK_TOTAL_LIMIT,
    effective_reserve_floor, tech_reserve_floor_and_capital,
};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::ledger::FiduciaryFlows;
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::Pop;

/// # Refresh Checking Caches
///
/// Updates every pop's and firm's cached primary checking bank and balance from
/// the checking banks' books. Does not move coin.
pub fn refresh_checking_caches(pops: &mut [Pop], firms: &mut [Firm]) {
    // Map actor -> (best_bank_id, balance) preferring the largest balance, tie-breaking by firm id.
    let mut best: BTreeMap<Actor, (usize, f64)> = BTreeMap::new();
    for firm in firms.iter() {
        let Some(cb) = firm.checking_bank() else { continue };
        for (&actor, &bal) in &cb.deposits {
            if !(bal.is_finite() && bal >= BANK_MIN_AMOUNT) {
                continue;
            }
            match best.get(&actor) {
                Some(&(prev_id, prev_bal)) if prev_bal > bal + 1e-12 || ((prev_bal - bal).abs() <= 1e-12 && prev_id < firm.id) => {}
                _ => {
                    best.insert(actor, (firm.id, bal));
                }
            }
        }
    }
    for pop in pops.iter_mut() {
        if let Some(&(bank_id, bal)) = best.get(&Actor::Pop(pop.id)) {
            pop.set_checking_account(Some(bank_id), bal);
        } else {
            pop.set_checking_account(None, 0.0);
        }
    }
    for firm in firms.iter_mut() {
        if let Some(&(bank_id, bal)) = best.get(&Actor::Firm(firm.id)) {
            firm.set_checking_account(Some(bank_id), bal);
        } else {
            firm.set_checking_account(None, 0.0);
        }
    }
}

/// # Settle Checking Net Positions
///
/// Runs built-in daily net settlement across all checking banks. Bilateral
/// positions in `net_due` are netted so only the net coin difference moves
/// between host firms. Any unpaid remainder rolls into a 7-day interbank loan
/// when the debtor is solvent and within the creditor's equity exposure limits;
/// otherwise it is recorded as overdue. Also services existing interbank
/// obligations.
pub fn settle_checking_net_positions(coin: usize, firms: &mut [Firm]) {
    let idx_by_id: BTreeMap<usize, usize> = firms.iter().enumerate().map(|(i, f)| (f.id, i)).collect();

    // Service existing interbank obligations first.
    let bank_ids: Vec<usize> = firms
        .iter()
        .filter(|f| f.checking_bank().is_some())
        .map(|f| f.id)
        .collect();
    for debtor_id in &bank_ids {
        let Some(&d_idx) = idx_by_id.get(debtor_id) else { continue };
        let obligations = match firms[d_idx].checking_bank_mut() {
            Some(cb) if !cb.interbank_loans.is_empty() => std::mem::take(&mut cb.interbank_loans),
            _ => continue,
        };
        let mut kept = Vec::new();
        for mut ob in obligations {
            if ob.principal < BANK_MIN_AMOUNT {
                continue;
            }
            let Some(&c_idx) = idx_by_id.get(&ob.creditor_bank) else {
                // Creditor bank firm no longer exists; drop obligation.
                continue;
            };
            if c_idx == d_idx {
                continue;
            }
            let interest = (ob.principal * ob.daily_rate).max(0.0);
            ob.days_left = ob.days_left.saturating_sub(1);
            let due_principal = if ob.days_left == 0 || ob.overdue { ob.principal } else { 0.0 };
            let want = interest + due_principal;
            let have = firms[d_idx].holding(coin).max(0.0);
            let from_checking = if want.is_finite() && want > BANK_MIN_AMOUNT && firms[d_idx].checking_bank_account().is_some() {
                let debtor = Actor::Firm(firms[d_idx].get_id());
                let creditor = Actor::Firm(firms[c_idx].get_id());
                super::checking_pay::pay_checking_portion(
                    &mut super::checking_pay::SliceBooks::new(&mut [], firms),
                    debtor, creditor, coin, want, true,
                )
            } else {
                0.0
            };
            let pay = (want - from_checking).max(0.0).min(have);
            if pay + from_checking > BANK_MIN_AMOUNT {
                let cash_moved = firms[d_idx].release_good(coin, pay);
                firms[c_idx].receive_good(coin, cash_moved);
                let moved = cash_moved + from_checking;
                let paid_interest = moved.min(interest);
                let paid_principal = (moved - paid_interest).max(0.0).min(ob.principal);
                ob.principal = (ob.principal - paid_principal).max(0.0);
                if let Some(cb) = firms[c_idx].checking_bank_mut() {
                    cb.day_net += paid_interest;
                    cb.stats.interest_income += paid_interest;
                }
                if let Some(cb) = firms[d_idx].checking_bank_mut() {
                    cb.day_net -= paid_interest;
                }
            }
            if ob.principal >= BANK_MIN_AMOUNT {
                if ob.days_left == 0 {
                    ob.overdue = true;
                }
                kept.push(ob);
            }
        }
        if let Some(cb) = firms[d_idx].checking_bank_mut() {
            cb.interbank_loans = kept;
        }
    }

    // Collect all unordered pairs of checking banks with nonzero bilateral net_due.
    let mut pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
    for firm in firms.iter() {
        let Some(cb) = firm.checking_bank() else { continue };
        for (&other, &amt) in &cb.net_due {
            if amt.is_finite() && amt >= BANK_MIN_AMOUNT && other != firm.id {
                let pair = if firm.id < other { (firm.id, other) } else { (other, firm.id) };
                pairs.insert(pair);
            }
        }
    }

    for (a_id, b_id) in pairs {
        let (Some(&a_idx), Some(&b_idx)) = (idx_by_id.get(&a_id), idx_by_id.get(&b_id)) else {
            continue;
        };
        let a_owes_b = firms[a_idx]
            .checking_bank_mut()
            .and_then(|cb| cb.net_due.remove(&b_id))
            .unwrap_or(0.0)
            .max(0.0);
        let b_owes_a = firms[b_idx]
            .checking_bank_mut()
            .and_then(|cb| cb.net_due.remove(&a_id))
            .unwrap_or(0.0)
            .max(0.0);
        let diff = a_owes_b - b_owes_a;
        if diff.abs() < BANK_MIN_AMOUNT {
            continue;
        }
        let (debtor_idx, creditor_idx, creditor_id, amount) = if diff > 0.0 {
            (a_idx, b_idx, b_id, diff)
        } else {
            (b_idx, a_idx, a_id, -diff)
        };

        let have = firms[debtor_idx].holding(coin).max(0.0);
        let paid = if have > BANK_MIN_AMOUNT {
            let moved = firms[debtor_idx].release_good(coin, amount.min(have));
            firms[creditor_idx].receive_good(coin, moved);
            moved
        } else {
            0.0
        };
        if let Some(cb) = firms[debtor_idx].checking_bank_mut() {
            cb.stats.net_settled_volume += paid;
        }
        if let Some(cb) = firms[creditor_idx].checking_bank_mut() {
            cb.stats.net_settled_volume += paid;
        }

        let unpaid = (amount - paid).max(0.0);
        if unpaid >= BANK_MIN_AMOUNT {
            let debtor_solvent = firms[debtor_idx]
                .checking_bank()
                .is_some_and(|cb| !cb.closing && cb.equity(firms[debtor_idx].holding(coin)) >= 0.0);
            let creditor_equity = firms[creditor_idx]
                .checking_bank()
                .map(|cb| cb.equity(firms[creditor_idx].holding(coin)).max(0.0))
                .unwrap_or(0.0);
            let creditor_rate = firms[creditor_idx]
                .checking_bank()
                .map(|cb| cb.loan_rate)
                .unwrap_or(0.0015)
                + CHECKING_INTERBANK_SPREAD;

            // Compute creditor's existing interbank exposure across all debtors.
            let mut total_exp = 0.0;
            let mut single_exp = 0.0;
            for f in firms.iter() {
                if let Some(cb) = f.checking_bank() {
                    for ob in &cb.interbank_loans {
                        if ob.creditor_bank == creditor_id {
                            total_exp += ob.principal.max(0.0);
                            if f.id == firms[debtor_idx].id {
                                single_exp += ob.principal.max(0.0);
                            }
                        }
                    }
                }
            }
            let room_single = (creditor_equity * CHECKING_INTERBANK_SINGLE_LIMIT - single_exp).max(0.0);
            let room_total = (creditor_equity * CHECKING_INTERBANK_TOTAL_LIMIT - total_exp).max(0.0);
            let within_limit = debtor_solvent && unpaid <= room_single.min(room_total) + 1e-9;

            if let Some(cb) = firms[debtor_idx].checking_bank_mut() {
                cb.interbank_loans.push(InterbankObligation {
                    creditor_bank: creditor_id,
                    principal: unpaid,
                    daily_rate: creditor_rate,
                    days_left: if within_limit { CHECKING_INTERBANK_TERM_DAYS } else { 0 },
                    overdue: !within_limit,
                });
                cb.stats.interbank_created += unpaid;
            }
        }
    }
}

/// # Troubled Checking Bank With Tolerance
///
/// Whether a checking bank is troubled: closed, disabled, short of required
/// reserves by more than [tolerance_ratio] of those reserves, has overdue
/// interbank obligations, or has loan arrears at or above [arrears_ratio].
pub fn is_troubled_checking_bank_with_tolerance(
    bank: &CheckingBank,
    cash: f64,
    arrears_ratio: f64,
    tolerance_ratio: f64,
) -> bool {
    if !bank.enabled || bank.closing {
        return true;
    }
    if bank.is_reserve_short(cash, tolerance_ratio) {
        return true;
    }
    if bank.interbank_loans.iter().any(|o| o.overdue) {
        return true;
    }
    bank.arrears_share() + 1e-12 >= arrears_ratio.max(0.0) && bank.arrears_share() > 0.0
}

/// # Checking Deposit From Actor
///
/// Moves up to `amount` of coin from `actor` into checking bank at `bank_idx`.
/// Returns the coin deposited.
fn deposit_into_checking(
    actor: Actor,
    amount: f64,
    coin: usize,
    bank_idx: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
) -> f64 {
    if !(amount.is_finite() && amount > BANK_MIN_AMOUNT) {
        return 0.0;
    }
    let moved = match actor {
        Actor::Pop(id) => {
            let Some(pop) = pops.iter_mut().find(|p| p.id == id) else { return 0.0 };
            let take = amount.min(pop.spare(coin)).max(0.0);
            if take <= BANK_MIN_AMOUNT {
                return 0.0;
            }
            pop.pay_up_to(coin, take)
        }
        Actor::Firm(id) => {
            let Some(f_idx) = firms.iter().position(|f| f.id == id && !f.is_dead()) else {
                return 0.0;
            };
            if f_idx == bank_idx {
                return 0.0;
            }
            firms[f_idx].release_good(coin, amount)
        }
        _ => 0.0,
    };
    if moved <= 0.0 {
        return 0.0;
    }
    firms[bank_idx].receive_good(coin, moved);
    if let Some(cb) = firms[bank_idx].checking_bank_mut() {
        cb.credit_deposit(actor, moved);
    }
    moved
}

/// # Checking Withdrawal To Actor
///
/// Pays up to `amount` of coin on demand from checking bank at `bank_idx` to
/// `actor`. Returns the coin paid out.
fn withdraw_from_checking(
    actor: Actor,
    amount: f64,
    coin: usize,
    bank_idx: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
) -> f64 {
    if !(amount.is_finite() && amount > BANK_MIN_AMOUNT) {
        return 0.0;
    }
    let bal = firms[bank_idx]
        .checking_bank()
        .map(|cb| cb.balance_of(actor))
        .unwrap_or(0.0);
    let have = firms[bank_idx].holding(coin).max(0.0);
    // A closing bank keeps coin needed to destroy its created money.
    let protected = firms[bank_idx].checking_bank()
        .filter(|cb| cb.closing)
        .map(|cb| cb.get_fiduciary_outstanding())
        .unwrap_or(0.0);
    let take = amount.min(bal).min((have - protected).max(0.0));
    if take <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let exists = match actor {
        Actor::Pop(id) => pops.iter().any(|p| p.id == id),
        Actor::Firm(id) => firms.iter().any(|f| f.id == id && !f.is_dead()),
        _ => false,
    };
    if !exists {
        return 0.0;
    }
    let moved = firms[bank_idx].release_good(coin, take);
    if moved <= 0.0 {
        return 0.0;
    }
    if let Some(cb) = firms[bank_idx].checking_bank_mut() {
        cb.debit_deposit(actor, moved);
    }
    match actor {
        Actor::Pop(id) => {
            if let Some(pop) = pops.iter_mut().find(|p| p.id == id) {
                pop.receive_payment(coin, moved);
            }
        }
        Actor::Firm(id) => {
            if let Some(firm) = firms.iter_mut().find(|f| f.id == id && !f.is_dead()) {
                firm.receive_good(coin, moved);
            }
        }
        _ => {}
    }
    moved
}

/// # Run Checking Phase
///
/// Daily checking-bank phase without a government reserve law. Delegates to
/// [`run_checking_phase_with_nation`] and returns today's fiduciary coin flows.
pub fn run_checking_phase(
    market: &Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
) -> FiduciaryFlows {
    run_checking_phase_with_nation(market, factuals, pops, firms, None)
}

/// # Run Checking Phase With Nation
///
/// Daily checking-bank phase: clerical labor, effective reserve floor &
/// capital updates, built-in daily net settlement, on-demand deposits and
/// withdrawals, loan repayments (retiring fiduciary credit) and defaults
/// (never writing off fiduciary credit), voluntary retirement of uncovered
/// fiduciary credit, new fiduciary and non-fiduciary loans, account terms,
/// periodic reserve-target seeking, separate rate adjustments, and cache
/// refresh. Returns today's fiduciary coin flows for the coin ledger.
pub fn run_checking_phase_with_nation(
    market: &Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    nation: Option<&Nation>,
) -> FiduciaryFlows {
    let mut flows = FiduciaryFlows::default();
    let Some(coin) = market.principal() else { return flows };
    let has_any = firms.iter().any(|f| f.checking_bank().is_some());
    if !has_any {
        refresh_checking_caches(pops, firms);
        return flows;
    }

    let cfg = factuals.get_finance_config();
    let clerical = super::bank::clerical_good(factuals);
    let clerical_price = clerical.map(|g| market.price(g).max(0.0)).unwrap_or(0.0);
    let arrears_limit = cfg.troubled_arrears_ratio;
    let shortfall_tolerance = cfg.checking_trouble_shortfall_ratio;
    let gov_min_reserve = nation.and_then(|n| n.get_min_reserve_ratio());
    let cc_buffer = market.get_countercyclical_buffer();

    // 1. Reset daily counters, update reserve floors & capital ratios, and allocate clerical labor.
    for firm in firms.iter_mut() {
        if firm.is_dead() {
            continue;
        }
        let (tech_floor, tech_cap) = tech_reserve_floor_and_capital(factuals, market, firm);
        let eff_floor = effective_reserve_floor(tech_floor, gov_min_reserve);
        let min_cap = (tech_cap + cc_buffer).clamp(0.01, 1.0);
        if let Some(cb) = firm.checking_bank_mut() {
            cb.reserve_floor = eff_floor;
            cb.min_capital_ratio = min_cap;
            if cb.target_reserve_ratio < eff_floor {
                cb.target_reserve_ratio = eff_floor;
            }
            cb.fiduciary_created_today = 0.0;
            cb.fiduciary_retired_today = 0.0;
        }
        let cb_need = match firm.checking_bank() {
            Some(cb) if cb.enabled && !cb.closing => cb.daily_clerical_need(),
            _ => continue,
        };
        let sb_need = firm
            .bank()
            .filter(|b| b.enabled && !b.closing)
            .map(|b| super::bank::Bank::overhead_for(b.total_deposits(), b.total_loans()))
            .unwrap_or(0.0);
        let fulfillment = if let Some(good) = clerical {
            let have = firm.holding(good).max(0.0);
            let needs = if sb_need > 0.0 { vec![sb_need, cb_need] } else { vec![cb_need] };
            let (given, _) = allocate_finance_labor(have, &needs);
            let cb_got = *given.last().unwrap_or(&0.0);
            if cb_got > 0.0 {
                firm.release_good(good, cb_got);
            }
            if cb_need > 0.0 { (cb_got / cb_need).clamp(0.0, 1.0) } else { 1.0 }
        } else {
            1.0
        };
        if let Some(cb) = firm.checking_bank_mut() {
            cb.day_net = -(cb_need * fulfillment * clerical_price);
            cb.stats.clerical_spend += cb_need * fulfillment * clerical_price;
            cb.clerical_fulfillment = fulfillment;
            cb.stats.transfers += cb.transfers_today as u64;
            cb.stats.transfer_volume += cb.transfer_volume_today;
            cb.transfers_today = 0;
            cb.transfer_volume_today = 0.0;
        }
    }

    // 2. Built-in daily net settlement between checking banks.
    settle_checking_net_positions(coin, firms);

    // 3. Withdrawals from troubled/closing checking banks, and on-demand cash top-ups.
    let cb_indices: Vec<usize> = firms
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.is_dead() && f.checking_bank().is_some())
        .map(|(i, _)| i)
        .collect();

    let mut fled: BTreeSet<Actor> = BTreeSet::new();
    for &b_idx in &cb_indices {
        let cash = firms[b_idx].holding(coin);
        let troubled = firms[b_idx]
            .checking_bank()
            .is_some_and(|cb| is_troubled_checking_bank_with_tolerance(cb, cash, arrears_limit, shortfall_tolerance));
        if !troubled {
            continue;
        }
        let depositors: Vec<(Actor, f64)> = firms[b_idx]
            .checking_bank()
            .map(|cb| cb.deposits.iter().map(|(&a, &v)| (a, v)).collect())
            .unwrap_or_default();
        for (actor, bal) in depositors {
            if market.player_banking.skips_automatic(actor) {
                continue;
            }
            if withdraw_from_checking(actor, bal, coin, b_idx, pops, firms) > 0.0 {
                fled.insert(actor);
            }
        }
    }

    // 4. Pops and firms rebalance checking toward the share of liquid wealth set by finance tech.
    let healthy_banks: Vec<usize> = cb_indices
        .iter()
        .copied()
        .filter(|&i| {
            let cash = firms[i].holding(coin);
            firms[i]
                .checking_bank()
                .is_some_and(|cb| !is_troubled_checking_bank_with_tolerance(cb, cash, arrears_limit, shortfall_tolerance))
        })
        .collect();
    rebalance_checking(coin, market, factuals, &cb_indices, &healthy_banks, &fled, pops, firms);

    // 5. Loan repayments (destroying coin to retire fiduciary_outstanding) and defaults.
    let mut defaults_today_by_idx: Vec<(usize, f64, f64)> = Vec::new();
    for &b_idx in &cb_indices {
        let loans_before = firms[b_idx].checking_bank().map(|cb| cb.total_loans()).unwrap_or(0.0);
        let loans = match firms[b_idx].checking_bank_mut() {
            Some(cb) if !cb.loans.is_empty() => std::mem::take(&mut cb.loans),
            _ => {
                defaults_today_by_idx.push((b_idx, 0.0, loans_before));
                continue;
            }
        };
        let mut kept = Vec::new();
        let mut defaults_today = 0.0;
        for mut loan in loans {
            if loan.principal < BANK_MIN_AMOUNT {
                continue;
            }
            let interest = (loan.principal * loan.rate).max(0.0);
            let rem = loan.term_days.saturating_sub(loan.age);
            let due_principal = if rem <= 1 {
                loan.principal
            } else {
                (loan.principal / rem as f64).min(loan.principal)
            };
            let due = interest + due_principal;
            // Checking pays first, straight into the lending bank's books.
            let has_checking = match loan.borrower {
                Actor::Pop(id) => pops.iter().find(|p| p.get_id() == id).is_some_and(|p| p.checking_bank().is_some()),
                Actor::Firm(id) => firms.iter().position(|f| f.get_id() == id && !f.is_dead())
                    .is_some_and(|i| i != b_idx && firms[i].checking_bank_account().is_some()),
                _ => false,
            };
            let from_checking = if has_checking && due.is_finite() && due > BANK_MIN_AMOUNT {
                let lender = Actor::Firm(firms[b_idx].get_id());
                super::checking_pay::pay_checking_portion(
                    &mut super::checking_pay::SliceBooks::new(pops, firms),
                    loan.borrower, lender, coin, due, true,
                )
            } else {
                0.0
            };
            let cash_due = if from_checking > 0.0 { (due - from_checking).max(0.0) } else { due };
            let cash_paid = match loan.borrower {
                Actor::Pop(id) => {
                    if let Some(pop) = pops.iter_mut().find(|p| p.id == id) {
                        pop.pay_up_to(coin, cash_due)
                    } else {
                        0.0
                    }
                }
                Actor::Firm(id) => {
                    if let Some(f_idx) = firms.iter().position(|f| f.id == id && !f.is_dead()) {
                        if f_idx == b_idx { 0.0 } else { firms[f_idx].release_good(coin, cash_due) }
                    } else {
                        0.0
                    }
                }
                _ => 0.0,
            };
            let paid = from_checking + cash_paid;
            if paid > 0.0 {
                firms[b_idx].receive_good(coin, cash_paid);
                let paid_int = paid.min(interest);
                let paid_prin = (paid - paid_int).max(0.0).min(loan.principal);
                loan.principal = (loan.principal - paid_prin).max(0.0);
                let carried_due = loan.transferred_fiduciary_due(paid_prin);
                let retire_target = firms[b_idx]
                    .checking_bank()
                    .map(|cb| paid_prin.max(carried_due).min(cb.get_fiduciary_outstanding()))
                    .unwrap_or(0.0);
                let mut destroyed_now = 0.0;
                if retire_target > BANK_MIN_AMOUNT {
                    let destroyed = firms[b_idx].release_good(coin, retire_target);
                    destroyed_now = destroyed;
                    if destroyed > 0.0 {
                        if let Some(cb) = firms[b_idx].checking_bank_mut() {
                            cb.fiduciary_outstanding = (cb.fiduciary_outstanding - destroyed).max(0.0);
                            cb.fiduciary_retired_today += destroyed;
                            cb.stats.fiduciary_retired += destroyed;
                        }
                        flows.retired_by_repayment += destroyed;
                    }
                }
                if loan.transferred_fiduciary > 0.0 {
                    let retired = destroyed_now.min(carried_due.max(0.0));
                    loan.transferred_fiduciary = (loan.transferred_fiduciary - retired).max(0.0);
                    if let Some(cb) = firms[b_idx].checking_bank() {
                        loan.transferred_fiduciary = loan.transferred_fiduciary.min(cb.get_fiduciary_outstanding());
                    }
                }
                if let Some(cb) = firms[b_idx].checking_bank_mut() {
                    cb.day_net += paid_int;
                    cb.stats.interest_income += paid_int;
                }
            }
            if paid + BANK_MIN_AMOUNT < due {
                loan.arrears = loan.arrears.saturating_add(1);
            } else {
                loan.arrears = 0;
            }
            loan.age = loan.age.saturating_add(1);
            if loan.arrears >= LOAN_DEFAULT_DAYS {
                // Loan principal is written off, but fiduciary_outstanding is NEVER written off.
                defaults_today += loan.principal;
                if let Some(cb) = firms[b_idx].checking_bank_mut() {
                    cb.day_net -= loan.principal;
                    cb.stats.defaults += loan.principal;
                }
            } else if loan.principal >= BANK_MIN_AMOUNT {
                kept.push(loan);
            }
        }
        if let Some(cb) = firms[b_idx].checking_bank_mut() {
            cb.loans = kept;
        }
        defaults_today_by_idx.push((b_idx, defaults_today, loans_before));

        // 5b. Voluntary retirement of uncovered fiduciary credit from free coin above target reserves.
        let cash = firms[b_idx].holding(coin);
        let voluntary_target = firms[b_idx]
            .checking_bank()
            .map(|cb| {
                if !cb.is_open_for_accounts() {
                    return 0.0;
                }
                let uncovered = (cb.get_fiduciary_outstanding() - cb.total_loans()).max(0.0);
                if uncovered <= BANK_MIN_AMOUNT {
                    return 0.0;
                }
                let spare = (cash - cb.target_reserves() - BANK_VIABLE_CAPITAL).max(0.0);
                (uncovered.min(spare) * cfg.fiduciary_voluntary_retire_share)
                    .min(cb.get_fiduciary_outstanding())
            })
            .unwrap_or(0.0);
        if voluntary_target > BANK_MIN_AMOUNT {
            let destroyed = firms[b_idx].release_good(coin, voluntary_target);
            if destroyed > 0.0 {
                if let Some(cb) = firms[b_idx].checking_bank_mut() {
                    cb.fiduciary_outstanding = (cb.fiduciary_outstanding - destroyed).max(0.0);
                    cb.fiduciary_retired_today += destroyed;
                    cb.stats.fiduciary_retired += destroyed;
                }
                flows.retired_by_bank += destroyed;
            }
        }
    }

    // 6. New loans: fiduciary banks create ordinary coin within reserve/capital/growth limits;
    //    non-fiduciary banks lend existing free coin above checking deposits.
    let mut lenders: Vec<(usize, f64, bool)> = healthy_banks
        .iter()
        .copied()
        .filter_map(|i| {
            let cash = firms[i].holding(coin);
            let cb = firms[i].checking_bank()?;
            let cap = if cb.fiduciary_enabled {
                cb.fiduciary_lending_capacity(cash, cfg)
            } else {
                cb.lendable_cash(cash)
            };
            (cap > BANK_MIN_AMOUNT).then_some((i, cb.loan_rate, cb.fiduciary_enabled))
        })
        .collect();
    lenders.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));

    if !lenders.is_empty() {
        let borrower_firms: Vec<(usize, f64)> = firms
            .iter()
            .filter(|f| !f.is_dead() && f.bank().is_none() && f.checking_bank().is_none())
            .filter_map(|f| {
                let day_cost = f.day_cost().unwrap_or(0.0);
                let target = f.reserve_target.max(day_cost * 2.0);
                let have = f.holding(coin) + f.checking_balance();
                let gap = (target - have).max(0.0);
                (gap > BANK_MIN_AMOUNT).then_some((f.id, gap.min(day_cost * 3.0).max(gap)))
            })
            .collect();
        for (fid, mut need) in borrower_firms {
            let actor = Actor::Firm(fid);
            if market.player_banking.skips_automatic(actor) {
                continue;
            }
            for &(l_idx, _, is_fid) in &lenders {
                if need <= BANK_MIN_AMOUNT {
                    break;
                }
                let lender_id = firms[l_idx].id;
                if lender_id == fid {
                    continue;
                }
                // Fiduciary banks do not lend to their controlling owners.
                if is_fid && market.ownership_graph.controlling_parent_of(lender_id) == Some(fid) {
                    continue;
                }
                let cash = firms[l_idx].holding(coin);
                let borrower_arrears = firms[l_idx]
                    .checking_bank()
                    .is_some_and(|cb| cb.loans.iter().any(|l| l.borrower == actor && l.arrears > 0));
                let affinity = market.relations.affinity(Actor::Firm(lender_id), actor);
                let aff_mult = (1.0 - 0.25 * affinity).clamp(0.75, 1.5);
                if is_fid {
                    let (cap, room, quoted_rate) = match firms[l_idx].checking_bank() {
                        Some(cb) => (
                            cb.fiduciary_lending_capacity(cash, cfg),
                            cb.single_borrower_room(cash, actor, cfg),
                            cb.quote_loan_rate(aff_mult, borrower_arrears),
                        ),
                        None => continue,
                    };
                    let max_loan = (cap * LOAN_MAX_SINGLE_SHARE).min(room);
                    let amt = need.min(max_loan);
                    if amt <= BANK_MIN_AMOUNT {
                        continue;
                    }
                    // Origination: create ordinary coin directly for the borrower.
                    if let Some(bf) = firms.iter_mut().find(|f| f.id == fid) {
                        bf.receive_good(coin, amt);
                    } else {
                        continue;
                    }
                    if let Some(cb) = firms[l_idx].checking_bank_mut() {
                        cb.fiduciary_outstanding += amt;
                        cb.fiduciary_created_today += amt;
                        cb.stats.fiduciary_created += amt;
                        let mut loan = Loan::new(actor, amt, quoted_rate, LOAN_DEFAULT_TERM_DAYS);
                        loan.kind = LoanKind::WorkingCapital;
                        cb.loans.push(loan);
                    }
                    flows.created += amt;
                    need -= amt;
                } else {
                    let (free, fulfill, quoted_rate) = match firms[l_idx].checking_bank() {
                        Some(cb) => (
                            cb.lendable_cash(cash),
                            cb.clerical_fulfillment,
                            cb.quote_loan_rate(aff_mult, borrower_arrears),
                        ),
                        None => continue,
                    };
                    let max_loan = free * LOAN_MAX_SINGLE_SHARE * fulfill;
                    let amt = need.min(max_loan);
                    if amt <= BANK_MIN_AMOUNT {
                        continue;
                    }
                    let moved = firms[l_idx].release_good(coin, amt);
                    if moved <= 0.0 {
                        continue;
                    }
                    if let Some(bf) = firms.iter_mut().find(|f| f.id == fid) {
                        bf.receive_good(coin, moved);
                    }
                    if let Some(cb) = firms[l_idx].checking_bank_mut() {
                        let mut loan = Loan::new(actor, moved, quoted_rate, LOAN_DEFAULT_TERM_DAYS);
                        loan.kind = LoanKind::WorkingCapital;
                        cb.loans.push(loan);
                    }
                    need -= moved;
                }
            }
        }
    }

    // 7. Per-bank account fees and interest, EMAs, reserve-floor watch, target review, rates, and streaks.
    let upkeep_cost = CheckingBank::overhead_for(0, 0, 0) * clerical_price;
    let tiny_limit = upkeep_cost * cfg.drop_tiny_upkeep_ratio;
    let review_days = cfg.reserve_target_review_days.max(1) as u64;
    for &(b_idx, defaults_today, loans_before) in &defaults_today_by_idx {
        let cash = firms[b_idx].holding(coin);
        let firm_id = firms[b_idx].id;
        let aggression = firms[b_idx].personality.aggression;
        let Some(cb) = firms[b_idx].checking_bank_mut() else { continue };
        cb.apply_account_terms(cash);

        // Update 10-day outflow & deposit EMAs and 90-day default ratio EMA.
        let cur_deposits = cb.total_deposits();
        let net_outflow = (cb.prev_deposits - cur_deposits).max(0.0);
        cb.outflow_ema = cb.outflow_ema * 0.9 + net_outflow * 0.1;
        cb.deposit_avg_ema = if cb.deposit_avg_ema <= BANK_MIN_AMOUNT {
            cur_deposits
        } else {
            cb.deposit_avg_ema * 0.9 + cur_deposits * 0.1
        };
        cb.prev_deposits = cur_deposits;
        let day_def_ratio = if loans_before > BANK_MIN_AMOUNT {
            (defaults_today / loans_before).clamp(0.0, 1.0)
        } else {
            0.0
        };
        cb.default_ratio_ema = cb.default_ratio_ema * (89.0 / 90.0) + day_def_ratio * (1.0 / 90.0);

        // Track consecutive days below the effective reserve floor.
        if cb.fiduciary_enabled && cash + BANK_MIN_AMOUNT < cb.required_reserves() {
            cb.days_below_floor = cb.days_below_floor.saturating_add(1);
        } else {
            cb.days_below_floor = 0;
        }
        cb.watched = cb.days_below_floor >= cfg.fiduciary_floor_watch_days;

        // Periodic reserve target review (always enforce floor upward immediately).
        if cb.target_reserve_ratio < cb.reserve_floor {
            cb.target_reserve_ratio = cb.reserve_floor;
        }
        let review_tick = (cb.age_days as u64).wrapping_add(firm_id as u64) % review_days == 0;
        if review_tick {
            cb.review_reserve_target(aggression, cash, cfg);
        }

        cb.adjust_rates_with_config(cash, cfg);
        cb.age_days = cb.age_days.saturating_add(1);
        cb.ema_profit = cb.ema_profit * 0.9 + cb.day_net * 0.1;
        let book = cb.total_deposits() + cb.total_loans() + cb.get_fiduciary_outstanding();
        if book < BANK_MIN_AMOUNT {
            cb.idle_days = cb.idle_days.saturating_add(1);
        } else {
            cb.idle_days = 0;
        }
        if cb.day_net < -BANK_MIN_AMOUNT {
            cb.loss_days = cb.loss_days.saturating_add(1);
        } else {
            cb.loss_days = 0;
        }
        if cb.equity(cash) < BANK_VIABLE_CAPITAL {
            cb.low_capital_days = cb.low_capital_days.saturating_add(1);
        } else {
            cb.low_capital_days = 0;
        }
        if cb.loans.is_empty() && book <= tiny_limit {
            cb.tiny_days = cb.tiny_days.saturating_add(1);
        } else {
            cb.tiny_days = 0;
        }
    }

    refresh_checking_caches(pops, firms);
    flows
}

/// # Actor Checking Target
///
/// Counts the banking and finance techs known by the market shared by
/// everyone in the actor's area, plus [firm] knowledge when the actor is a
/// firm. Returns the configured checking share for that count. Technologies
/// absent from the tree do not count.
pub fn actor_checking_target(market: &Market, factuals: &Factuals, firm: Option<&Firm>) -> f64 {
    let mut holders = vec![market.get_tech_state()];
    if let Some(f) = firm {
        holders.push(f.get_tech_state());
    }
    let tree = factuals.get_tech_tree();
    let count = tree
        .get_techs()
        .values()
        .filter(|tech| tech.get_features().iter().any(|f| f == super::checking_bank::CHECKING_SHARE_STEP_FEATURE))
        .filter(|tech| tree.is_known(tech.get_id(), &holders))
        .count();
    factuals.get_finance_config().checking_target_share(count)
}

/// # Rebalance Checking
///
/// Moves coin between cash and checking accounts for automatic pops and
/// non-bank firms. Liquid wealth is cash plus checking and savings deposits;
/// coin a firm earmarked for its lines, plan, or other modules is excluded.
/// When the checking share leaves the hysteresis band, deposits into a
/// healthy bank or withdraws from the actor's checking banks to reach the
/// target. Actors in [fled] left a troubled checking bank today and do not
/// deposit again until a later day.
fn rebalance_checking(
    coin: usize,
    market: &Market,
    factuals: &Factuals,
    cb_indices: &[usize],
    healthy_banks: &[usize],
    fled: &BTreeSet<Actor>,
    pops: &mut [Pop],
    firms: &mut [Firm],
) {
    let cfg = factuals.get_finance_config();
    // Gather each actor's checking accounts and savings from the bank books.
    let mut checking: BTreeMap<Actor, Vec<(usize, f64)>> = BTreeMap::new();
    let mut savings: BTreeMap<Actor, f64> = BTreeMap::new();
    for (i, f) in firms.iter().enumerate() {
        if cb_indices.contains(&i) {
            if let Some(cb) = f.checking_bank() {
                for (&actor, &bal) in cb.get_deposits() {
                    if bal.is_finite() && bal > 0.0 {
                        checking.entry(actor).or_default().push((i, bal));
                    }
                }
            }
        }
        if !f.is_dead() {
            if let Some(sb) = f.bank() {
                for (&actor, &bal) in sb.get_deposits() {
                    if bal.is_finite() && bal > 0.0 {
                        *savings.entry(actor).or_insert(0.0) += bal;
                    }
                }
            }
        }
    }

    // Actor, liquid cash, cash available to deposit, target share, primary checking bank.
    let mut actors: Vec<(Actor, f64, f64, f64, Option<usize>)> = Vec::new();
    let pop_target = actor_checking_target(market, factuals, None);
    for p in pops.iter() {
        actors.push((
            Actor::Pop(p.get_id()),
            p.holding(coin).max(0.0),
            p.spare(coin).max(0.0),
            pop_target,
            p.checking_bank(),
        ));
    }
    for f in firms.iter() {
        if f.is_dead() || f.bank().is_some() || f.checking_bank().is_some() {
            continue;
        }
        let free = (f.holding(coin).max(0.0) - f.get_committed_funds() - f.econ_reserve_need(market, factuals)).max(0.0);
        actors.push((
            Actor::Firm(f.get_id()),
            free,
            free,
            actor_checking_target(market, factuals, Some(f)),
            f.checking_bank_account(),
        ));
    }
    actors.sort_by_key(|row| row.0);

    for (actor, cash, available, target, current) in actors {
        if market.get_player_banking().skips_automatic(actor) {
            continue;
        }
        let accounts = checking.get(&actor).map(Vec::as_slice).unwrap_or(&[]);
        let held: f64 = accounts.iter().map(|(_, bal)| *bal).sum();
        let liquid = cash + held + savings.get(&actor).copied().unwrap_or(0.0);
        let adjustment = cfg.checking_adjustment(liquid, held, target);
        if adjustment > BANK_MIN_AMOUNT {
            if fled.contains(&actor) || healthy_banks.is_empty() {
                continue;
            }
            let primary = accounts
                .iter()
                .fold(None, |best: Option<(usize, f64)>, &(i, bal)| match best {
                    Some((_, b)) if b >= bal => best,
                    _ => Some((firms[i].get_id(), bal)),
                })
                .map(|(id, _)| id)
                .or(current);
            if let Some(b_idx) = pick_checking_bank(actor, primary, healthy_banks, firms, market) {
                if Actor::Firm(firms[b_idx].get_id()) != actor {
                    deposit_into_checking(actor, adjustment.min(available), coin, b_idx, pops, firms);
                }
            }
        } else if adjustment < -BANK_MIN_AMOUNT {
            // Withdraw the excess from the largest checking account first.
            let mut order = accounts.to_vec();
            order.sort_by(|a, b| b.1.total_cmp(&a.1).then(firms[a.0].get_id().cmp(&firms[b.0].get_id())));
            let mut remaining = -adjustment;
            for (b_idx, bal) in order {
                if remaining <= BANK_MIN_AMOUNT {
                    break;
                }
                remaining -= withdraw_from_checking(actor, remaining.min(bal), coin, b_idx, pops, firms);
            }
        }
    }
}

/// # Pick Checking Bank
///
/// Chooses a healthy checking bank for [actor], preferring the player's chosen
/// checking bank when applicable, otherwise keeping the actor's existing primary
/// checking bank if healthy, otherwise picking deterministically by lowest fee
/// and lowest firm id.
fn pick_checking_bank(
    actor: Actor,
    current_bank: Option<usize>,
    healthy_banks: &[usize],
    firms: &[Firm],
    market: &Market,
) -> Option<usize> {
    if market.player_banking.is_player_actor(actor) {
        if let Some(pref) = market.player_banking.preferred_checking_bank {
            if let Some(&idx) = healthy_banks.iter().find(|&&i| firms[i].id == pref) {
                return Some(idx);
            }
        }
    }
    if let Some(cur) = current_bank {
        if let Some(&idx) = healthy_banks.iter().find(|&&i| firms[i].id == cur) {
            return Some(idx);
        }
    }
    healthy_banks
        .iter()
        .copied()
        .filter(|&i| Actor::Firm(firms[i].id) != actor)
        .min_by(|&a, &b| {
            let fa = firms[a].checking_bank().map(|c| c.transfer_fee + c.account_fee).unwrap_or(0.0);
            let fb = firms[b].checking_bank().map(|c| c.transfer_fee + c.account_fee).unwrap_or(0.0);
            fa.partial_cmp(&fb)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(firms[a].id.cmp(&firms[b].id))
        })
}
