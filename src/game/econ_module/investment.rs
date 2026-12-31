//! Investment borrowing: a firm borrows from a bank to fund a planned
//! expansion (a new production line) instead of only to cover a shortfall.
//!
//! # How it works
//!
//! A firm's expansion is a new line added in
//! [`crate::playstate::PlayState::add_firm_lines`]. A line is paid from the
//! firm's free profit surplus, or by its owner paying coin into
//! [`Firm::line_fund`]. When neither covers the line's startup cost, a firm
//! that made a profit today may borrow the gap from a bank:
//!
//! - **Gap.** `need = cost - max(self-funded spare, 0)`, at least
//!   [`LOAN_INVESTMENT_MIN_AMOUNT`]. A firm below its reserve target borrows
//!   nothing, and a firm with no smoothed profit borrows nothing.
//! - **Return gate.** The line's expected profit a day (its margin at the
//!   founding run target) must cover the loan's level daily payment (the same
//!   amortization as every loan, over [`LOAN_INVESTMENT_TERM_DAYS`]) times a
//!   safety margin, see [`investment_safety_margin`]. A dearer loan rate
//!   raises the payment and so closes the gate.
//! - **Personality.** The safety margin is `1.5 - 0.5 x aggression`: 1.0 for the
//!   most aggressive firm (it borrows on a thin margin), 1.5 for a neutral one,
//!   2.0 for the most passive. A firm at or under
//!   [`LOAN_INVESTMENT_MIN_AGGRESSION`] never borrows to invest.
//! - **Leverage cap.** Investment debt across all banks, with the new loan, is
//!   at most [`LOAN_INVESTMENT_MAX_LEVERAGE`] x `max(day cost, 5)`. It is kept
//!   apart from working-capital debt, which keeps its own 3 x cap.
//! - **Bank.** Banks are tried cheapest `loan_rate` first. One lends only the
//!   whole gap: at most [`LOAN_MAX_SINGLE_SHARE`] of its lendable cash (times
//!   its overhead fulfillment), the same as any loan.
//! - **Funding.** Real coin moves bank -> firm, and the same amount is added to
//!   [`Firm::line_fund`], the earmark that keeps it out of `pay_owners`, deposits
//!   and withdrawals, so the new line can spend it. `line_fund` is a claim on the
//!   firm's coin, not a second pile of coin, so nothing is counted twice.
//! - **Boost.** A firm that could grow into unmet demand of at least 1.5 runs
//!   may open the line at 1.5x to 2.0x its usual target (see [`line_boost`]),
//!   borrowing the larger cost beyond its own funding, on the same return gate
//!   with the boosted margin. If that loan is refused it opens the usual 1x line.
//! - **Repayment.** The loan is a [`Loan`] of kind [`LoanKind::Investment`]: a
//!   60-day level-payment amortization collected by the normal bank day, with
//!   the same arrears and write-off rules as any loan. It is counted in
//!   [`crate::game::econ_module::BankStats::investment_loans_originated`].
//!
//! Pops founding a firm do not borrow: the founder is drawn by spare coin and
//! the firm is not yet a borrower with its own profit, so a loan would have to
//! rest on the founder's wages and dividends, which is the consumption-credit
//! default risk this is meant to move away from.

use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::firm::Firm;
use crate::game::trade::FOREIGN_TRADER_ID;

use super::bank::{Loan, LoanKind};
use super::constants::{
    LOAN_LINE_BOOST_MAX, LOAN_LINE_BOOST_MIN, BANK_MIN_AMOUNT, LOAN_INVESTMENT_MAX_LEVERAGE, LOAN_INVESTMENT_MIN_AGGRESSION, LOAN_INVESTMENT_MIN_AMOUNT,
    LOAN_INVESTMENT_SAFETY_AGGRESSION_SLOPE, LOAN_INVESTMENT_SAFETY_NEUTRAL, LOAN_INVESTMENT_TERM_DAYS, LOAN_MAX_SINGLE_SHARE,
};

/// A bank's offer to fund an investment, from [`investment_offer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InvestmentOffer {
    /// Id of the lending bank firm.
    pub bank: usize,
    /// Daily rate the loan is written at.
    pub rate: f64,
    /// Principal lent: the whole funding gap.
    pub amount: f64,
    /// Amortization term in days.
    pub term_days: u32,
}

/// How many times its loan payment an expansion's expected daily profit must
/// be before a firm of `aggression` (-1..=1) borrows for it.
pub fn investment_safety_margin(aggression: f64) -> f64 {
    LOAN_INVESTMENT_SAFETY_NEUTRAL - LOAN_INVESTMENT_SAFETY_AGGRESSION_SLOPE * aggression.clamp(-1.0, 1.0)
}

/// The multiple of the usual starting target a firm opens a bank-funded line
/// at, or `None` for the usual 1x line.
///
/// `demand_runs` is the line's unmet demand over one run's output. It must be
/// at least [`LOAN_LINE_BOOST_MIN`] (the line is leaned into growth only when
/// demand supports it), and the boost never passes it or
/// [`LOAN_LINE_BOOST_MAX`]. A firm of `aggression` at or under
/// [`LOAN_INVESTMENT_MIN_AGGRESSION`] never boosts. The aim is
/// `1.5 + 0.5 x aggression` for aggression above 0, so a neutral or passive
/// firm aims at 1.5 and the most aggressive at 2.0.
pub fn line_boost(aggression: f64, demand_runs: f64) -> Option<f64> {
    if !(aggression.is_finite() && demand_runs.is_finite()) || aggression <= LOAN_INVESTMENT_MIN_AGGRESSION {
        return None;
    }
    if demand_runs + 1e-9 < LOAN_LINE_BOOST_MIN {
        return None;
    }
    let aim = LOAN_LINE_BOOST_MIN + (LOAN_LINE_BOOST_MAX - LOAN_LINE_BOOST_MIN) * aggression.clamp(0.0, 1.0);
    let boost = aim.min(demand_runs.min(LOAN_LINE_BOOST_MAX));
    (boost + 1e-9 >= LOAN_LINE_BOOST_MIN).then_some(boost)
}

