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
use crate::game::nation::Nation;
use crate::game::pop::Pop;
use crate::game::trade::FOREIGN_TRADER_ID;

use super::bank::{clerical_good, firm_min_deposit_rate, pop_min_deposit_rate, Bank, Loan, LoanKind};
use super::constants::{
    BANK_EARLY_PAYDOWN_MAX_SHARE, BANK_EARLY_PAYDOWN_SPAN, BANK_EARLY_PAYDOWN_ZERO_AGGRESSION, BANK_FIRM_DEPOSIT_BUFFER_MULT, BANK_MIN_AMOUNT, BANK_MIN_OVERHEAD_CAPACITY, BANK_POP_DEPOSIT_BUFFER_DAYS,
    BANK_POP_WITHDRAW_DAYS, BANK_RATE_WITHDRAW_DUST, BANK_RATE_WITHDRAW_SHARE,
    BANK_RATE_WITHDRAW_ZERO_SHARE, BANK_WITHDRAW_HYSTERESIS_MULT, LOAN_DEFAULT_DAYS, LOAN_DEFAULT_TERM_DAYS, LOAN_FIRM_MAX_LEVERAGE,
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


/// # Actor Index
///
/// Slice positions of pops and live firms by actor id, built once per bank
/// day so bank transfers and lookups do not scan every actor.
///
/// A pop id maps to its first position. A firm id maps to its first live
/// position, the same firm a scan for that id that is not dead finds.
struct ActorIndex {
    pops: crate::game::util::HashMap<usize, usize>,
    firms: crate::game::util::HashMap<usize, usize>,
}

impl ActorIndex {
    /// # Build
    ///
    /// Indexes `pops` and the live firms in `firms` by id. Returns the index.
    fn build(pops: &[Pop], firms: &[Firm]) -> Self {
        let mut pop_at = crate::game::util::HashMap::default();
        for (at, pop) in pops.iter().enumerate() {
            pop_at.entry(pop.id).or_insert(at);
        }
        let mut firm_at = crate::game::util::HashMap::default();
        for (at, firm) in firms.iter().enumerate() {
            if !firm.is_dead() {
                firm_at.entry(firm.id).or_insert(at);
            }
        }
        Self { pops: pop_at, firms: firm_at }
    }

    /// # Pop Position
    ///
    /// Position of pop `id` in the pop slice, or None.
    fn pop(&self, id: usize) -> Option<usize> {
        self.pops.get(&id).copied()
    }

    /// # Live Firm Position
    ///
    /// Position of live firm `id` in the firm slice, or None.
    fn firm(&self, id: usize) -> Option<usize> {
        self.firms.get(&id).copied()
    }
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
    index: &ActorIndex,
) -> f64 {
    if amount <= BANK_MIN_AMOUNT || !amount.is_finite() {
        return 0.0;
    }
    match recipient {
        Actor::Pop(pid) => {
            let Some(pop) = index.pop(pid).map(|at| &mut pops[at]) else {
                return 0.0;
            };
            let paid = firms[bank_idx].release_good(coin, amount);
            if paid > 0.0 {
                pop.receive_payment(coin, paid);
            }
            paid
        }
        Actor::Firm(fid) => {
            let Some(other_idx) = index.firm(fid) else {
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
    index: &ActorIndex,
) -> f64 {
    if amount <= BANK_MIN_AMOUNT || !amount.is_finite() {
        return 0.0;
    }
    match payer {
        Actor::Pop(pid) => {
            let Some(pop) = index.pop(pid).map(|at| &mut pops[at]) else {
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
            let Some(other_idx) = index.firm(fid) else {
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

/// # Repay For Test
///
/// Builds an actor index and repays a savings loan, for payment tests.
#[cfg(test)]
pub(super) fn repay_for_test(bank_idx: usize, payer: Actor, coin: usize, amount: f64, pops: &mut [Pop], firms: &mut [Firm]) -> f64 {
    let index = ActorIndex::build(pops, firms);
    repay_savings_loan(bank_idx, payer, coin, amount, pops, firms, &index)
}

/// # Repay Savings Loan
///
/// Repays up to [amount] of [coin] from [payer] to the savings bank at
/// [bank_idx], using the payer's primary checking first and cash for the rest.
/// The lending bank receives the repayment itself. Returns the amount repaid.
fn repay_savings_loan(
    bank_idx: usize,
    payer: Actor,
    coin: usize,
    amount: f64,
    pops: &mut [Pop],
    firms: &mut [Firm],
    index: &ActorIndex,
) -> f64 {
    if amount <= BANK_MIN_AMOUNT || !amount.is_finite() {
        return 0.0;
    }
    // Keep the original exclusions for missing payers and self-payments.
    let exists = match payer {
        Actor::Pop(pid) => index.pop(pid).is_some(),
        Actor::Firm(fid) => index.firm(fid).is_some_and(|at| at != bank_idx),
        _ => false,
    };
    if !exists {
        return 0.0;
    }
    let lender = Actor::Firm(firms[bank_idx].get_id());
    let checking = super::checking_pay::pay_checking_portion(
        &mut super::checking_pay::SliceBooks::new(pops, firms),
        payer, lender, coin, amount, true,
    );
    let rest = (amount - checking).max(0.0);
    checking + transfer_to_bank(bank_idx, payer, coin, rest, pops, firms, index)
}

/// # Retire Savings Fiduciary Credit
///
/// Destroys the share of transferred fiduciary credit associated with
/// [paid_principal] collected on [loan] by the savings bank at [bank_idx].
/// Interest does not retire fiduciary credit.
fn retire_savings_fiduciary(bank_idx: usize, coin: usize, loan: &mut Loan, paid_principal: f64, firms: &mut [Firm]) {
    let due = loan.transferred_fiduciary_due(paid_principal);
    if due <= 0.0 {
        return;
    }
    let firm = &mut firms[bank_idx];
    let tracked = firm.bank().map(|b| b.get_fiduciary_outstanding()).unwrap_or(0.0);
    let want = due.min(tracked).min(firm.holding(coin).max(0.0));
    let destroyed = if want > 0.0 { firm.release_good(coin, want) } else { 0.0 };
    if let Some(bank) = firm.bank_mut() {
        bank.fiduciary_outstanding = (bank.fiduciary_outstanding - destroyed).max(0.0);
        bank.fiduciary_unbooked += destroyed;
    }
    loan.transferred_fiduciary = (loan.transferred_fiduciary - destroyed).max(0.0);
}

/// Coin a depositor pulls today because the bank's `deposit_rate` is too low
/// for it (zero when the rate is acceptable).
///
/// Hysteresis: an actor stops depositing below `min_rate` but only starts
/// leaving below `min_rate * BANK_WITHDRAW_HYSTERESIS_MULT` (or at a zero
/// rate). The pull is gradual: a share of the balance per day, a bigger share at
/// a zero rate, and the whole balance once it is dust.
fn rate_withdrawal(bank_rate: f64, min_rate: f64, bal: f64) -> f64 {
    if bank_rate > 0.0 && bank_rate >= min_rate * BANK_WITHDRAW_HYSTERESIS_MULT {
        return 0.0;
    }
    if bal <= BANK_RATE_WITHDRAW_DUST {
        return bal;
    }
    let share = if bank_rate <= 0.0 { BANK_RATE_WITHDRAW_ZERO_SHARE } else { BANK_RATE_WITHDRAW_SHARE };
    bal * share
}

/// One bank's slot in the day's deposit queue: its posted rate and how many
/// more deposits it can accept today.
struct DepositSlot {
    idx: usize,
    rate: f64,
    room: f64,
}

/// Sovereign bond principal held by each bank firm, keyed by firm id.
fn bonds_by_bank(nation: Option<&Nation>) -> BTreeMap<usize, f64> {
    let mut out = BTreeMap::new();
    if let Some(nation) = nation {
        for bond in &nation.bonds {
            if let Actor::Firm(id) = bond.holder {
                *out.entry(id).or_insert(0.0) += bond.principal.max(0.0);
            }
        }
    }
    out
}

/// Refreshes every pop's cached [`Pop::bank_deposits`] from the bank books
/// (zero when no bank holds a claim for it). The cache is read-only
/// bookkeeping for shopping's savings target. The coin itself stays inside the
/// bank firm.
fn refresh_pop_bank_deposits(pops: &mut [Pop], firms: &[Firm]) {
    let mut by_pop: BTreeMap<usize, f64> = BTreeMap::new();
    for firm in firms.iter().filter(|f| !f.is_dead() && f.is_bank()) {
        if let Some(bank) = firm_bank(firm) {
            for (actor, bal) in &bank.deposits {
                if let Actor::Pop(pid) = actor {
                    *by_pop.entry(*pid).or_insert(0.0) += bal.max(0.0);
                }
            }
        }
    }
    for pop in pops.iter_mut() {
        pop.set_bank_deposits(by_pop.get(&pop.id).copied().unwrap_or(0.0));
    }
}

/// Places up to `want` of `actor`'s spare coin in the highest-rate banks that
/// meet `min_rate` and still have deposit room, respecting each bank's
/// remaining room so one day's rush cannot overflow its cap.

/// # Player Avoids Bank
///
/// Whether automatic banking for the player should avoid the bank at
/// [bank_idx]: the actor is the player, manual mode is off, and the bank
/// is troubled.
fn player_avoids_bank(market: &Market, factuals: &Factuals, firms: &[Firm], actor: Actor, bank_idx: usize, coin: usize) -> bool {
    let policy = &market.player_banking;
    if policy.manual || !policy.is_player_actor(actor) {
        return false;
    }
    let Some(bank) = firm_bank(&firms[bank_idx]) else { return false };
    crate::game::player_banking::is_troubled_savings_bank(
        bank,
        firms[bank_idx].holding(coin),
        factuals.config.finance.troubled_arrears_ratio,
    )
}

fn deposit_spare(
    actor: Actor,
    mut want: f64,
    min_rate: f64,
    slots: &mut [DepositSlot],
    coin: usize,
    rep_weight: f64,
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    index: &ActorIndex,
) {
    let mut order: Vec<usize> = (0..slots.len()).collect();
    let preferred = market.player_banking.preferred_bank;
    let player_actor = market.player_banking.is_player_actor(actor);
    order.sort_by(|&a, &b| {
        if player_actor {
            let pref_a = preferred == Some(firms[slots[a].idx].id);
            let pref_b = preferred == Some(firms[slots[b].idx].id);
            if pref_a != pref_b {
                return pref_b.cmp(&pref_a);
            }
        }
        let aff_a = market.relations.affinity(actor, Actor::Firm(firms[slots[a].idx].id));
        let aff_b = market.relations.affinity(actor, Actor::Firm(firms[slots[b].idx].id));
        let eff_a = slots[a].rate * (1.0 + aff_a * rep_weight).clamp(0.5, 1.5);
        let eff_b = slots[b].rate * (1.0 + aff_b * rep_weight).clamp(0.5, 1.5);
        eff_b
            .total_cmp(&eff_a)
            .then_with(|| firms[slots[a].idx].id.cmp(&firms[slots[b].idx].id))
    });
    for slot_pos in order {
        let slot = &mut slots[slot_pos];
        if want <= BANK_MIN_AMOUNT {
            break;
        }
        if slot.rate < min_rate || slot.room <= BANK_MIN_AMOUNT {
            continue;
        }
        if player_avoids_bank(market, factuals, firms, actor, slot.idx, coin) {
            continue;
        }
        let offer = want.min(slot.room);
        let actual = transfer_to_bank(slot.idx, actor, coin, offer, pops, firms, &index);
        if actual > 0.0 {
            if let Some(bank) = firm_bank_mut(&mut firms[slot.idx]) {
                *bank.deposits.entry(actor).or_insert(0.0) += actual;
                bank.stats.deposits_received += actual;
            }
            let bank_actor = Actor::Firm(firms[slot.idx].id);
            let dep_scale = crate::game::relations::actor_scale_from_slices(actor, coin, market, pops, firms, actual);
            let rel = crate::game::relations::relative_size(actual, dep_scale);
            market.relations.add_mutual_relation(actor, bank_actor, 0.02 * rel);
            market.relations.add_local_reputation(bank_actor, 0.008 * rel);
            slot.room = (slot.room - actual).max(0.0);
        }
        if actual + BANK_MIN_AMOUNT < offer {
            // The actor could not cover the offer: nothing more to place.
            break;
        }
        want -= actual;
    }
}

/// Share of its spare coin an actor of `aggression` puts toward early loan
/// repayment: 75% for the most conservative (-1), 25% for a neutral actor, and
/// none from aggression 0.5 up.
pub fn early_paydown_share(aggression: f64) -> f64 {
    let aggression = if aggression.is_finite() { aggression.clamp(-1.0, 1.0) } else { 0.0 };
    ((BANK_EARLY_PAYDOWN_ZERO_AGGRESSION - aggression) / BANK_EARLY_PAYDOWN_SPAN).clamp(0.0, 1.0) * BANK_EARLY_PAYDOWN_MAX_SHARE
}

/// Lets borrowers with spare coin repay loan principal early, dearest loan
/// first, before the day's deposits so spare coin is not put at a lower deposit
/// rate while a dearer loan is owed.
///
/// A pop's spare coin is its holding above
/// `BANK_POP_DEPOSIT_BUFFER_DAYS` of basic needs, and a firm's is its holding
/// above 1.5 x reserve target + line fund + plan fund + module reserve (the
/// same buffers deposits keep). The actor spends [`early_paydown_share`] of
/// it, spread over its loans in every live bank by highest `rate` first (a
/// tie goes to the lower bank firm id, then the older loan). The coin moves
/// borrower -> bank and a loan paid in full leaves the book.
fn early_paydown(
    market: &Market,
    factuals: &Factuals,
    coin: usize,
    bank_indices: &[usize],
    pops: &mut [Pop],
    firms: &mut [Firm],
    index: &ActorIndex,
) {
    // Each borrower's loans as (rate, bank firm id, bank index, loan index).
    let mut owed: BTreeMap<Actor, Vec<(f64, usize, usize, usize)>> = BTreeMap::new();
    for &bank_idx in bank_indices {
        let bank_id = firms[bank_idx].id;
        if let Some(bank) = firm_bank(&firms[bank_idx]) {
            for (loan_idx, loan) in bank.loans.iter().enumerate() {
                if loan.principal > BANK_MIN_AMOUNT {
                    owed.entry(loan.borrower).or_default().push((loan.rate, bank_id, bank_idx, loan_idx));
                }
            }
        }
    }
    let mut touched: Vec<usize> = Vec::new();
    for (actor, mut loans) in owed {
        if market.player_banking.skips_automatic(actor) {
            continue;
        }
        let (spare, aggression) = match actor {
            Actor::Pop(pid) => match index.pop(pid).map(|at| &pops[at]) {
                Some(p) => (
                    (p.holding(coin) - p.day_savings(market) * BANK_POP_DEPOSIT_BUFFER_DAYS).max(0.0),
                    p.personality.aggression,
                ),
                None => continue,
            },
            Actor::Firm(fid) => match index.firm(fid).map(|at| &firms[at]).filter(|f| !f.is_bank()) {
                Some(f) => {
                    let keep = f.reserve_target * BANK_FIRM_DEPOSIT_BUFFER_MULT
                        + f.line_fund
                        + f.plan.fund
                        + f.econ_reserve_need(market, factuals);
                    ((f.holding(coin) - keep).max(0.0), f.personality.aggression)
                }
                None => continue,
            },
            _ => continue,
        };
        let mut budget = spare * early_paydown_share(aggression);
        if budget <= BANK_MIN_AMOUNT {
            continue;
        }
        loans.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.3.cmp(&b.3)));
        for (_, _, bank_idx, loan_idx) in loans {
            if budget <= BANK_MIN_AMOUNT {
                break;
            }
            let Some(principal) = firm_bank(&firms[bank_idx]).and_then(|b| b.loans.get(loan_idx)).map(|l| l.principal) else {
                continue;
            };
            let paid = repay_savings_loan(bank_idx, actor, coin, budget.min(principal), pops, firms, &index);
            if paid <= 0.0 {
                continue;
            }
            budget -= paid;
            let mut updated = None;
            if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
                if let Some(loan) = bank.loans.get_mut(loan_idx) {
                    loan.principal = (loan.principal - paid).max(0.0);
                    if loan.principal <= BANK_MIN_AMOUNT {
                        loan.arrears = 0;
                    }
                    if loan.transferred_fiduciary > 0.0 {
                        updated = Some(loan.clone());
                    }
                }
                bank.stats.loans_repaid += paid;
                bank.stats.early_repayments += paid;
            }
            if let Some(mut loan) = updated {
                retire_savings_fiduciary(bank_idx, coin, &mut loan, paid.min(principal), firms);
                if let Some(saved) = firm_bank_mut(&mut firms[bank_idx]).and_then(|b| b.loans.get_mut(loan_idx)) {
                    saved.transferred_fiduciary = loan.transferred_fiduciary;
                }
            }
            touched.push(bank_idx);
        }
    }
    touched.sort_unstable();
    touched.dedup();
    for bank_idx in touched {
        if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
            bank.loans.retain(|l| l.principal > BANK_MIN_AMOUNT);
        }
    }
}

/// Runs the daily banking phase across all live bank firms in `firms`, then
/// refreshes each pop's cached bank deposit balance. `nation` supplies the
/// sovereign bonds each bank holds (earning assets for deposit capacity).
pub fn run_bank_phase(
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    nation: Option<&Nation>,
) -> crate::game::ledger::FiduciaryFlows {
    bank_day(market, factuals, pops, firms, nation);
    let mut fid_flows = super::checking_phase::run_checking_phase_with_nation(market, factuals, pops, firms, nation);
    for firm in firms.iter_mut() {
        if let Some(bank) = firm.bank_mut() {
            fid_flows.retired_by_repayment += std::mem::take(&mut bank.fiduciary_unbooked);
        }
    }
    refresh_pop_bank_deposits(pops, firms);
    fid_flows
}

/// The banking day itself.
///
/// Order:
/// 1. Withdrawals (queued first, then new, including rate-triggered full
///    withdrawals; pro-rated if bank cash is short).
/// 2. Deposits (spare coin from pops and non-bank firms, into banks that meet
///    the actor's minimum rate and have deposit room).
/// 3. Loan repayments and defaults.
/// 4. New loans (firms and pops).
/// 5. Deposit interest (paid in cash above required reserves, or capitalized).
/// 6. Rate adjustment and streak updates.
fn bank_day(
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    nation: Option<&Nation>,
) {
    let Some(coin) = market.principal() else {
        return;
    };

    let mut bank_indices: Vec<usize> = firms
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.is_dead() && f.id != FOREIGN_TRADER_ID && f.is_bank()
            && !f.bank().is_some_and(|b| b.is_closed()))
        .map(|(idx, _)| idx)
        .collect();
    if bank_indices.is_empty() {
        return;
    }
    // Positions of pops and live firms, so transfers look actors up by id.
    let index = ActorIndex::build(pops, firms);
    bank_indices.sort_by_key(|&idx| firms[idx].id);

    // Reset daily net at the start of each bank's day, then settle overhead:
    // the coin paid for clerical work in the market phase comes off
    // the day's net, the bank uses what it holds, and the share of its need
    // that it met sets how much of its capacity it runs at today.
    let clerical = clerical_good(factuals);
    for &idx in &bank_indices {
        let Some((paid, clerical_need)) = firm_bank_mut(&mut firms[idx]).map(|bank| {
            bank.day_net = 0.0;
            (std::mem::take(&mut bank.overhead_paid_today), bank.overhead_need())
        }) else {
            continue;
        };
        // All the clerical work on hand goes to the bank's backlog credit, and the
        // day's need is paid from it, so a part-used unit is not wasted.
        let credit = firm_bank(&firms[idx]).map_or(0.0, |b| b.clerical_credit);
        let on_hand = clerical.map_or(0.0, |g| firms[idx].release_good(g, f64::MAX));
        let available = credit + on_hand;
        let clerical_used = if clerical.is_some() {
            // One claimant today, so the shared allocator gives the bank the
            // smaller of the available clerical work and its need, as before.
            super::finance_labor::allocate_finance_labor(available, &[clerical_need]).0[0]
        } else {
            0.0
        };
        let met = if clerical.is_some() && clerical_need > 0.0 { (clerical_used / clerical_need).min(1.0) } else { 1.0 };
        if let Some(bank) = firm_bank_mut(&mut firms[idx]) {
            bank.day_net -= paid;
            bank.clerical_credit = (available - clerical_used).max(0.0);
            bank.fulfillment = met.clamp(BANK_MIN_OVERHEAD_CAPACITY, 1.0);
            bank.stats.overhead_spent += paid;
            bank.stats.clerical_consumed += clerical_used;
            bank.stats.fulfillment_sum += bank.fulfillment;
            bank.stats.fulfillment_days += 1;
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
        let bank_rate = firm_bank(&firms[bank_idx]).map(|b| b.deposit_rate).unwrap_or(0.0);

        let mut new_requests: Vec<(Actor, f64)> = Vec::new();
        for (actor, bal) in depositors {
            if bal <= BANK_MIN_AMOUNT {
                continue;
            }
            if market.player_banking.skips_automatic(actor) {
                continue;
            }
            let short = match actor {
                Actor::Pop(pid) => index
                    .pop(pid)
                    .map(|at| &pops[at])
                    .map(|p| {
                        let need = p.day_savings(market) * BANK_POP_WITHDRAW_DAYS;
                        let shortfall = (need - p.holding(coin)).max(0.0);
                        shortfall.max(rate_withdrawal(bank_rate, pop_min_deposit_rate(p), bal))
                    })
                    .unwrap_or(0.0),
                Actor::Firm(fid) if fid != bank_id => index
                    .firm(fid)
                    .map(|at| &firms[at])
                    .map(|f| {
                        let need = f.reserve_target + f.line_fund + f.plan.fund + f.day_cost().unwrap_or(0.0);
                        let shortfall = (need - f.holding(coin)).max(0.0);
                        shortfall.max(rate_withdrawal(bank_rate, firm_min_deposit_rate(f), bal))
                    })
                    .unwrap_or(0.0),
                _ => 0.0,
            };
            let mut short = short;
            // Automatic banking moves the player's deposits out of a troubled bank.
            if player_avoids_bank(market, factuals, firms, actor, bank_idx, coin) {
                short = bal;
            }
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
            let actual = transfer_from_bank(bank_idx, actor, coin, pay, pops, firms, &index);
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
    // 1b. Early paydown (spare coin of borrowers, before it is deposited)
    // -----------------------------------------------------------------------
    early_paydown(market, factuals, coin, &bank_indices, pops, firms, &index);

    // -----------------------------------------------------------------------
    // 2. Deposits (spare coin from pops and non-bank firms)
    // -----------------------------------------------------------------------
    // Healthy banks (no queued withdrawals), highest deposit rate first. Each
    // accepts deposits only up to its remaining deposit room, and an actor only
    // deposits where the rate meets its own minimum.
    let bonds = bonds_by_bank(nation);
    let mut slots: Vec<DepositSlot> = bank_indices
        .iter()
        .copied()
        .filter_map(|idx| {
            let cash = firms[idx].holding(coin);
            let held = bonds.get(&firms[idx].id).copied().unwrap_or(0.0);
            let bank = firm_bank(&firms[idx])?;
            (bank.enabled && bank.total_pending_withdrawals() <= BANK_MIN_AMOUNT).then(|| DepositSlot {
                idx,
                rate: bank.deposit_rate,
                room: bank.deposit_room(cash, held),
            })
        })
        .collect();
    slots.sort_by(|a, b| b.rate.total_cmp(&a.rate).then_with(|| firms[a.idx].id.cmp(&firms[b.idx].id)));

    if slots.iter().any(|slot| slot.room > BANK_MIN_AMOUNT) {
        // Pop deposits (sorted by pop id).
        let mut pop_deposits: Vec<(usize, f64, f64)> = pops
            .iter()
            .filter_map(|p| {
                let keep = p.day_savings(market) * BANK_POP_DEPOSIT_BUFFER_DAYS;
                let spare = (p.holding(coin) - keep).max(0.0);
                let dep = spare * 0.5;
                (dep > BANK_MIN_AMOUNT).then_some((p.id, dep, pop_min_deposit_rate(p)))
            })
            .collect();
        pop_deposits.sort_by_key(|(id, _, _)| *id);
        let rep_weight = factuals.config.relations.bank_depositor_rep_weight;
        for (pid, dep, min_rate) in pop_deposits {
            if market.player_banking.skips_automatic(Actor::Pop(pid)) {
                continue;
            }
            deposit_spare(Actor::Pop(pid), dep, min_rate, &mut slots, coin, rep_weight, market, factuals, pops, firms, &index);
        }

        // Non-bank firm deposits (sorted by firm id).
        let mut firm_deposits: Vec<(usize, f64, f64)> = firms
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
                (dep > BANK_MIN_AMOUNT).then_some((f.id, dep, firm_min_deposit_rate(f)))
            })
            .collect();
        firm_deposits.sort_by_key(|(id, _, _)| *id);
        for (fid, dep, min_rate) in firm_deposits {
            if market.player_banking.skips_automatic(Actor::Firm(fid)) {
                continue;
            }
            deposit_spare(Actor::Firm(fid), dep, min_rate, &mut slots, coin, rep_weight, market, factuals, pops, firms, &index);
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
            let paid = repay_savings_loan(bank_idx, loan.borrower, coin, total_due, pops, firms, &index);
            let int_paid = paid.min(interest_due);
            let prin_paid = (paid - int_paid).max(0.0).min(loan.principal);
            loan.principal = (loan.principal - prin_paid).max(0.0);
            retire_savings_fiduciary(bank_idx, coin, &mut loan, prin_paid, firms);
            interest_earned += int_paid;
            principal_repaid += prin_paid;

            let bank_actor = Actor::Firm(firms[bank_idx].id);
            if paid + BANK_MIN_AMOUNT < total_due {
                loan.arrears = loan.arrears.saturating_add(1);
            } else {
                loan.arrears = 0;
                if paid > BANK_MIN_AMOUNT {
                    market.relations.add_mutual_relation(bank_actor, loan.borrower, 0.012);
                    market.relations.add_local_reputation(loan.borrower, 0.005);
                }
            }

            if loan.principal <= BANK_MIN_AMOUNT {
                // Loan fully repaid.
                market.relations.add_mutual_relation(bank_actor, loan.borrower, 0.03);
                market.relations.add_local_reputation(loan.borrower, 0.015);
                continue;
            }
            if loan.arrears >= LOAN_DEFAULT_DAYS {
                // Write off defaulted loan as bank loss (no coin created or destroyed).
                defaults += loan.principal;
                let rel_cfg = &factuals.config.relations;
                market.relations.add_relation(bank_actor, loan.borrower, rel_cfg.bank_default_relation_hit);
                market.relations.add_local_reputation(loan.borrower, rel_cfg.bank_default_reputation_hit);
                if let Actor::Firm(bfid) = loan.borrower {
                    if firms.iter().any(|f| f.id == bfid && f.is_border_merchant()) {
                        market.relations.add_foreign_reputation(loan.borrower, rel_cfg.bank_default_reputation_hit * 0.75);
                    }
                }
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
            // Investment loans have their own cap and do not use up the
            // working-capital room.
            for loan in bank.loans.iter().filter(|l| l.kind == LoanKind::WorkingCapital) {
                *existing_debt.entry(loan.borrower).or_insert(0.0) += loan.principal;
            }
        }
    }

    // Rank banks cheapest loan rate first (enabled banks only).
    let mut lending_banks: Vec<usize> = bank_indices
        .iter()
        .copied()
        .filter(|&idx| firm_bank(&firms[idx]).is_some_and(|b| b.enabled))
        .collect();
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
        if market.player_banking.skips_automatic(Actor::Firm(fid)) {
            continue;
        }
        for &bank_idx in &lending_banks {
            if player_avoids_bank(market, factuals, firms, Actor::Firm(fid), bank_idx, coin) {
                continue;
            }
            if want < 1.0 {
                break;
            }
            let cash = firms[bank_idx].holding(coin);
            let rel_cfg = &factuals.config.relations;
            let credit = market.relations.affinity(Actor::Firm(firms[bank_idx].id), Actor::Firm(fid));
            if credit < rel_cfg.bank_min_credit_score {
                continue;
            }
            let Some((lendable, base_rate)) = firm_bank(&firms[bank_idx]).map(|b| (b.lendable_cash(cash) * b.fulfillment, b.loan_rate)) else {
                continue;
            };
            if lendable < 1.0 {
                continue;
            }
            let rate = (base_rate * (1.0 - credit * rel_cfg.bank_rate_spread_scale).clamp(0.75, 1.50)).max(0.0001);
            let single_cap = (lendable * LOAN_MAX_SINGLE_SHARE).max(1.0).min(lendable);
            let grant = want.min(single_cap);
            let actual = transfer_from_bank(bank_idx, Actor::Firm(fid), coin, grant, pops, firms, &index);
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
        if market.player_banking.skips_automatic(Actor::Pop(pid)) {
            continue;
        }
        for &bank_idx in &lending_banks {
            if player_avoids_bank(market, factuals, firms, Actor::Pop(pid), bank_idx, coin) {
                continue;
            }
            if want < 0.5 {
                break;
            }
            let cash = firms[bank_idx].holding(coin);
            let rel_cfg = &factuals.config.relations;
            let credit = market.relations.affinity(Actor::Firm(firms[bank_idx].id), Actor::Pop(pid));
            if credit < rel_cfg.bank_min_credit_score {
                continue;
            }
            let Some((lendable, base_rate)) = firm_bank(&firms[bank_idx]).map(|b| (b.lendable_cash(cash) * b.fulfillment, b.loan_rate)) else {
                continue;
            };
            if lendable < 0.5 {
                continue;
            }
            let rate = (base_rate * (1.0 - credit * rel_cfg.bank_rate_spread_scale).clamp(0.75, 1.50)).max(0.0001);
            let single_cap = (lendable * LOAN_MAX_SINGLE_SHARE).max(0.5).min(lendable);
            let grant = want.min(single_cap);
            let actual = transfer_from_bank(bank_idx, Actor::Pop(pid), coin, grant, pops, firms, &index);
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
                let actual = transfer_from_bank(bank_idx, actor, coin, interest, pops, firms, &index);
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
            // Cash-tight: do not capitalize interest into the deposit book.
            // Capitalizing grew claims the bank could not pay and compounded them.
            let _ = depositors;
        }
    }

    // Checking banks run right after bank_day in run_bank_phase.

    // -----------------------------------------------------------------------
    // 6. Rate adjustment and streak updates
    // -----------------------------------------------------------------------
    for &bank_idx in &bank_indices {
        let cash = firms[bank_idx].holding(coin);
        let held = bonds.get(&firms[bank_idx].id).copied().unwrap_or(0.0);
        let controlled = firms[bank_idx].controlled;
        if let Some(bank) = firm_bank_mut(&mut firms[bank_idx]) {
            if !controlled || bank.rates_auto {
                bank.adjust_rates(cash, held);
            }
            bank.update_streaks(cash);
        }
    }
}
