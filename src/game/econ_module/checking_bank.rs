//! Checking bank economic module: on-demand deposits, instant transfers,
//! built-in daily net settlement, non-fiduciary lending from free coin, and
//! optional fiduciary money creation with reserve floors and targets.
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
//! # Fiduciary credit
//!
//! When `fiduciary_enabled` is on (gated by `gov:fiduciary_media`), new loans
//! create ordinary coin directly for the borrower and increment
//! `fiduciary_outstanding`. Principal repayments destroy coin and reduce
//! `fiduciary_outstanding`. Fiduciary credit is never written off: defaults
//! reduce the bank's equity while leaving `fiduciary_outstanding` on the books
//! until retired from repayments, voluntary bank retirement, or closure.

use std::collections::BTreeMap;

use crate::game::actor::Actor;
use crate::game::config::FinanceConfig;
use crate::game::econ_module::BuyOrder;
use crate::game::econ_module::{
    Loan, BANK_IDLE_CLOSE_DAYS, BANK_INITIAL_DEPOSIT_RATE, BANK_INITIAL_LOAN_RATE,
    BANK_LOSS_CLOSE_DAYS, BANK_MIN_AMOUNT, BANK_MIN_CAPITAL_DAYS, BANK_MIN_LOAN_RATE,
    BANK_OVERHEAD_PRICE_MULT, BANK_RATE_STEP, BANK_RESERVE_BUFFER, BANK_VIABLE_CAPITAL,
};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::Market;

/// Tech feature key for the Checking Bank economic module.
pub const CHECKING_BANK_FEATURE: &str = "econ_module:checking_bank";

/// Tech feature key marking a banking or finance tech that raises the checking target share.
pub const CHECKING_SHARE_STEP_FEATURE: &str = "checking:share_step";

/// Tech feature key unlocking fiduciary credit creation on checking banks (tech 148).
pub const FIDUCIARY_MEDIA_FEATURE: &str = "gov:fiduciary_media";

/// Tech feature key unlocking government minimum reserve ratio laws (tech 148).
pub const MIN_RESERVE_LAW_FEATURE: &str = "law:min_reserve_ratio";

/// Tech feature key lowering the fiduciary reserve floor to 25% (tech 149).
pub const BANK_RESERVE_25_FEATURE: &str = "bank:reserve25";

/// Tech feature key lowering the fiduciary reserve floor to 15% (tech 150).
pub const BANK_RESERVE_15_FEATURE: &str = "bank:reserve15";

/// Tech feature key lowering the fiduciary reserve floor to 0% (tech 153).
pub const BANK_RESERVE_0_FEATURE: &str = "bank:reserve0";

/// Default statutory reserve floor at the initial fiduciary banking stage (tech 148).
pub const FIDUCIARY_FLOOR_STAGE_148: f64 = 0.40;
/// Statutory reserve floor at deposit banking (tech 149).
pub const FIDUCIARY_FLOOR_STAGE_149: f64 = 0.25;
/// Statutory reserve floor at modern credit (tech 150).
pub const FIDUCIARY_FLOOR_STAGE_150: f64 = 0.15;
/// Statutory reserve floor at free credit (tech 153).
pub const FIDUCIARY_FLOOR_STAGE_153: f64 = 0.0;

/// Minimum capital / risk-weighted assets at stage 148.
pub const FIDUCIARY_CAPITAL_STAGE_148: f64 = 0.12;
/// Minimum capital / risk-weighted assets at stage 149.
pub const FIDUCIARY_CAPITAL_STAGE_149: f64 = 0.10;
/// Minimum capital / risk-weighted assets at stages 150 and 153.
pub const FIDUCIARY_CAPITAL_STAGE_150: f64 = 0.08;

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

/// # Is Fiduciary Unlocked
///
/// Whether `gov:fiduciary_media` is open for [firm] in [market].
pub fn is_fiduciary_unlocked(factuals: &Factuals, market: &Market, firm: &Firm) -> bool {
    let holders = [market.get_tech_state(), firm.get_tech_state()];
    factuals.get_tech_tree().is_feature_open(FIDUCIARY_MEDIA_FEATURE, &holders)
}

