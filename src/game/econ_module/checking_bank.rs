//! Checking bank economic module: on-demand deposits, instant transfers,
//! built-in daily net settlement, and non-fiduciary lending from free coin.
//!
//! # Strict single currency
//!
//! The game has one currency. A checking deposit is a bookkeeping claim against
//! ordinary coin held by the checking bank's host firm. Payments from checking
//! debit the payer's checking balance and either credit a same-bank account
//! instantly, credit another checking bank's account while recording a daily
//! net settlement position, or transfer ordinary coin from the paying bank to a
//! recipient without a checking account.
//!
//! # Fiduciary toggle (stubbed off in PR 3)
//!
//! Each checking bank carries a `fiduciary_enabled` toggle field and
//! `fiduciary_outstanding` tracker, both kept off / zero in PR 3. Fiduciary
//! money creation is introduced in PR 4. With fiduciary off, checking deposits
//! remain fully backed by coin and the bank lends only coin above those
//! deposits and interbank obligations.

use std::collections::BTreeMap;

use crate::game::actor::Actor;
use crate::game::econ_module::BuyOrder;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::econ_module::{
    Loan, BANK_IDLE_CLOSE_DAYS, BANK_INITIAL_LOAN_RATE, BANK_LOSS_CLOSE_DAYS, BANK_MIN_AMOUNT,
    BANK_MIN_CAPITAL_DAYS, BANK_MIN_LOAN_RATE, BANK_RATE_STEP, BANK_RESERVE_BUFFER,
    BANK_OVERHEAD_PRICE_MULT, BANK_VIABLE_CAPITAL,
};

/// Tech feature key for the Checking Bank economic module.
pub const CHECKING_BANK_FEATURE: &str = "econ_module:checking_bank";

/// Tech feature key marking a banking or finance tech that raises the checking target share.
pub const CHECKING_SHARE_STEP_FEATURE: &str = "checking:share_step";

/// Default daily checking fee as a ratio of each account's balance.
pub const CHECKING_DEFAULT_ACCOUNT_FEE: f64 = 0.00005;

/// Base daily clerical work for a checking bank.
pub const CHECKING_BASE_CLERICAL: f64 = 0.05;

/// Additional daily clerical work per open checking account.
pub const CHECKING_ACCOUNT_CLERICAL: f64 = 0.002;

/// Additional daily clerical work per checking transfer, counted as a daily aggregate.
pub const CHECKING_TRANSFER_CLERICAL: f64 = 0.0005;

/// Additional daily clerical work per outstanding loan.
pub const CHECKING_LOAN_CLERICAL: f64 = 0.005;

/// Term in days for an interbank loan created from unpaid net settlement.
pub const CHECKING_INTERBANK_TERM_DAYS: u32 = 7;

/// Daily rate spread added to a creditor bank's base rate on interbank settlement loans.
pub const CHECKING_INTERBANK_SPREAD: f64 = 0.0004;

/// Maximum share of a creditor bank's equity lent to a single debtor bank.
pub const CHECKING_INTERBANK_SINGLE_LIMIT: f64 = 0.20;

/// Maximum share of a creditor bank's equity lent across all interbank obligations.
pub const CHECKING_INTERBANK_TOTAL_LIMIT: f64 = 0.50;

/// # Interbank Obligation
///
/// A short-term obligation owed by one checking bank to another when daily net
/// settlement cannot be paid in full from coin on hand.
#[derive(Debug, Clone, PartialEq)]
pub struct InterbankObligation {
    /// Firm id of the creditor checking bank.
    pub creditor_bank: usize,
    /// Remaining principal owed in ordinary coin.
    pub principal: f64,
    /// Daily interest rate applied to the remaining principal.
    pub daily_rate: f64,
    /// Days remaining until maturity (starts at 7 for a solvent bank).
    pub days_left: u32,
    /// True when the obligation could not be rolled into an interbank loan or is past due.
    pub overdue: bool,
}

/// # Checking Bank Stats
///
/// Lifetime and daily-reset accounting counters for a checking bank.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckingBankStats {
    pub interest_income: f64,
    pub fee_income: f64,
    pub clerical_spend: f64,
    pub defaults: f64,
    pub transfers: u64,
    pub transfer_volume: f64,
    pub net_settled_volume: f64,
    pub interbank_created: f64,
}

