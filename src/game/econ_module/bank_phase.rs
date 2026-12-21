//! Daily banking phase: withdrawals, deposits, loan repayments & defaults,
//! new loans (firms & pops), deposit interest, and rate adjustment.
//!
//! Runs inside [`crate::game::market::Market::market_day`] right after
//! `run_market_phase` and before border trade so borrowers have cash on hand
//! before shopping. Every coin movement is a 1-to-1 domestic transfer between
//! listed actors (zero coin minted or destroyed).

use std::collections::BTreeMap;

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::pop::Pop;
use crate::game::trade::FOREIGN_TRADER_ID;

use super::bank::{Bank, Loan};
use super::constants::{
    BANK_FIRM_DEPOSIT_BUFFER_MULT, BANK_MIN_AMOUNT, BANK_POP_DEPOSIT_BUFFER_DAYS,
    BANK_POP_WITHDRAW_DAYS, LOAN_DEFAULT_DAYS, LOAN_DEFAULT_TERM_DAYS, LOAN_FIRM_MAX_LEVERAGE,
    LOAN_MAX_SINGLE_SHARE, LOAN_POP_MAX_DAYS_NEEDS,
};
use super::EconomicModule;

/// Extracts a mutable reference to the first `Bank` module on `firm`.
fn firm_bank_mut(firm: &mut Firm) -> Option<&mut Bank> {
    firm.econ_modules.iter_mut().find_map(|m| match m {
        EconomicModule::Bank(b) => Some(b),
        _ => None,
    })
}

/// Extracts a shared reference to the first `Bank` module on `firm`.
fn firm_bank(firm: &Firm) -> Option<&Bank> {
    firm.econ_modules.iter().find_map(|m| match m {
        EconomicModule::Bank(b) => Some(b),
        _ => None,
    })
}

/// Transfers `amount` of `coin` from `firms[bank_idx]` to `recipient`.
/// Returns the actual coin transferred.
fn transfer_from_bank(
    bank_idx: usize,
    recipient: Actor,
    coin: usize,
    amount: f64,
    pops: &mut [Pop],
    firms: &mut [Firm],
) -> f64 {
    if amount <= BANK_MIN_AMOUNT || !amount.is_finite() {
        return 0.0;
    }
    match recipient {
        Actor::Pop(pid) => {
            let Some(pop) = pops.iter_mut().find(|p| p.id == pid) else {
                return 0.0;
            };
            let paid = firms[bank_idx].release_good(coin, amount);
            if paid > 0.0 {
                pop.receive_payment(coin, paid);
            }
            paid
        }
        Actor::Firm(fid) => {
            let Some(other_idx) = firms.iter().position(|f| f.id == fid && !f.is_dead()) else {
                return 0.0;
            };
            if other_idx == bank_idx {
                return 0.0;
            }
            let paid = firms[bank_idx].release_good(coin, amount);
            if paid > 0.0 {
                firms[other_idx].receive_good(coin, paid);
            }
            paid
        }
        _ => 0.0,
    }
}

/// Transfers up to `amount` of `coin` from `payer` to `firms[bank_idx]`.
/// Returns the actual coin transferred.
fn transfer_to_bank(
    bank_idx: usize,
    payer: Actor,
    coin: usize,
    amount: f64,
    pops: &mut [Pop],
    firms: &mut [Firm],
) -> f64 {
    if amount <= BANK_MIN_AMOUNT || !amount.is_finite() {
        return 0.0;
    }
    match payer {
        Actor::Pop(pid) => {
            let Some(pop) = pops.iter_mut().find(|p| p.id == pid) else {
                return 0.0;
            };
            let take = amount.min(pop.holding(coin)).max(0.0);
            if take <= BANK_MIN_AMOUNT {
                return 0.0;
            }
            pop.pay_out(coin, take);
            firms[bank_idx].receive_good(coin, take);
            take
        }
        Actor::Firm(fid) => {
            let Some(other_idx) = firms.iter().position(|f| f.id == fid && !f.is_dead()) else {
                return 0.0;
            };
            if other_idx == bank_idx {
                return 0.0;
            }
            let take = firms[other_idx].release_good(coin, amount);
            if take > 0.0 {
                firms[bank_idx].receive_good(coin, take);
            }
            take
        }
        _ => 0.0,
    }
}