/// # Tech Reserve Floor And Capital
///
/// Returns `(tech_reserve_floor, min_capital_ratio)` for a fiduciary checking
/// bank hosted by [firm] in [market], using the lowest reserve floor among the
/// reserve features known to the market or firm.
pub fn tech_reserve_floor_and_capital(factuals: &Factuals, market: &Market, firm: &Firm) -> (f64, f64) {
    let holders = [market.get_tech_state(), firm.get_tech_state()];
    let tree = factuals.get_tech_tree();
    if tree.is_feature_open(BANK_RESERVE_0_FEATURE, &holders) {
        (FIDUCIARY_FLOOR_STAGE_153, FIDUCIARY_CAPITAL_STAGE_150)
    } else if tree.is_feature_open(BANK_RESERVE_15_FEATURE, &holders) {
        (FIDUCIARY_FLOOR_STAGE_150, FIDUCIARY_CAPITAL_STAGE_150)
    } else if tree.is_feature_open(BANK_RESERVE_25_FEATURE, &holders) {
        (FIDUCIARY_FLOOR_STAGE_149, FIDUCIARY_CAPITAL_STAGE_149)
    } else {
        (FIDUCIARY_FLOOR_STAGE_148, FIDUCIARY_CAPITAL_STAGE_148)
    }
}

/// # Effective Reserve Floor
///
/// The higher of the bank's [tech_floor] and the government's statutory
/// [gov_min_reserve_ratio], if any. The government can tighten the floor but
/// cannot take a bank below what its tech allows.
pub fn effective_reserve_floor(tech_floor: f64, gov_min_reserve_ratio: Option<f64>) -> f64 {
    let tech = if tech_floor.is_finite() { tech_floor.clamp(0.0, 1.0) } else { FIDUCIARY_FLOOR_STAGE_148 };
    let gov = gov_min_reserve_ratio
        .filter(|r| r.is_finite())
        .map(|r| r.clamp(0.0, 1.0))
        .unwrap_or(0.0);
    tech.max(gov).clamp(0.0, 1.0)
}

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
    pub fiduciary_created: f64,
    pub fiduciary_retired: f64,
}