/// # Checking Bank
///
/// On-demand deposit and payment settlement module hosted by a firm.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckingBank {
    /// Whether the checking bank accepts new deposits, transfers, and loans.
    pub enabled: bool,
    /// Whether the checking bank is in orderly closure.
    pub closing: bool,
    /// Day an orderly closure finished, while the closed checking bank is kept for its grace period.
    pub closed_on: Option<u64>,
    /// True when a live host requested dropping this module so it is removed once settled.
    pub drop_requested: bool,
    /// Days spent in orderly closure.
    pub closing_days: u32,
    /// Last turn on which closure advanced, preventing double steps.
    pub closure_step_turn: u64,
    /// Cumulative deposits repaid during closure.
    pub deposits_repaid: f64,
    /// Cumulative loan proceeds collected during closure.
    pub loans_sold: f64,
    /// Deposit shortfall written off during closure.
    pub haircut: f64,
    /// Short note describing closure outcome.
    pub closure_note: String,
    /// Optional fiduciary toggle. Always false in PR 3; money creation comes in PR 4.
    pub fiduciary_enabled: bool,
    /// Coin created by fiduciary lending and not yet retired. Always 0 in PR 3.
    pub fiduciary_outstanding: f64,
    /// On-demand checking account balances by actor (one account per actor).
    pub deposits: BTreeMap<Actor, f64>,
    /// Performing and arrears loans originated from free coin above checking deposits.
    pub loans: Vec<Loan>,
    /// Pending daily net settlement owed by this bank to other checking banks (by firm id).
    pub net_due: BTreeMap<usize, f64>,
    /// Unpaid net settlement rolled into 7-day interbank loans or overdue obligations.
    pub interbank_loans: Vec<InterbankObligation>,
    /// Daily loan interest rate.
    pub loan_rate: f64,
    /// Optional transfer fee ratio (default 0).
    pub transfer_fee: f64,
    /// Daily account fee of this bank as a ratio of each account's checking balance.
    pub account_fee: f64,
    /// Daily interest rate this bank pays on checking balances.
    pub deposit_rate: f64,
    /// Whether automatic daily rate adjustment is enabled.
    pub auto_rates: bool,
    /// Fraction of today's clerical work need that was fulfilled (0..=1).
    pub clerical_fulfillment: f64,
    /// Number of checking transfers processed today.
    pub transfers_today: u32,
    /// Total checking transfer volume processed today.
    pub transfer_volume_today: f64,
    /// Net income today (interest + fees - clerical - defaults).
    pub day_net: f64,
    /// Exponentially smoothed daily net profit.
    pub ema_profit: f64,
    /// Age of this module in days.
    pub age_days: u32,
    /// Consecutive days with no deposits and no loans.
    pub idle_days: u32,
    /// Consecutive days with negative net profit.
    pub loss_days: u32,
    /// Consecutive days with equity below viable capital.
    pub low_capital_days: u32,
    /// Consecutive days with tiny books for AI drop evaluation.
    pub tiny_days: u32,
    /// Cumulative stats.
    pub stats: CheckingBankStats,
}

impl Default for CheckingBank {
    fn default() -> Self {
        Self::new()
    }
}

impl CheckingBank {
    /// # New
    ///
    /// Creates an open checking bank with default rates, the default daily fee, and
    /// fiduciary credit disabled. Returns the new module.
    pub fn new() -> Self {
        Self {
            enabled: true,
            closing: false,
            closed_on: None,
            drop_requested: false,
            closing_days: 0,
            closure_step_turn: 0,
            deposits_repaid: 0.0,
            loans_sold: 0.0,
            haircut: 0.0,
            closure_note: String::new(),
            fiduciary_enabled: false,
            fiduciary_outstanding: 0.0,
            deposits: BTreeMap::new(),
            loans: Vec::new(),
            net_due: BTreeMap::new(),
            interbank_loans: Vec::new(),
            loan_rate: BANK_INITIAL_LOAN_RATE,
            transfer_fee: 0.0,
            account_fee: CHECKING_DEFAULT_ACCOUNT_FEE,
            deposit_rate: 0.0,
            auto_rates: true,
            clerical_fulfillment: 1.0,
            transfers_today: 0,
            transfer_volume_today: 0.0,
            day_net: 0.0,
            ema_profit: 0.0,
            age_days: 0,
            idle_days: 0,
            loss_days: 0,
            low_capital_days: 0,
            tiny_days: 0,
            stats: CheckingBankStats::default(),
        }
    }

