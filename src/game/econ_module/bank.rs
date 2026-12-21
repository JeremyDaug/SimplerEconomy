//! Basic banking economic module: deposits, fractional-reserve lending,
//! rate adjustment, and sovereign bond pricing.

use std::collections::{BTreeMap, HashMap};

use crate::game::actor::Actor;
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::pop::Pop;

use super::constants::{
    BANK_ACTOR_MIN_RATE_FLOOR, BANK_ARREARS_RATE_SHARE, BANK_BOND_RATE_DISCOUNT, BANK_DEFAULT_RESERVE_RATIO,
    BANK_DEPOSIT_FULL_SHARE, BANK_DEPOSIT_WANT_SHARE, BANK_FIRM_AGGRESSIVE_MIN_RATE,
    BANK_FIRM_PASSIVE_MIN_RATE, BANK_INTEREST_COVER, BANK_POP_MAX_MIN_RATE,
    BANK_POP_NEUTRAL_MIN_RATE, BANK_SEED_DEPOSIT_MIN, BANK_SEED_DEPOSIT_MULT,
    BANK_TARGET_UTILIZATION, BANK_IDLE_CLOSE_DAYS,
    BANK_INITIAL_DEPOSIT_RATE, BANK_INITIAL_LOAN_RATE, BANK_LIQUIDITY_BUFFER,
    BANK_LOSS_CLOSE_DAYS, BANK_MAX_DEPOSIT_RATE, BANK_MAX_LOAN_RATE, BANK_MIN_AMOUNT,
    BANK_MIN_CAPITAL_DAYS, BANK_MIN_DEPOSIT_RATE, BANK_MIN_LOAN_RATE, BANK_MIN_SPREAD,
    BANK_POP_DEPOSIT_BUFFER_DAYS, BANK_RATE_STEP, BANK_RESERVE_BUFFER, BANK_VIABLE_CAPITAL,
    MAX_BANKS,
};
use super::domestic_merchant::FoundingTerms;

/// One active loan on a bank's books.
#[derive(Debug, Clone, PartialEq)]
pub struct Loan {
    /// Actor who owes this loan.
    pub borrower: Actor,
    /// Remaining unpaid principal.
    pub principal: f64,
    /// Daily interest rate on remaining principal.
    pub rate: f64,
    /// Original scheduled term in days.
    pub term_days: u32,
    /// Days elapsed since origination.
    pub age: u32,
    /// Consecutive days with a payment shortfall.
    pub arrears: u32,
    /// Scheduled daily amortized payment (principal + interest).
    pub daily_payment: f64,
}

impl Loan {
    /// Creates a new amortized loan with level daily payments.
    pub fn new(borrower: Actor, principal: f64, rate: f64, term_days: u32) -> Self {
        let term = term_days.max(1);
        let daily_payment = Self::amortized_payment(principal, rate, term);
        Self {
            borrower,
            principal: principal.max(0.0),
            rate: rate.max(0.0),
            term_days: term,
            age: 0,
            arrears: 0,
            daily_payment,
        }
    }

    /// Standard level-payment amortization formula: `P * r / (1 - (1 + r)^(-n))`.
    pub fn amortized_payment(principal: f64, rate: f64, term_days: u32) -> f64 {
        let p = principal.max(0.0);
        let n = term_days.max(1) as f64;
        if p <= 0.0 {
            return 0.0;
        }
        if rate <= 1e-12 {
            return p / n;
        }
        let denom = 1.0 - (1.0 + rate).powf(-n);
        if denom <= 1e-12 {
            p / n
        } else {
            p * rate / denom
        }
    }
}