/// # Checking Bank
///
/// On-demand deposit, payment settlement, and optional fiduciary lending module
/// hosted by a firm.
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
    /// Optional fiduciary toggle. When on, new loans create ordinary coin.
    pub fiduciary_enabled: bool,
    /// Ordinary coin created by fiduciary lending and not yet retired. Never written off.
    pub fiduciary_outstanding: f64,
    /// Current effective reserve floor (max of tech floor and government minimum).
    pub reserve_floor: f64,
    /// Bank's own target reserve ratio, always at or above `reserve_floor`.
    pub target_reserve_ratio: f64,
    /// Whether the bank automatically adjusts `target_reserve_ratio` toward its risk target.
    pub auto_reserve_target: bool,
    /// Current minimum capital ratio (tech stage minimum + countercyclical buffer).
    pub min_capital_ratio: f64,
    /// Consecutive days with cash below the effective reserve floor.
    pub days_below_floor: u32,
    /// True after persistent reserve-floor shortfall (`days_below_floor >= fiduciary_floor_watch_days`).
    pub watched: bool,
    /// Fiduciary coin created today (reset each day).
    pub fiduciary_created_today: f64,
    /// Fiduciary coin retired today via repayments or voluntary bank retirement (reset each day).
    pub fiduciary_retired_today: f64,
    /// Previous day's closing checking deposits, used to track net outflows.
    pub prev_deposits: f64,
    /// 10-day EMA of daily net deposit outflows (positive when deposits are shrinking).
    pub outflow_ema: f64,
    /// 10-day EMA of checking deposits.
    pub deposit_avg_ema: f64,
    /// 90-day EMA of daily default ratio (defaults / loans).
    pub default_ratio_ema: f64,
    /// On-demand checking account balances by actor (one account per actor).
    pub deposits: BTreeMap<Actor, f64>,
    /// Performing and arrears loans on this bank's books.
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
            reserve_floor: FIDUCIARY_FLOOR_STAGE_148,
            target_reserve_ratio: (FIDUCIARY_FLOOR_STAGE_148 + (1.0 - FIDUCIARY_FLOOR_STAGE_148) * 0.18).clamp(0.0, 1.0),
            auto_reserve_target: true,
            min_capital_ratio: FIDUCIARY_CAPITAL_STAGE_148,
            days_below_floor: 0,
            watched: false,
            fiduciary_created_today: 0.0,
            fiduciary_retired_today: 0.0,
            prev_deposits: 0.0,
            outflow_ema: 0.0,
            deposit_avg_ema: 0.0,
            default_ratio_ema: 0.0,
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
    /// Enables or disables fiduciary money creation on this checking bank.
    /// Existing `fiduciary_outstanding` is preserved when toggling off and
    /// continues to retire on principal repayments. Returns true when applied.
    pub fn set_fiduciary_enabled(&mut self, enabled: bool) -> bool {
        if self.closing || self.is_closed() {
            return false;
        }
        self.fiduciary_enabled = enabled;
        if enabled {
            self.target_reserve_ratio = self.target_reserve_ratio.max(self.reserve_floor).clamp(0.0, 1.0);
        }
        true
    }

    /// # Get Fiduciary Enabled
    ///
    /// Returns whether fiduciary money creation is enabled on this checking bank.
    pub fn get_fiduciary_enabled(&self) -> bool {
        self.fiduciary_enabled
    }

    /// # Get Fiduciary Outstanding
    ///
    /// Returns the ordinary coin created by this bank and not yet retired.
    pub fn get_fiduciary_outstanding(&self) -> f64 {
        self.fiduciary_outstanding.max(0.0)
    }

    /// # Get Reserve Floor
    ///
    /// Returns this checking bank's effective reserve floor (0..=1).
    pub fn get_reserve_floor(&self) -> f64 {
        self.reserve_floor.clamp(0.0, 1.0)
    }

    /// # Get Target Reserve Ratio
    ///
    /// Returns this checking bank's target reserve ratio, always at or above
    /// `reserve_floor`.
    pub fn get_target_reserve_ratio(&self) -> f64 {
        self.target_reserve_ratio.max(self.reserve_floor).clamp(0.0, 1.0)
    }

    /// # Set Target Reserve Ratio
    ///
    /// Sets this checking bank's target reserve ratio, clamped to `reserve_floor..=1.0`.
    pub fn set_target_reserve_ratio(&mut self, ratio: f64) {
        if ratio.is_finite() {
            self.target_reserve_ratio = ratio.clamp(self.get_reserve_floor(), 1.0);
        }
    }

    /// # Get Auto Reserve Target
    ///
    /// Returns whether this checking bank automatically seeks its risk-based reserve target.
    pub fn get_auto_reserve_target(&self) -> bool {
        self.auto_reserve_target
    }

    /// # Set Auto Reserve Target
    ///
    /// Enables or disables automatic reserve-target seeking.
    pub fn set_auto_reserve_target(&mut self, auto: bool) {
        self.auto_reserve_target = auto;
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
            let free = (cash - self.required_reserves()).max(0.0);
            if total > 0.0 && total <= free {
                for bal in self.deposits.values_mut() {
                    if bal.is_finite() && *bal > 0.0 {
                        *bal += *bal * rate;
                    }
                }
                self.day_net -= total;
            } else if total > free && self.auto_rates {
                // Never create coin for deposit interest; lower rate instead.
                self.deposit_rate = (self.deposit_rate - BANK_RATE_STEP).max(0.0);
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

    /// # Risk Weighted Assets
    ///
    /// Total risk-weighted assets for capital-ratio checks (loans weighted 1.0).
    pub fn risk_weighted_assets(&self) -> f64 {
        self.total_loans()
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

    /// # Reserve Liabilities
    ///
    /// Denominator of this checking bank's reserve ratio: checking deposits
    /// plus outstanding fiduciary credit when fiduciary is enabled (or has
    /// remaining fiduciary credit to retire).
    pub fn reserve_liabilities(&self) -> f64 {
        if self.fiduciary_enabled || self.fiduciary_outstanding > BANK_MIN_AMOUNT {
            self.total_deposits() + self.get_fiduciary_outstanding()
        } else {
            self.total_deposits()
        }
    }

    /// # Actual Reserve Ratio
    ///
    /// Held coin divided by reserve liabilities, or 1.0 when liabilities are 0.
    pub fn actual_reserve_ratio(&self, cash: f64) -> f64 {
        let liab = self.reserve_liabilities();
        if liab <= BANK_MIN_AMOUNT {
            return 1.0;
        }
        let cash = if cash.is_finite() { cash.max(0.0) } else { 0.0 };
        (cash / liab).max(0.0)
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
    /// Minimum coin required to back this bank's obligations. With fiduciary
    /// off, checking deposits remain 100% backed by coin. With fiduciary on,
    /// required coin is `reserve_floor * (deposits + fiduciary_outstanding)`
    /// plus net settlement and interbank obligations.
    pub fn required_reserves(&self) -> f64 {
        let backing = if self.fiduciary_enabled {
            self.reserve_liabilities() * self.get_reserve_floor()
        } else {
            self.total_deposits()
        };
        backing + self.total_net_due() + self.total_interbank_due()
    }

    /// # Target Reserves
    ///
    /// Coin desired to meet this bank's own `target_reserve_ratio` plus
    /// settlement and interbank obligations.
    pub fn target_reserves(&self) -> f64 {
        let backing = if self.fiduciary_enabled {
            self.reserve_liabilities() * self.get_target_reserve_ratio()
        } else {
            self.total_deposits()
        };
        backing + self.total_net_due() + self.total_interbank_due()
    }

    /// # Is Reserve Short
    ///
    /// Whether [cash] falls short of required reserves by more than
    /// [tolerance_ratio] of those reserves. The tolerance is at least
    /// BANK_MIN_AMOUNT.
    pub fn is_reserve_short(&self, cash: f64, tolerance_ratio: f64) -> bool {
        let required = self.required_reserves();
        if required <= BANK_MIN_AMOUNT {
            return false;
        }
        let tolerance = (required * tolerance_ratio.clamp(0.0, 1.0)).max(BANK_MIN_AMOUNT);
        cash + tolerance < required
    }

    /// # Reserve Need
    ///
    /// Host coin shielded from owner wages, dividends, and non-bank spending.
    /// For a non-fiduciary checking bank, shields 100% of checking deposits
    /// plus buffer and interbank obligations. For a fiduciary checking bank,
    /// shields target reserves plus interbank obligations and halts owner
    /// distributions while below the reserve floor or capital payout buffer.
        pub fn reserve_need(&self, cash: f64) -> f64 {
        let need = self.operating_reserve_need(cash);
        if self.closing && self.has_outstanding_fiduciary() && cash.is_finite() && cash > 0.0 {
            return need.max(self.get_fiduciary_outstanding().min(cash));
        }
        need
    }

    /// # Operating Reserve Need
    ///
    /// Coin shielded by this checking bank's reserve and deposit rules from
    /// [cash], before any additional shield for closure.
    fn operating_reserve_need(&self, cash: f64) -> f64 {
        if self.is_closed() {
            return 0.0;
        }
        let cash = if cash.is_finite() { cash.max(0.0) } else { 0.0 };
        if self.fiduciary_enabled {
            if cash + BANK_MIN_AMOUNT < self.required_reserves() {
                return cash;
            }
            let rwa = self.risk_weighted_assets();
            let payout_cap = rwa * (self.min_capital_ratio + 0.03);
            let eq = self.equity(cash);
            if rwa > BANK_MIN_AMOUNT && eq <= payout_cap {
                return cash;
            }
            let max_distributable = if rwa > BANK_MIN_AMOUNT {
                (eq - payout_cap).max(0.0)
            } else {
                cash
            };
            let target_shield = self.target_reserves()
                + self.total_deposits() * BANK_RESERVE_BUFFER
                + if self.enabled && !self.closing { BANK_VIABLE_CAPITAL } else { 0.0 };
            let cap_shield = (cash - max_distributable).max(0.0);
            return target_shield.max(cap_shield).min(cash);
        }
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

    /// # Fiduciary Lending Capacity
    ///
    /// Remaining new fiduciary credit this checking bank may create today,
    /// taking the minimum of reserve capacity (omitted at 0% target), capital
    /// capacity, and daily growth capacity, scaled by clerical fulfillment.
    /// Returns 0 when fiduciary is off, closed, or below the reserve floor.
    pub fn fiduciary_lending_capacity(&self, cash: f64, cfg: &FinanceConfig) -> f64 {
        if !self.enabled || self.closing || !self.fiduciary_enabled || !cash.is_finite() {
            return 0.0;
        }
        let cash = cash.max(0.0);
        if cash + BANK_MIN_AMOUNT < self.required_reserves() {
            return 0.0;
        }
        let target = self.get_target_reserve_ratio();
        let obligations = self.total_deposits()
            + self.get_fiduciary_outstanding()
            + self.total_net_due()
            + self.total_interbank_due();
        let reserve_cap = if target <= 0.0 {
            f64::INFINITY
        } else {
            (cash / target - obligations).max(0.0)
        };
        let eq = self.equity(cash).max(0.0);
        let req_cap = self.min_capital_ratio.max(0.01);
        let capital_cap = (eq / req_cap - self.risk_weighted_assets()).max(0.0);
        let growth_limit = (cfg.fiduciary_daily_equity_growth_ratio * eq)
            .max(cfg.fiduciary_daily_liability_growth_ratio * self.reserve_liabilities().max(BANK_VIABLE_CAPITAL));
        let growth_cap = (growth_limit - self.fiduciary_created_today.max(0.0)).max(0.0);
        let raw = reserve_cap.min(capital_cap).min(growth_cap);
        if !raw.is_finite() || raw <= 0.0 {
            return 0.0;
        }
        raw * self.clerical_fulfillment.clamp(0.0, 1.0)
    }

    /// # Borrower Exposure
    ///
    /// Total remaining loan principal this checking bank holds against [borrower].
    pub fn borrower_exposure(&self, borrower: Actor) -> f64 {
        self.loans
            .iter()
            .filter(|l| l.borrower == borrower)
            .map(|l| l.principal.max(0.0))
            .sum()
    }

    /// # Single Borrower Room
    ///
    /// Remaining fiduciary loan room for [borrower], capped at
    /// `fiduciary_single_borrower_equity_ratio` of positive bank equity.
    pub fn single_borrower_room(&self, cash: f64, borrower: Actor, cfg: &FinanceConfig) -> f64 {
        let eq = self.equity(cash).max(0.0);
        (eq * cfg.fiduciary_single_borrower_equity_ratio - self.borrower_exposure(borrower)).max(0.0)
    }

    /// # Equity
    ///
    /// Net worth of the checking bank:
    /// `cash + loans - deposits - fiduciary_outstanding - net_due - interbank_due`.
    pub fn equity(&self, cash: f64) -> f64 {
        let cash = if cash.is_finite() { cash.max(0.0) } else { 0.0 };
        cash + self.total_loans()
            - self.total_deposits()
            - self.get_fiduciary_outstanding()
            - self.total_net_due()
            - self.total_interbank_due()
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

    /// # Desired Reserve Target
    ///
    /// Computes this bank's desired reserve target at or above `reserve_floor`
    /// from its host personality [aggression] (in -1..=1) and current status
    /// (arrears, recent net outflows, and capital tightness).
    pub fn desired_reserve_target(&self, aggression: f64, cash: f64, cfg: &FinanceConfig) -> f64 {
        let floor = self.get_reserve_floor();
        let agg = if aggression.is_finite() { aggression.clamp(-1.0, 1.0) } else { 0.0 };
        let base_margin = if agg >= 0.0 {
            cfg.reserve_margin_neutral + (cfg.reserve_margin_aggressive - cfg.reserve_margin_neutral) * agg
        } else {
            cfg.reserve_margin_neutral + (cfg.reserve_margin_cautious - cfg.reserve_margin_neutral) * (-agg)
        };
        let outflow_ratio = (self.outflow_ema / self.deposit_avg_ema.max(1.0)).clamp(0.0, 1.0);
        let rwa = self.risk_weighted_assets();
        let cap_ratio = if rwa > BANK_MIN_AMOUNT { self.equity(cash) / rwa } else { 1.0 };
        let cap_bump = if cap_ratio < self.min_capital_ratio + 0.04 { 0.10 } else { 0.0 };
        let status_bump = 0.15 * self.arrears_share() + 0.10 * outflow_ratio + cap_bump;
        let margin = (base_margin + status_bump).clamp(0.0, 1.0);
        (floor + (1.0 - floor) * margin).clamp(floor, 1.0)
    }

    /// # Review Reserve Target
    ///
    /// Moves `target_reserve_ratio` toward `desired_reserve_target` by at most
    /// `reserve_target_max_step`, always raising immediately if `reserve_floor`
    /// rose above the current target.
    pub fn review_reserve_target(&mut self, aggression: f64, cash: f64, cfg: &FinanceConfig) {
        let floor = self.get_reserve_floor();
        if self.target_reserve_ratio < floor {
            self.target_reserve_ratio = floor;
        }
        if !self.auto_reserve_target || !self.enabled || self.closing {
            return;
        }
        let desired = self.desired_reserve_target(aggression, cash, cfg);
        let step = cfg.reserve_target_max_step.clamp(0.0, 1.0);
        let delta = (desired - self.target_reserve_ratio).clamp(-step, step);
        self.target_reserve_ratio = (self.target_reserve_ratio + delta).clamp(floor, 1.0);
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

    /// # Has Outstanding Fiduciary Credit
    ///
    /// Whether any created fiduciary coin of this checking bank remains
    /// unretired. Removal of the bank record waits until this is false.
    pub fn has_outstanding_fiduciary(&self) -> bool {
        self.get_fiduciary_outstanding() > 0.0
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
    /// Convenience wrapper adjusting rates with default finance config.
    pub fn adjust_rates(&mut self, cash: f64) {
        self.adjust_rates_with_config(cash, &FinanceConfig::default());
    }

    /// # Adjust Rates With Config
    ///
    /// Adjusts deposit and loan rates separately from reserve targets:
    /// deposit rate balances funding need against loan income, and loan rate
    /// moves gradually toward `deposit_rate + operating_spread + outflow_premium + risk_premium`.
    /// Does nothing when `auto_rates` is false or the bank is closed.
    pub fn adjust_rates_with_config(&mut self, cash: f64, cfg: &FinanceConfig) {
        if !self.auto_rates || !self.enabled || self.closing {
            return;
        }
        let deposits = self.total_deposits();
        let loans = self.total_loans();
        let outflow_ratio = (self.outflow_ema / self.deposit_avg_ema.max(1.0)).clamp(0.0, 1.0);

        // 1. Deposit rate (only raised when bank wants funding and can afford it).
        if self.fiduciary_enabled {
            let actual_rr = self.actual_reserve_ratio(cash);
            let target_rr = self.get_target_reserve_ratio();
            let wants_funding = actual_rr < target_rr || outflow_ratio > 0.05;
            let excess_funding = actual_rr > target_rr + 0.10 && outflow_ratio < 0.01;
            let max_affordable = if deposits > BANK_MIN_AMOUNT && loans > BANK_MIN_AMOUNT {
                ((loans * self.loan_rate * 0.5) / deposits).clamp(0.0, BANK_INITIAL_DEPOSIT_RATE)
            } else {
                0.0
            };
            if wants_funding && max_affordable > self.deposit_rate {
                self.deposit_rate = (self.deposit_rate + BANK_RATE_STEP * 0.25).min(max_affordable);
            } else if excess_funding || max_affordable <= BANK_MIN_AMOUNT {
                self.deposit_rate = (self.deposit_rate - BANK_RATE_STEP * 0.25).max(0.0);
            }
            self.deposit_rate = self.deposit_rate.clamp(0.0, max_affordable);
        }

        // 2. Loan rate: deposit_rate + operating spread + outflow premium + risk premium.
        let outflow_premium = cfg.fiduciary_outflow_premium_max * outflow_ratio;
        let default_premium = (cfg.fiduciary_default_risk_mult * self.default_ratio_ema)
            .clamp(0.0, cfg.fiduciary_default_risk_cap);
        let rwa = self.risk_weighted_assets();
        let cap_ratio = if rwa > BANK_MIN_AMOUNT { self.equity(cash) / rwa } else { 1.0 };
        let cap_proximity = ((self.min_capital_ratio + 0.05 - cap_ratio) / 0.05).clamp(0.0, 1.0);
        let cap_premium = cfg.fiduciary_capital_risk_premium_max * cap_proximity;
        let risk_premium = cfg.fiduciary_base_risk_premium + default_premium + cap_premium;

        let floor_rate = (self.deposit_rate + cfg.fiduciary_min_loan_spread).max(BANK_MIN_LOAN_RATE);
        let target_rate = if self.fiduciary_enabled {
            (self.deposit_rate + cfg.fiduciary_operating_spread + outflow_premium + risk_premium).max(floor_rate)
        } else {
            let free = self.lendable_cash(cash);
            let mut r = self.loan_rate;
            if self.arrears_share() > 0.10 {
                r += BANK_RATE_STEP;
            } else if free > loans * 0.5 && free > BANK_VIABLE_CAPITAL {
                r -= BANK_RATE_STEP * 0.5;
            } else if free < BANK_VIABLE_CAPITAL * 0.5 && loans > BANK_MIN_AMOUNT {
                r += BANK_RATE_STEP * 0.5;
            }
            r.max(floor_rate)
        };
        let delta = (target_rate - self.loan_rate).clamp(-BANK_RATE_STEP, BANK_RATE_STEP);
        self.loan_rate = (self.loan_rate + delta).max(floor_rate);
    }

    /// # Quote Loan Rate
    ///
    /// Computes the daily loan rate offered to a specific borrower by applying
    /// [affinity_mult] (clamped to 0.75..=1.5) and a small surcharge when the
    /// borrower already has arrears.
    pub fn quote_loan_rate(&self, affinity_mult: f64, borrower_has_arrears: bool) -> f64 {
        let mult = if affinity_mult.is_finite() { affinity_mult.clamp(0.75, 1.5) } else { 1.0 };
        let surcharge = if borrower_has_arrears { 0.0004 } else { 0.0 };
        (self.loan_rate * mult + surcharge).max(BANK_MIN_LOAN_RATE)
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
            "checking deposits {:.1} ({}), fid {:.1}, loans {:.1} ({}), floor {:.0}%/tgt {:.0}%, net due {:.1}, transfers {}, loan rate {:.3}%, net {:+.3}/day",
            self.total_deposits(),
            self.deposits.len(),
            self.get_fiduciary_outstanding(),
            self.total_loans(),
            self.loans.len(),
            self.get_reserve_floor() * 100.0,
            self.get_target_reserve_ratio() * 100.0,
            self.total_net_due() + self.total_interbank_due(),
            self.transfers_today,
            self.loan_rate * 100.0,
            self.day_net,
        )
    }
}