/// Books that a loan from `bank` funded a line opened at `boost` x the usual
/// target, in [`crate::game::econ_module::BankStats`].
pub fn note_boosted_line(firms: &mut HashMap<usize, Firm>, bank: usize, boost: f64) {
    if let Some(b) = firms.get_mut(&bank).and_then(|f| f.bank_mut()) {
        b.stats.boosted_lines += 1;
        b.stats.boost_sum += boost;
    }
}

/// Most investment principal a firm with a daily running cost of `day_cost`
/// may owe across all banks.
pub fn investment_debt_cap(day_cost: f64) -> f64 {
    day_cost.max(5.0) * LOAN_INVESTMENT_MAX_LEVERAGE
}

/// Whether an expansion earning `margin` a day is worth a loan of `amount` at
/// `rate` over `term_days` to a firm of `aggression`: the margin must cover the
/// level daily payment times the firm's safety margin.
pub fn investment_pays(margin: f64, amount: f64, rate: f64, term_days: u32, aggression: f64) -> bool {
    if !(margin.is_finite() && amount.is_finite() && rate.is_finite()) || margin <= 0.0 {
        return false;
    }
    margin + 1e-12 >= Loan::amortized_payment(amount, rate, term_days) * investment_safety_margin(aggression)
}

/// Investment principal `borrower` still owes across the live banks in `firms`.
pub fn investment_debt(firms: &HashMap<usize, Firm>, borrower: usize) -> f64 {
    firms
        .values()
        .filter(|f| !f.is_dead())
        .filter_map(|f| f.bank())
        .flat_map(|b| b.loans.iter())
        .filter(|l| l.kind == LoanKind::Investment && l.borrower == Actor::Firm(borrower))
        .map(|l| l.principal)
        .sum()
}

/// A bank's offer to fund an expansion of `borrower` that costs `cost` and
/// earns `margin` a day, when the firm's own spare is `self_funded`; `None`
/// when the firm is not eligible, the return gate or leverage cap says no, or
/// no bank can lend the whole gap. `coin` is the principal currency. See the
/// module docs for the rules.
pub fn investment_offer(
    firms: &HashMap<usize, Firm>, borrower: &Firm, coin: usize, cost: f64, self_funded: f64, margin: f64,
) -> Option<InvestmentOffer> {
    if borrower.is_dead() || borrower.is_bank() || borrower.id == FOREIGN_TRADER_ID {
        return None;
    }
    let aggression = borrower.personality.aggression;
    if aggression <= LOAN_INVESTMENT_MIN_AGGRESSION || borrower.profit_surplus() <= 0.0 {
        return None;
    }
    let need = cost - self_funded.max(0.0);
    if !need.is_finite() || need < LOAN_INVESTMENT_MIN_AMOUNT {
        return None;
    }
    let cap = investment_debt_cap(borrower.day_cost().unwrap_or(0.0));
    if investment_debt(firms, borrower.id) + need > cap + 1e-9 {
        return None;
    }
    let mut banks: Vec<(&Firm, f64)> = firms
        .values()
        .filter(|f| !f.is_dead() && f.id != FOREIGN_TRADER_ID && f.id != borrower.id)
        .filter_map(|f| f.bank().map(|b| (f, b.loan_rate)))
        .collect();
    banks.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.id.cmp(&b.0.id)));
    for (host, rate) in banks {
        let Some(bank) = host.bank() else { continue };
        let lendable = bank.lendable_cash(host.holding(coin)) * bank.fulfillment;
        if need > lendable * LOAN_MAX_SINGLE_SHARE + 1e-9 {
            continue;
        }
        if !investment_pays(margin, need, rate, LOAN_INVESTMENT_TERM_DAYS, aggression) {
            continue;
        }
        return Some(InvestmentOffer { bank: host.id, rate, amount: need, term_days: LOAN_INVESTMENT_TERM_DAYS });
    }
    None
}

/// Carries out `offer` for `borrower`: coin moves from the bank firm to the
/// borrower, the same amount goes into the borrower's [`Firm::line_fund`], and
/// the bank books an investment [`Loan`]. Returns the coin lent, 0 when the
/// bank or borrower is gone or the bank cannot pay (nothing moves then).
pub fn grant_investment_loan(firms: &mut HashMap<usize, Firm>, borrower: usize, coin: usize, offer: InvestmentOffer) -> f64 {
    if offer.amount <= BANK_MIN_AMOUNT || !firms.get(&borrower).is_some_and(|f| !f.is_dead()) {
        return 0.0;
    }
    let Some(host) = firms.get_mut(&offer.bank).filter(|f| f.is_bank() && !f.is_dead()) else {
        return 0.0;
    };
    let paid = host.release_good(coin, offer.amount);
    if paid <= BANK_MIN_AMOUNT {
        host.receive_good(coin, paid);
        return 0.0;
    }
    if let Some(bank) = host.bank_mut() {
        bank.loans.push(Loan::investment(Actor::Firm(borrower), paid, offer.rate, offer.term_days));
        bank.stats.loans_originated += paid;
        bank.stats.investment_loans_originated += paid;
        bank.stats.investment_loan_count += 1;
    }
    if let Some(firm) = firms.get_mut(&borrower) {
        firm.receive_good(coin, paid);
        firm.line_fund += paid;
    }
    paid
}