/// Cumulative lifetime statistics for a [`Bank`] module.
#[derive(Debug, Clone, Default)]
pub struct BankStats {
    /// Total interest collected from private borrowers.
    pub interest_earned: f64,
    /// Total interest paid or capitalized to depositors.
    pub interest_paid: f64,
    /// Total coupon interest earned on sovereign bonds.
    pub bond_interest_earned: f64,
    /// Total principal of loans originated.
    pub loans_originated: f64,
    /// Total loan principal repaid by borrowers.
    pub loans_repaid: f64,
    /// Total loan principal written off due to defaults or borrower death.
    pub loan_defaults: f64,
    /// Total sovereign bond principal written off due to nation default.
    pub bond_defaults: f64,
    /// Total deposits received.
    pub deposits_received: f64,
    /// Total deposit withdrawals paid out.
    pub withdrawals_paid: f64,
}

/// Basic banking economic module hosted on a [`Firm`].
///
/// Depositor coin sits physically inside the host firm's property (no
/// sub-wallets), while `deposits`, `loans`, and `pending_withdrawals` track
/// each counterparty's book claim.
#[derive(Debug, Clone)]
pub struct Bank {
    /// Depositor claims by actor (deterministic order).
    pub deposits: BTreeMap<Actor, f64>,
    /// Active private loans to firms and pops.
    pub loans: Vec<Loan>,
    /// Daily interest rate paid on deposits.
    pub deposit_rate: f64,
    /// Daily interest rate charged on private loans.
    pub loan_rate: f64,
    /// Fraction of total deposits held back as cash reserves.
    pub reserve_ratio: f64,
    /// Queued unpaid withdrawal requests under a liquidity squeeze / bank run.
    pub pending_withdrawals: BTreeMap<Actor, f64>,
    /// Realized net profit on the last settled day (interest earned - paid - defaults).
    pub day_net: f64,
    /// Exponential moving average of daily net profit.
    pub ema_profit: f64,
    /// Consecutive days with no deposits and no loans.
    pub idle_days: u32,
    /// Consecutive days with negative `day_net`.
    pub loss_days: u32,
    /// Consecutive days with own equity below [`BANK_VIABLE_CAPITAL`].
    pub low_capital_days: u32,
    /// Lifetime telemetry.
    pub stats: BankStats,
}

impl Default for Bank {
    fn default() -> Self {
        Self::new()
    }
}

impl Bank {
    /// Creates a new bank with default rates and fractional reserve ratio.
    pub fn new() -> Self {
        Self {
            deposits: BTreeMap::new(),
            loans: Vec::new(),
            deposit_rate: BANK_INITIAL_DEPOSIT_RATE,
            loan_rate: BANK_INITIAL_LOAN_RATE,
            reserve_ratio: BANK_DEFAULT_RESERVE_RATIO,
            pending_withdrawals: BTreeMap::new(),
            day_net: 0.0,
            ema_profit: 0.0,
            idle_days: 0,
            loss_days: 0,
            low_capital_days: 0,
            stats: BankStats::default(),
        }
    }

    /// Total depositor claims on the bank's books.
    pub fn total_deposits(&self) -> f64 {
        self.deposits.values().copied().filter(|v| *v > 0.0).sum()
    }

    /// Total outstanding loan principal on the bank's books.
    pub fn total_loans(&self) -> f64 {
        self.loans.iter().map(|l| l.principal.max(0.0)).sum()
    }

    /// Share of outstanding loan principal that is behind on payments.
    pub fn arrears_share(&self) -> f64 {
        let total = self.total_loans();
        if total <= BANK_MIN_AMOUNT {
            return 0.0;
        }
        let late: f64 = self.loans.iter().filter(|l| l.arrears > 0).map(|l| l.principal.max(0.0)).sum();
        late / total
    }

    /// Total queued withdrawal requests waiting for liquidity.
    pub fn total_pending_withdrawals(&self) -> f64 {
        self.pending_withdrawals.values().copied().filter(|v| *v > 0.0).sum()
    }

    /// Cash reserves required against current deposits.
    pub fn required_reserves(&self) -> f64 {
        self.total_deposits() * self.reserve_ratio.clamp(0.0, 1.0)
    }