    /// # Set Fiduciary Enabled
    ///
    /// Stub for the fiduciary toggle. In PR 3 fiduciary money creation is not
    /// yet implemented, so this keeps `fiduciary_enabled` false and returns false.
    pub fn set_fiduciary_enabled(&mut self, _enabled: bool) -> bool {
        self.fiduciary_enabled = false;
        false
    }

    /// # Get Deposits
    ///
    /// Returns this checking bank's account balances by actor.
    pub fn get_deposits(&self) -> &BTreeMap<Actor, f64> {
        &self.deposits
    }

    /// # Get Account Fee
    ///
    /// Returns this bank's daily account fee as a ratio of the checking balance.
    pub fn get_account_fee(&self) -> f64 {
        self.account_fee
    }

    /// # Get Deposit Rate
    ///
    /// Returns this bank's daily interest rate on checking balances.
    pub fn get_deposit_rate(&self) -> f64 {
        self.deposit_rate
    }

    /// # Is Open For Accounts
    ///
    /// Returns whether this bank is enabled and not closing.
    pub fn is_open_for_accounts(&self) -> bool {
        self.enabled && !self.closing
    }

    /// # Apply Account Terms
    ///
    /// Charges this bank's daily fee ratio on each checking balance as bank
    /// income, then adds this bank's daily interest ratio to checking balances
    /// when the bank's [cash] above required reserves covers all of it.
    /// Moves no coin and creates none. Does nothing for a paused or closing bank.
    pub fn apply_account_terms(&mut self, cash: f64) {
        if !self.is_open_for_accounts() {
            return;
        }
        let fee_rate = self.get_account_fee();
        if fee_rate.is_finite() && fee_rate > 0.0 {
            let actors: Vec<Actor> = self.deposits.keys().copied().collect();
            for actor in actors {
                let fee = self.balance_of(actor) * fee_rate.min(1.0);
                if fee > 0.0 {
                    let charged = self.debit_deposit(actor, fee);
                    self.day_net += charged;
                    self.stats.fee_income += charged;
                }
            }
        }
        let rate = self.get_deposit_rate();
        if rate.is_finite() && rate > 0.0 {
            let total = self.total_deposits() * rate;
            if total > 0.0 && total <= self.lendable_cash(cash) {
                for bal in self.deposits.values_mut() {
                    if bal.is_finite() && *bal > 0.0 {
                        *bal += *bal * rate;
                    }
                }
                self.day_net -= total;
            }
        }
    }

    /// # Total Deposits
    ///
    /// Sum of all checking account balances held at this bank.
    pub fn total_deposits(&self) -> f64 {
        self.deposits.values().copied().filter(|v| v.is_finite() && *v > 0.0).sum()
    }

    /// # Total Loans
    ///
    /// Sum of remaining principal across all loans on this bank's books.
    pub fn total_loans(&self) -> f64 {
        self.loans.iter().map(|l| l.principal.max(0.0)).sum()
    }

    /// # Total Net Due
    ///
    /// Sum of pending daily net settlement owed to other checking banks.
    pub fn total_net_due(&self) -> f64 {
        self.net_due.values().copied().filter(|v| v.is_finite() && *v > 0.0).sum()
    }

    /// # Total Interbank Due
    ///
    /// Sum of remaining principal across interbank settlement obligations.
    pub fn total_interbank_due(&self) -> f64 {
        self.interbank_loans.iter().map(|o| o.principal.max(0.0)).sum()
    }