/// Runs the daily banking phase across all live bank firms in `firms`.
///
/// Order:
/// 1. Withdrawals (queued first, then new; pro-rated if bank cash is short).
/// 2. Deposits (spare coin from pops and non-bank firms).
/// 3. Loan repayments and defaults.
/// 4. New loans (firms and pops).
/// 5. Deposit interest (paid in cash above required reserves, or capitalized).
/// 6. Rate adjustment and streak updates.
pub fn run_bank_phase(
    market: &Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
) {
    let Some(coin) = market.principal() else {
        return;
    };

    let mut bank_indices: Vec<usize> = firms
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.is_dead() && f.id != FOREIGN_TRADER_ID && f.is_bank())
        .map(|(idx, _)| idx)
        .collect();
    if bank_indices.is_empty() {
        return;
    }
    bank_indices.sort_by_key(|&idx| firms[idx].id);

    // Reset daily net at the start of each bank's day.
    for &idx in &bank_indices {
        if let Some(bank) = firm_bank_mut(&mut firms[idx]) {
            bank.day_net = 0.0;
        }
    }

    // -----------------------------------------------------------------------
    // 1. Withdrawals (queued first, then new; pro-rated under liquidity run)
    // -----------------------------------------------------------------------
    for &bank_idx in &bank_indices {
        let bank_id = firms[bank_idx].id;
        let depositors: Vec<(Actor, f64)> = firm_bank(&firms[bank_idx])
            .map(|b| b.deposits.iter().map(|(&a, &v)| (a, v)).collect())
            .unwrap_or_default();

        let mut new_requests: Vec<(Actor, f64)> = Vec::new();
        for (actor, bal) in depositors {
            if bal <= BANK_MIN_AMOUNT {
                continue;
            }
            let short = match actor {
                Actor::Pop(pid) => pops
                    .iter()
                    .find(|p| p.id == pid)
                    .map(|p| {
                        let need = p.day_savings(market) * BANK_POP_WITHDRAW_DAYS;
                        (need - p.holding(coin)).max(0.0)
                    })
                    .unwrap_or(0.0),
                Actor::Firm(fid) if fid != bank_id => firms
                    .iter()
                    .find(|f| f.id == fid && !f.is_dead())
                    .map(|f| {
                        let need = f.reserve_target + f.line_fund + f.plan.fund + f.day_cost().unwrap_or(0.0);
                        (need - f.holding(coin)).max(0.0)
                    })
                    .unwrap_or(0.0),
                _ => 0.0,
            };
            if short > BANK_MIN_AMOUNT {
                new_requests.push((actor, short.min(bal)));
            }
        }

        // Merge new requests into pending_withdrawals, capped by deposit balance.
        let queue: Vec<(Actor, f64)> = {
            let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) else {
                continue;
            };
            for (actor, req) in new_requests {
                let bal = bank.deposits.get(&actor).copied().unwrap_or(0.0);
                let entry = bank.pending_withdrawals.entry(actor).or_insert(0.0);
                *entry = (*entry + req).min(bal);
            }
            // Drop any stale queued entries whose actor has no remaining deposit.
            bank.pending_withdrawals.retain(|actor, req| {
                let bal = bank.deposits.get(actor).copied().unwrap_or(0.0);
                *req = req.min(bal);
                *req > BANK_MIN_AMOUNT
            });
            bank.pending_withdrawals.iter().map(|(&a, &v)| (a, v)).collect()
        };

        let total_req: f64 = queue.iter().map(|(_, v)| *v).sum();
        if total_req <= BANK_MIN_AMOUNT {
            continue;
        }
        let avail = firms[bank_idx].holding(coin);
        if avail <= BANK_MIN_AMOUNT {
            continue;
        }
        let ratio = (avail / total_req).min(1.0);
        for (actor, req) in queue {
            let pay = (req * ratio).min(firms[bank_idx].holding(coin));
            let actual = transfer_from_bank(bank_idx, actor, coin, pay, pops, firms);
            if actual > 0.0 {
                if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                    if let Some(bal) = bank.deposits.get_mut(&actor) {
                        *bal = (*bal - actual).max(0.0);
                    }
                    if bank.deposits.get(&actor).copied().unwrap_or(0.0) <= BANK_MIN_AMOUNT {
                        bank.deposits.remove(&actor);
                    }
                    if let Some(rem) = bank.pending_withdrawals.get_mut(&actor) {
                        *rem = (*rem - actual).max(0.0);
                    }
                    if bank.pending_withdrawals.get(&actor).copied().unwrap_or(0.0) <= BANK_MIN_AMOUNT {
                        bank.pending_withdrawals.remove(&actor);
                    }
                    bank.stats.withdrawals_paid += actual;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // 2. Deposits (spare coin from pops and non-bank firms)
    // -----------------------------------------------------------------------
    // Pick the healthy live bank (no queued withdrawals) offering the highest deposit rate.
    let best_deposit_bank = bank_indices
        .iter()
        .copied()
        .filter(|&idx| {
            firm_bank(&firms[idx])
                .map(|b| b.total_pending_withdrawals() <= BANK_MIN_AMOUNT)
                .unwrap_or(false)
        })
        .max_by(|&a, &b| {
            let ra = firm_bank(&firms[a]).map(|bk| bk.deposit_rate).unwrap_or(0.0);
            let rb = firm_bank(&firms[b]).map(|bk| bk.deposit_rate).unwrap_or(0.0);
            ra.total_cmp(&rb).then_with(|| firms[b].id.cmp(&firms[a].id))
        });

    if let Some(bank_idx) = best_deposit_bank {
        // Pop deposits (sorted by pop id).
        let mut pop_deposits: Vec<(usize, f64)> = pops
            .iter()
            .filter_map(|p| {
                let keep = p.day_savings(market) * BANK_POP_DEPOSIT_BUFFER_DAYS;
                let spare = (p.holding(coin) - keep).max(0.0);
                let dep = spare * 0.5;
                (dep > BANK_MIN_AMOUNT).then_some((p.id, dep))
            })
            .collect();
        pop_deposits.sort_by_key(|(id, _)| *id);
        for (pid, dep) in pop_deposits {
            let actual = transfer_to_bank(bank_idx, Actor::Pop(pid), coin, dep, pops, firms);
            if actual > 0.0 {
                if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                    *bank.deposits.entry(Actor::Pop(pid)).or_insert(0.0) += actual;
                    bank.stats.deposits_received += actual;
                }
            }
        }

        // Non-bank firm deposits (sorted by firm id).
        let mut firm_deposits: Vec<(usize, f64)> = firms
            .iter()
            .filter(|f| !f.is_dead() && f.id != FOREIGN_TRADER_ID && !f.is_bank())
            .filter_map(|f| {
                let econ_res = f.econ_reserve_need(market, factuals);
                let keep = f.reserve_target * BANK_FIRM_DEPOSIT_BUFFER_MULT
                    + f.line_fund
                    + f.plan.fund
                    + econ_res;
                let spare = (f.holding(coin) - keep).max(0.0);
                let dep = spare * 0.5;
                (dep > BANK_MIN_AMOUNT).then_some((f.id, dep))
            })
            .collect();
        firm_deposits.sort_by_key(|(id, _)| *id);
        for (fid, dep) in firm_deposits {
            let actual = transfer_to_bank(bank_idx, Actor::Firm(fid), coin, dep, pops, firms);
            if actual > 0.0 {
                if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                    *bank.deposits.entry(Actor::Firm(fid)).or_insert(0.0) += actual;
                    bank.stats.deposits_received += actual;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // 3. Loan repayments & defaults
    // -----------------------------------------------------------------------
    for &bank_idx in &bank_indices {
        let mut loans = firm_bank_mut(&mut firms[bank_idx])
            .map(|b| std::mem::take(&mut b.loans))
            .unwrap_or_default();
        let mut interest_earned = 0.0;
        let mut principal_repaid = 0.0;
        let mut defaults = 0.0;

        let mut surviving = Vec::with_capacity(loans.len());
        for mut loan in loans.drain(..) {
            loan.age = loan.age.saturating_add(1);
            let interest_due = loan.principal * loan.rate;
            let total_due = (loan.principal + interest_due).min(loan.daily_payment.max(interest_due));
            let paid = transfer_to_bank(bank_idx, loan.borrower, coin, total_due, pops, firms);
            let int_paid = paid.min(interest_due);
            let prin_paid = (paid - int_paid).max(0.0).min(loan.principal);
            loan.principal = (loan.principal - prin_paid).max(0.0);
            interest_earned += int_paid;
            principal_repaid += prin_paid;

            if paid + BANK_MIN_AMOUNT < total_due {
                loan.arrears = loan.arrears.saturating_add(1);
            } else {
                loan.arrears = 0;
            }

            if loan.principal <= BANK_MIN_AMOUNT {
                // Loan fully repaid.
                continue;
            }
            if loan.arrears >= LOAN_DEFAULT_DAYS {
                // Write off defaulted loan as bank loss (no coin created or destroyed).
                defaults += loan.principal;
                continue;
            }
            surviving.push(loan);
        }

        if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
            bank.loans = surviving;
            bank.stats.interest_earned += interest_earned;
            bank.stats.loans_repaid += principal_repaid;
            bank.stats.loan_defaults += defaults;
            bank.day_net += interest_earned - defaults;
        }
    }

    // -----------------------------------------------------------------------
    // 4. New loans (firms and pops)
    // -----------------------------------------------------------------------
    // Track existing debt across all banks so no borrower over-leverages.
    let mut existing_debt: BTreeMap<Actor, f64> = BTreeMap::new();
    for &bank_idx in &bank_indices {
        if let Some(bank) = firm_bank(&firms[bank_idx]) {
            for loan in &bank.loans {
                *existing_debt.entry(loan.borrower).or_insert(0.0) += loan.principal;
            }
        }
    }

    // Rank banks cheapest loan rate first.
    let mut lending_banks = bank_indices.clone();
    lending_banks.sort_by(|&a, &b| {
        let ra = firm_bank(&firms[a]).map(|bk| bk.loan_rate).unwrap_or(f64::INFINITY);
        let rb = firm_bank(&firms[b]).map(|bk| bk.loan_rate).unwrap_or(f64::INFINITY);
        ra.total_cmp(&rb).then_with(|| firms[a].id.cmp(&firms[b].id))
    });

    // 4a. Firm borrowers (working capital shortfall).
    let mut firm_requests: Vec<(usize, f64)> = firms
        .iter()
        .filter(|f| !f.is_dead() && f.id != FOREIGN_TRADER_ID && !f.is_bank())
        .filter_map(|f| {
            let day_cost = f.day_cost().unwrap_or(0.0);
            let target = f.reserve_target.max(day_cost * 2.0);
            let short = (target - f.holding(coin)).max(0.0);
            let debt = existing_debt.get(&Actor::Firm(f.id)).copied().unwrap_or(0.0);
            let max_debt = day_cost.max(5.0) * LOAN_FIRM_MAX_LEVERAGE;
            let want = short.min((max_debt - debt).max(0.0));
            (want >= 1.0).then_some((f.id, want))
        })
        .collect();
    firm_requests.sort_by_key(|(id, _)| *id);

    for (fid, mut want) in firm_requests {
        for &bank_idx in &lending_banks {
            if want < 1.0 {
                break;
            }
            let cash = firms[bank_idx].holding(coin);
            let Some((lendable, rate)) = firm_bank(&firms[bank_idx]).map(|b| (b.lendable_cash(cash), b.loan_rate)) else {
                continue;
            };
            if lendable < 1.0 {
                continue;
            }
            let single_cap = (lendable * LOAN_MAX_SINGLE_SHARE).max(1.0).min(lendable);
            let grant = want.min(single_cap);
            let actual = transfer_from_bank(bank_idx, Actor::Firm(fid), coin, grant, pops, firms);
            if actual > BANK_MIN_AMOUNT {
                if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                    bank.loans.push(Loan::new(Actor::Firm(fid), actual, rate, LOAN_DEFAULT_TERM_DAYS));
                    bank.stats.loans_originated += actual;
                }
                *existing_debt.entry(Actor::Firm(fid)).or_insert(0.0) += actual;
                want -= actual;
            }
        }
    }

    // 4b. Pop borrowers (short of basic needs).
    let mut pop_requests: Vec<(usize, f64)> = pops
        .iter()
        .filter_map(|p| {
            let basic = p.day_savings(market);
            if basic <= BANK_MIN_AMOUNT {
                return None;
            }
            let short = (basic - p.holding(coin)).max(0.0);
            let debt = existing_debt.get(&Actor::Pop(p.id)).copied().unwrap_or(0.0);
            let max_debt = basic * LOAN_POP_MAX_DAYS_NEEDS;
            let want = short.min((max_debt - debt).max(0.0));
            (want >= 0.5).then_some((p.id, want))
        })
        .collect();
    pop_requests.sort_by_key(|(id, _)| *id);

    for (pid, mut want) in pop_requests {
        for &bank_idx in &lending_banks {
            if want < 0.5 {
                break;
            }
            let cash = firms[bank_idx].holding(coin);
            let Some((lendable, rate)) = firm_bank(&firms[bank_idx]).map(|b| (b.lendable_cash(cash), b.loan_rate)) else {
                continue;
            };
            if lendable < 0.5 {
                continue;
            }
            let single_cap = (lendable * LOAN_MAX_SINGLE_SHARE).max(0.5).min(lendable);
            let grant = want.min(single_cap);
            let actual = transfer_from_bank(bank_idx, Actor::Pop(pid), coin, grant, pops, firms);
            if actual > BANK_MIN_AMOUNT {
                if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                    bank.loans.push(Loan::new(Actor::Pop(pid), actual, rate, LOAN_DEFAULT_TERM_DAYS));
                    bank.stats.loans_originated += actual;
                }
                *existing_debt.entry(Actor::Pop(pid)).or_insert(0.0) += actual;
                want -= actual;
            }
        }
    }

    // -----------------------------------------------------------------------
    // 5. Deposit interest (cash above required reserves, else capitalized)
    // -----------------------------------------------------------------------
    for &bank_idx in &bank_indices {
        let cash = firms[bank_idx].holding(coin);
        let Some((rate, req_res, depositors)) = firm_bank(&firms[bank_idx]).map(|b| {
            (
                b.deposit_rate,
                b.required_reserves(),
                b.deposits.iter().map(|(&a, &v)| (a, v)).collect::<Vec<_>>(),
            )
        }) else {
            continue;
        };
        if rate <= 0.0 || depositors.is_empty() {
            continue;
        }
        let total_interest: f64 = depositors.iter().map(|(_, v)| v * rate).sum();
        if total_interest <= BANK_MIN_AMOUNT {
            continue;
        }
        let cash_excess = (cash - req_res).max(0.0);
        if cash_excess >= total_interest {
            // Pay interest in cash directly to depositors.
            let mut paid_total = 0.0;
            for (actor, bal) in depositors {
                let interest = bal * rate;
                if interest <= BANK_MIN_AMOUNT {
                    continue;
                }
                let actual = transfer_from_bank(bank_idx, actor, coin, interest, pops, firms);
                paid_total += actual;
                // If actor was not found in the market slice, capitalize into its book balance.
                let rem = (interest - actual).max(0.0);
                if rem > BANK_MIN_AMOUNT {
                    if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                        *bank.deposits.entry(actor).or_insert(0.0) += rem;
                        paid_total += rem;
                    }
                }
            }
            if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                bank.stats.interest_paid += paid_total;
                bank.day_net -= paid_total;
            }
        } else {
            // Cash-tight: capitalize interest into depositor book balances (never mints coin).
            if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                let mut cap_total = 0.0;
                for (actor, bal) in depositors {
                    let interest = bal * rate;
                    if interest > BANK_MIN_AMOUNT {
                        *bank.deposits.entry(actor).or_insert(0.0) += interest;
                        cap_total += interest;
                    }
                }
                bank.stats.interest_paid += cap_total;
                bank.day_net -= cap_total;
            }
        }
    }

    // -----------------------------------------------------------------------
    // 6. Rate adjustment and streak updates
    // -----------------------------------------------------------------------
    for &bank_idx in &bank_indices {
        let cash = firms[bank_idx].holding(coin);
        if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
            bank.adjust_rates(cash);
            bank.update_streaks(cash);
        }
    }
}