    /// Cash available for new loans or sovereign bond purchases, above
    /// required reserves, liquidity cushion, and queued withdrawals.
    pub fn lendable_cash(&self, cash: f64) -> f64 {
        let floor = self.total_deposits() * (self.reserve_ratio.clamp(0.0, 1.0) + BANK_LIQUIDITY_BUFFER)
            + self.total_pending_withdrawals();
        (cash.max(0.0) - floor).max(0.0)
    }

    /// Own equity: cash plus loans plus sovereign bonds minus deposit claims.
    pub fn equity(&self, cash: f64, bonds_held: f64) -> f64 {
        cash.max(0.0) + self.total_loans() + bonds_held.max(0.0) - self.total_deposits()
    }

    /// Largest total deposit book this bank will carry.
    ///
    /// A bank with few earning assets still takes a seed pool (twice its own
    /// equity, at least [`BANK_SEED_DEPOSIT_MIN`]) so it can start lending.
    /// Once operating, deposits are capped at `earning_assets /
    /// BANK_TARGET_UTILIZATION` and, at a positive deposit rate, at the amount
    /// whose interest the earning assets can cover.
    pub fn deposit_capacity(&self, cash: f64, bonds_held: f64) -> f64 {
        let seed = (self.equity(cash, bonds_held).max(0.0) * BANK_SEED_DEPOSIT_MULT)
            .max(BANK_SEED_DEPOSIT_MIN);
        let bonds = bonds_held.max(0.0);
        let loans = self.total_loans();
        let util_cap = (loans + bonds) / BANK_TARGET_UTILIZATION;
        let operating = if self.deposit_rate > 0.0 {
            let income = loans * self.loan_rate + bonds * self.bond_rate();
            util_cap.min(income * BANK_INTEREST_COVER / self.deposit_rate)
        } else {
            util_cap
        };
        operating.max(seed)
    }

    /// Deposits this bank can still accept today (zero when full).
    pub fn deposit_room(&self, cash: f64, bonds_held: f64) -> f64 {
        (self.deposit_capacity(cash, bonds_held) - self.total_deposits()).max(0.0)
    }

    /// Daily interest rate this bank requires to buy sovereign bonds.
    /// Priced below private loans (lower risk) while preserving a positive spread
    /// over `deposit_rate`.
    pub fn bond_rate(&self) -> f64 {
        (self.loan_rate * BANK_BOND_RATE_DISCOUNT)
            .max(self.deposit_rate + BANK_MIN_SPREAD * 0.5)
            .clamp(BANK_MIN_LOAN_RATE * 0.5, BANK_MAX_LOAN_RATE)
    }

    /// Coin the host firm must hold back from `Market::pay_owners` so
    /// depositor funds are never paid out as shareholder dividends.
    pub fn reserve_need(&self, cash: f64) -> f64 {
        if !cash.is_finite() || cash <= 0.0 {
            return 0.0;
        }
        let dep_shield = self.total_deposits() * (1.0 + BANK_RESERVE_BUFFER);
        let floor = dep_shield.max(BANK_VIABLE_CAPITAL);
        floor.min(cash)
    }

    /// Whether this bank still has unsettled deposits or loans on its books.
    pub fn has_unsettled_obligations(&self) -> bool {
        self.total_deposits() >= BANK_MIN_AMOUNT || !self.loans.is_empty()
    }

    /// Whether this bank should close down.
    pub fn should_close(&self) -> bool {
        let idle = self.idle_days >= BANK_IDLE_CLOSE_DAYS && !self.has_unsettled_obligations();
        let losing = self.loss_days >= BANK_LOSS_CLOSE_DAYS;
        let undercap = self.low_capital_days >= BANK_MIN_CAPITAL_DAYS;
        idle || losing || undercap
    }