    /// # Balance Of
    ///
    /// Returns the checking deposit balance of [actor], or 0 when absent.
    pub fn balance_of(&self, actor: Actor) -> f64 {
        self.deposits.get(&actor).copied().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0)
    }

    /// # Credit Deposit
    ///
    /// Adds [amount] to [actor]'s checking balance. Non-positive or non-finite
    /// amounts are ignored. Returns the credited amount.
    pub fn credit_deposit(&mut self, actor: Actor, amount: f64) -> f64 {
        if !(amount.is_finite() && amount > BANK_MIN_AMOUNT) {
            return 0.0;
        }
        *self.deposits.entry(actor).or_insert(0.0) += amount;
        amount
    }

    /// # Debit Deposit
    ///
    /// Removes up to [amount] from [actor]'s checking balance, removing the
    /// entry if it drops below `BANK_MIN_AMOUNT`. Returns the debited amount.
    pub fn debit_deposit(&mut self, actor: Actor, amount: f64) -> f64 {
        if !(amount.is_finite() && amount > 0.0) {
            return 0.0;
        }
        let Some(bal) = self.deposits.get_mut(&actor) else { return 0.0 };
        let take = amount.min(*bal).max(0.0);
        *bal -= take;
        if *bal < BANK_MIN_AMOUNT {
            self.deposits.remove(&actor);
        }
        take
    }

    /// # Required Reserves
    ///
    /// Minimum coin required to back checking deposits. With fiduciary off in
    /// PR 3, checking deposits remain 100% backed by coin.
    pub fn required_reserves(&self) -> f64 {
        self.total_deposits() + self.total_net_due() + self.total_interbank_due()
    }

    /// # Is Reserve Short
    ///
    /// Whether [cash] falls short of required reserves by more than
    /// [tolerance_ratio] of those reserves. The tolerance is at least
    /// BANK_MIN_AMOUNT.
    pub fn is_reserve_short(&self, cash: f64, tolerance_ratio: f64) -> bool {
        let required = self.required_reserves();
        let tolerance = (required * tolerance_ratio.clamp(0.0, 1.0)).max(BANK_MIN_AMOUNT);
        cash + tolerance < required
    }

    /// # Reserve Need
    ///
    /// Host coin shielded from owner wages, dividends, and non-bank spending.
    /// Shields 100% of checking deposits plus a small buffer, net due, and
    /// interbank obligations, floored by viable capital when active and capped
    /// at [cash].
    pub fn reserve_need(&self, cash: f64) -> f64 {
        if self.is_closed() {
            return 0.0;
        }
        let cash = if cash.is_finite() { cash.max(0.0) } else { 0.0 };
        let obligations = self.total_deposits() * (1.0 + BANK_RESERVE_BUFFER)
            + self.total_net_due()
            + self.total_interbank_due();
        let floor = if self.enabled && !self.closing { BANK_VIABLE_CAPITAL } else { 0.0 };
        obligations.max(floor).min(cash)
    }

    /// # Former Reserve Need
    ///
    /// Coin that may still be earmarked for this checking bank when it is
    /// removed: its reserve, including the capital floor it held while open.
    /// A checking bank whose closure already finalized holds none.
    pub fn former_reserve_need(&self, cash: f64) -> f64 {
        if self.is_closed() || !cash.is_finite() || cash <= 0.0 {
            return 0.0;
        }
        self.reserve_need(cash).max(BANK_VIABLE_CAPITAL.min(cash))
    }

    /// # Lendable Cash
    ///
    /// Free coin above checking deposits and interbank obligations that may be
    /// lent out when fiduciary credit is off. Returns 0 when closed or disabled.
    pub fn lendable_cash(&self, cash: f64) -> f64 {
        if !self.enabled || self.closing || !cash.is_finite() {
            return 0.0;
        }
        (cash - self.required_reserves()).max(0.0)
    }

    /// # Equity
    ///
    /// Net worth of the checking bank: [cash] + loans - deposits - net_due - interbank_due.
    pub fn equity(&self, cash: f64) -> f64 {
        let cash = if cash.is_finite() { cash.max(0.0) } else { 0.0 };
        cash + self.total_loans() - self.total_deposits() - self.total_net_due() - self.total_interbank_due()
    }

    /// # Arrears Share
    ///
    /// Share of loan principal currently in arrears (0..=1).
    pub fn arrears_share(&self) -> f64 {
        let total = self.total_loans();
        if total <= BANK_MIN_AMOUNT {
            return 0.0;
        }
        let arrears: f64 = self.loans.iter().filter(|l| l.arrears > 0).map(|l| l.principal.max(0.0)).sum();
        (arrears / total).clamp(0.0, 1.0)
    }

    /// # Overhead For
    ///
    /// Daily clerical work needed for [accounts] checking accounts, [transfers]
    /// daily transfers, and [loans] active loans.
    pub fn overhead_for(accounts: usize, transfers: u32, loans: usize) -> f64 {
        CHECKING_BASE_CLERICAL
            + CHECKING_ACCOUNT_CLERICAL * (accounts as f64)
            + CHECKING_TRANSFER_CLERICAL * (transfers as f64)
            + CHECKING_LOAN_CLERICAL * (loans as f64)
    }

    /// # Daily Clerical Need
    ///
    /// Clerical work needed today based on current accounts, transfers, and loans.
    pub fn daily_clerical_need(&self) -> f64 {
        Self::overhead_for(self.deposits.len(), self.transfers_today, self.loans.len())
    }

    /// # Has Unsettled Obligations
    ///
    /// Whether any checking deposits, loans, net settlement due, or interbank
    /// obligations remain on the books.
    pub fn has_unsettled_obligations(&self) -> bool {
        self.total_deposits() >= BANK_MIN_AMOUNT
            || !self.loans.is_empty()
            || self.total_net_due() >= BANK_MIN_AMOUNT
            || self.total_interbank_due() >= BANK_MIN_AMOUNT
    }

    /// # Is Closed
    ///
    /// Whether this checking bank finished an orderly closure and holds no
    /// accounts. Its former reserve belongs to the host firm's general cash.
    pub fn is_closed(&self) -> bool {
        self.closed_on.is_some() && !self.enabled && !self.closing && !self.has_unsettled_obligations()
    }

    /// # Is Active
    ///
    /// Whether the checking bank is still open or winding down.
    pub fn is_active(&self) -> bool {
        self.enabled && !self.should_close()
    }

    /// # Should Close
    ///
    /// Whether the checking bank has exceeded idle, loss, or low-capital limits.
    pub fn should_close(&self) -> bool {
        if !self.enabled && !self.has_unsettled_obligations() {
            return true;
        }
        (self.idle_days >= BANK_IDLE_CLOSE_DAYS && !self.has_unsettled_obligations())
            || self.loss_days >= BANK_LOSS_CLOSE_DAYS
            || self.low_capital_days >= BANK_MIN_CAPITAL_DAYS
    }

    /// # Adjust Rates
    ///
    /// Nudges `loan_rate` based on free lending liquidity and loan arrears.
    /// Does nothing when `auto_rates` is false or the bank is closed.
    pub fn adjust_rates(&mut self, cash: f64) {
        if !self.auto_rates || !self.enabled || self.closing {
            return;
        }
        let free = self.lendable_cash(cash);
        let loans = self.total_loans();
        if self.arrears_share() > 0.10 {
            self.loan_rate += BANK_RATE_STEP;
        } else if free > loans * 0.5 && free > BANK_VIABLE_CAPITAL {
            self.loan_rate = (self.loan_rate - BANK_RATE_STEP * 0.5).max(BANK_MIN_LOAN_RATE);
        } else if free < BANK_VIABLE_CAPITAL * 0.5 && loans > BANK_MIN_AMOUNT {
            self.loan_rate += BANK_RATE_STEP * 0.5;
        }
        self.loan_rate = self.loan_rate.max(BANK_MIN_LOAN_RATE);
    }

    /// # Overhead Budget
    ///
    /// Maximum coin the checking bank may spend on clerical overhead today:
    /// free coin above required reserves, capped by equity.
    pub fn overhead_budget(&self, cash: f64) -> f64 {
        (cash - self.required_reserves()).max(0.0).min(self.equity(cash).max(0.0))
    }

    /// # Overhead Orders
    ///
    /// Clerical work buy orders for this checking bank in the market phase.
    pub fn overhead_orders(
        &self,
        cash: f64,
        market: &Market,
        factuals: &Factuals,
        held: &dyn Fn(usize) -> f64,
    ) -> Vec<BuyOrder> {
        let clerical = self.daily_clerical_need();
        let Some(good) = super::bank::clerical_good(factuals) else { return Vec::new() };
        let budget = self.overhead_budget(cash);
        let max_price = market.price(good) * BANK_OVERHEAD_PRICE_MULT;
        if !(max_price.is_finite() && max_price > 0.0) {
            return Vec::new();
        }
        let short = (clerical - held(good)).max(0.0).ceil();
        let qty = short.min((budget / max_price).floor());
        if qty < 1.0 {
            return Vec::new();
        }
        vec![BuyOrder { good, max_price, units: qty }]
    }

    /// # Summary
    ///
    /// One-line summary of the checking bank's books for logs and the visualizer.
    pub fn summary(&self) -> String {
        format!(
            "checking deposits {:.1} ({}), loans {:.1} ({}), net due {:.1}, transfers {}, loan rate {:.3}%, net {:+.3}/day",
            self.total_deposits(),
            self.deposits.len(),
            self.total_loans(),
            self.loans.len(),
            self.total_net_due() + self.total_interbank_due(),
            self.transfers_today,
            self.loan_rate * 100.0,
            self.day_net,
        )
    }
}