    /// Books coupon interest received from a sovereign bond.
    pub fn record_bond_interest(&mut self, interest: f64) {
        if interest > 0.0 && interest.is_finite() {
            self.stats.bond_interest_earned += interest;
            self.day_net += interest;
        }
    }

    /// Books principal written off when a nation completes a sovereign default.
    pub fn record_bond_default(&mut self, principal: f64) {
        if principal > 0.0 && principal.is_finite() {
            self.stats.bond_defaults += principal;
            self.day_net -= principal;
        }
    }

    /// Nudges `deposit_rate` and `loan_rate` in response to reserve tightness,
    /// queued withdrawals, idle liquidity, and loan arrears.
    pub fn adjust_rates(&mut self, cash: f64, bonds_held: f64) {
        let deposits = self.total_deposits();
        let pending = self.total_pending_withdrawals();
        let arrears_share = self.arrears_share();
        let capacity = self.deposit_capacity(cash, bonds_held);
        let earning = self.total_loans() + bonds_held.max(0.0);
        let full = deposits > BANK_MIN_AMOUNT && deposits >= capacity * BANK_DEPOSIT_FULL_SHARE;
        let bleeding = self.day_net < -BANK_MIN_AMOUNT;

        if pending > BANK_MIN_AMOUNT || (deposits > BANK_MIN_AMOUNT && cash < deposits * (self.reserve_ratio + 0.10)) {
            // Tight liquidity: attract deposits and ration credit.
            // Queued withdrawals raise the loan rate a full step, mere thin
            // reserves only half a step, so brief squeezes do not ratchet it.
            self.deposit_rate += BANK_RATE_STEP;
            self.loan_rate += if pending > BANK_MIN_AMOUNT { BANK_RATE_STEP } else { BANK_RATE_STEP * 0.5 };
        } else if full {
            // Too many deposits for the book to carry: signal depositors to
            // leave (down to zero, where every actor's minimum rate trips).
            self.deposit_rate -= BANK_RATE_STEP;
        } else if earning > BANK_MIN_AMOUNT
            && deposits < capacity * BANK_DEPOSIT_WANT_SHARE
            && self.deposit_rate < BANK_INITIAL_DEPOSIT_RATE
        {
            // Lending out more than it holds in deposits: court depositors.
            self.deposit_rate += BANK_RATE_STEP * 0.5;
        } else if deposits > BANK_MIN_AMOUNT && cash > deposits * (self.reserve_ratio + 0.35) {
            // Flush with idle cash: lower rates to attract borrowers, and cut
            // the deposit rate harder when idle deposits are costing money.
            self.deposit_rate -= if bleeding { BANK_RATE_STEP } else { BANK_RATE_STEP * 0.5 };
            self.loan_rate -= BANK_RATE_STEP;
        } else if deposits <= BANK_MIN_AMOUNT && cash > BANK_VIABLE_CAPITAL * 2.0 && self.loans.is_empty() {
            // No depositors or borrowers yet: gently nudge deposit rate up and loan rate down.
            self.deposit_rate += BANK_RATE_STEP * 0.5;
            self.loan_rate -= BANK_RATE_STEP * 0.5;
        }

        // Arrears only price in when a real share of the book is behind. A lone
        // late loan in a big book used to push the rate up every day, so the
        // loan rate ratcheted to its ceiling. With no pressure it relaxes back
        // toward the initial rate instead.
        let squeezed = pending > BANK_MIN_AMOUNT
            || (deposits > BANK_MIN_AMOUNT && cash < deposits * (self.reserve_ratio + 0.10));
        if arrears_share > BANK_ARREARS_RATE_SHARE {
            self.loan_rate += BANK_RATE_STEP * 0.5;
        } else if !squeezed && self.loan_rate > BANK_INITIAL_LOAN_RATE {
            self.loan_rate -= BANK_RATE_STEP * 0.5;
        }

        self.deposit_rate = self.deposit_rate.clamp(BANK_MIN_DEPOSIT_RATE, BANK_MAX_DEPOSIT_RATE);
        self.loan_rate = self
            .loan_rate
            .max(self.deposit_rate + BANK_MIN_SPREAD)
            .clamp(BANK_MIN_LOAN_RATE, BANK_MAX_LOAN_RATE);
    }

    /// Updates EMA profit and idle/loss/low-capital streaks at the end of the bank day.
    pub fn update_streaks(&mut self, cash: f64) {
        self.ema_profit = self.ema_profit * 0.9 + self.day_net * 0.1;
        if self.total_deposits() < BANK_MIN_AMOUNT && self.loans.is_empty() {
            self.idle_days = self.idle_days.saturating_add(1);
        } else {
            self.idle_days = 0;
        }
        if self.day_net < -BANK_MIN_AMOUNT {
            self.loss_days = self.loss_days.saturating_add(1);
        } else {
            self.loss_days = 0;
        }
        let own_equity = cash + self.total_loans() - self.total_deposits();
        if own_equity < BANK_VIABLE_CAPITAL {
            self.low_capital_days = self.low_capital_days.saturating_add(1);
        } else {
            self.low_capital_days = 0;
        }
    }

    /// Migrates any deposit, pending withdrawal, and loan records from `from`
    /// to `to` when a pop is merged into another pop.
    pub fn migrate_actor(&mut self, from: Actor, to: Actor) {
        if from == to {
            return;
        }
        if let Some(bal) = self.deposits.remove(&from) {
            if bal > BANK_MIN_AMOUNT {
                *self.deposits.entry(to).or_insert(0.0) += bal;
            }
        }
        if let Some(req) = self.pending_withdrawals.remove(&from) {
            if req > BANK_MIN_AMOUNT {
                *self.pending_withdrawals.entry(to).or_insert(0.0) += req;
            }
        }
        for loan in &mut self.loans {
            if loan.borrower == from {
                loan.borrower = to;
            }
        }
    }

    /// Writes off any deposit, pending withdrawal, and loan records for `actor`
    /// when a pop is pruned with no merge target. Does not create or destroy coin.
    pub fn write_off_actor(&mut self, actor: Actor) {
        self.deposits.remove(&actor);
        self.pending_withdrawals.remove(&actor);
        let mut defaulted = 0.0;
        self.loans.retain(|loan| {
            if loan.borrower == actor {
                defaulted += loan.principal;
                false
            } else {
                true
            }
        });
        if defaulted > BANK_MIN_AMOUNT {
            self.stats.loan_defaults += defaulted;
            self.day_net -= defaulted;
        }
    }

    /// Scores founding a new bank in `market`, returning `None` when there is
    /// not enough spare coin in the economy to support one or the bank cap is
    /// already reached.
    pub fn founding_terms(
        market: &Market,
        pops: &HashMap<usize, Pop>,
        firms: &HashMap<usize, Firm>,
    ) -> Option<FoundingTerms> {
        let coin = market.principal()?;
        // Require an active market with observed trade volume before founding a bank.
        if !market.goods.values().any(|g| g.volume > 0.0) {
            return None;
        }
        let live_banks = firms
            .values()
            .filter(|f| !f.is_dead() && f.is_bank())
            .count();
        let total_households: f64 = market
            .pops
            .iter()
            .filter_map(|id| pops.get(id))
            .map(|p| p.demographics.household.count.max(0.0))
            .sum();
        let cap = ((total_households / 50.0).ceil() as usize).clamp(1, MAX_BANKS);
        if live_banks >= cap {
            return None;
        }

        // Sort IDs for bit-for-bit deterministic float summation.
        let mut pop_ids: Vec<usize> = market.pops.iter().copied().collect();
        pop_ids.sort_unstable();
        let mut firm_ids: Vec<usize> = market.firms.iter().copied().collect();
        firm_ids.sort_unstable();

        // Estimate potential spare coin available for deposits AND real credit demand.
        let mut spare_coin = 0.0;
        let mut borrow_demand = 0.0;
        for id in pop_ids {
            if let Some(pop) = pops.get(&id) {
                let basic = pop.day_savings(market);
                let keep = basic * BANK_POP_DEPOSIT_BUFFER_DAYS;
                let cash = pop.holding(coin);
                spare_coin += (cash - keep).max(0.0);
                if basic > BANK_MIN_AMOUNT && cash < basic {
                    borrow_demand += (basic - cash).max(0.0);
                }
            }
        }
        for id in firm_ids {
            if let Some(firm) = firms.get(&id) {
                if !firm.is_dead() && !firm.is_bank() {
                    let cash = firm.holding(coin);
                    let keep = firm.reserve_target * 1.5 + firm.line_fund + firm.plan.fund;
                    spare_coin += (cash - keep).max(0.0);
                    let day_cost = firm.day_cost().unwrap_or(0.0);
                    let target = firm.reserve_target.max(day_cost * 2.0);
                    if target > cash {
                        borrow_demand += (target - cash).max(0.0);
                    }
                }
            }
        }

        // A bank is only viable when there is both spare coin to deposit and
        // real credit demand to lend into.
        if spare_coin < BANK_VIABLE_CAPITAL * 2.0 || borrow_demand < BANK_VIABLE_CAPITAL {
            return None;
        }

        let share = 1.0 / (live_banks as f64 + 1.0);
        let expected_deposits = spare_coin * 0.5 * share;
        let lendable = expected_deposits * (1.0 - BANK_DEFAULT_RESERVE_RATIO);
        let expected_loans = lendable.min(borrow_demand * share);
        let spread = BANK_INITIAL_LOAN_RATE - BANK_INITIAL_DEPOSIT_RATE;
        let profit = expected_loans * spread;
        if profit <= 1e-4 {
            return None;
        }
        let batch = (BANK_VIABLE_CAPITAL.max(expected_deposits * 0.1)).min(200.0);
        Some(FoundingTerms {
            opportunities: cap,
            batch,
            spend: batch,
            profit,
        })
    }
}

/// Daily deposit rate below which `pop` will not keep coin in a bank.
///
/// Strictly positive. Neutral pops (time preference 1, aggression 0) want
/// [`BANK_POP_NEUTRAL_MIN_RATE`]. Patient pops (time preference above 1) accept
/// less, impatient pops (below 1) want more, and aggressive pops want a
/// premium on top. Clamped to
/// [`BANK_ACTOR_MIN_RATE_FLOOR`]..=[`BANK_POP_MAX_MIN_RATE`].
pub fn pop_min_deposit_rate(pop: &Pop) -> f64 {
    let tp = if pop.time_preference.is_finite() { pop.time_preference.clamp(0.5, 2.0) } else { 1.0 };
    let aggression = if pop.personality.aggression.is_finite() {
        pop.personality.aggression.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (BANK_POP_NEUTRAL_MIN_RATE / tp * (1.0 + 0.5 * aggression))
        .clamp(BANK_ACTOR_MIN_RATE_FLOOR, BANK_POP_MAX_MIN_RATE)
}

/// Daily deposit rate below which `firm` will not keep coin in a bank.
///
/// Strictly positive, rising linearly with aggression from
/// [`BANK_FIRM_PASSIVE_MIN_RATE`] (aggression -1) to
/// [`BANK_FIRM_AGGRESSIVE_MIN_RATE`] (aggression 1).
pub fn firm_min_deposit_rate(firm: &Firm) -> f64 {
    let aggression = if firm.personality.aggression.is_finite() {
        firm.personality.aggression.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let t = (aggression + 1.0) * 0.5;
    BANK_FIRM_PASSIVE_MIN_RATE + (BANK_FIRM_AGGRESSIVE_MIN_RATE - BANK_FIRM_PASSIVE_MIN_RATE) * t
}
