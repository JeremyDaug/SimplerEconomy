//! Basic banking economic module: deposits, fractional-reserve lending,
//! rate adjustment, and sovereign bond pricing.
//!
//! # How banking works
//!
//! A bank is a [`Firm`] carrying a [`Bank`] module. Depositor coin sits in the
//! firm's own property (no sub-wallets). `deposits`, `loans` and
//! `pending_withdrawals` are book claims on it. Every coin move is a 1-to-1
//! transfer between listed actors, so banking never mints or destroys coin.
//! [`Bank::reserve_need`] shields 1.05 x deposits from `pay_owners` so depositor
//! coin is never paid out as dividends. The day runs in
//! `bank_phase::run_bank_phase`, after the market phase and before border trade:
//!
//! 1. **Withdrawals.** Queued requests come first, then new ones. A pop below
//!    1.5 days of basic needs, or a firm below its reserve + line fund + plan
//!    fund + day cost, asks for its shortfall (urgent, always honoured first).
//!    Separately, a depositor leaves over a low rate once `deposit_rate` is
//!    under 0.75 x its minimum rate (or at a zero rate), pulling 20% of its
//!    balance a day (35% at a zero rate, all of it at 1 coin or less). If the
//!    day's requests exceed bank cash the bank pays pro rata and carries the
//!    rest in `pending_withdrawals`.
//!    **Early paydown** (step 1b, before deposits). A borrower with spare coin
//!    repays loan principal early rather than depositing it at a lower rate.
//!    Spare is what a deposit would use: a pop's holding above 3 days of basic
//!    needs, a firm's above 1.5 x reserve target + line fund + plan fund + module
//!    reserve. The share it spends is `((0.5 - aggression) / 1.5) x 0.75`
//!    ([`early_paydown_share`]): 75% for the most conservative actor, 25% for a
//!    neutral one, nothing from aggression 0.5 up. It is spread over all its
//!    loans, highest `rate` first (ties to the lower bank id), coin moving
//!    borrower -> bank. A loan paid off leaves the book; a part-paid one keeps
//!    its scheduled payment, so it clears early. Counted in
//!    `BankStats::loans_repaid` and `BankStats::early_repayments`.
//! 2. **Deposits.** Pops keep 3 days of basic needs and deposit half the
//!    excess. Non-bank firms keep 1.5 x reserve target + line fund + plan fund
//!    + module reserve and deposit half the excess. An actor deposits only where
//!    `deposit_rate >= its minimum` ([`pop_min_deposit_rate`]: 0.0001–0.0008 from
//!    time preference and aggression, neutral 0.00025. [`firm_min_deposit_rate`]:
//!    0.0001–0.0006 from aggression), highest rate first, skipping banks with
//!    queued withdrawals. The gap between the deposit threshold (1.0 x minimum)
//!    and the leave threshold (0.75 x) is the hysteresis band. A bank accepts
//!    deposits only up to [`Bank::deposit_room`]: a seed pool of
//!    `max(2 x equity, 40)`, or once lending, the lower of `earning_assets /
//!    0.6` and the deposits whose interest 80% of earning-asset income covers.
//!    Earning assets are loans plus held sovereign bonds.
//! 3. **Repayment and default.** Each loan is level-payment amortized over 30
//!    days, `P r / (1 - (1 + r)^-30)`. Each day the bank pulls up to the
//!    payment (interest first, then principal). A short day adds to `arrears`
//!    and a full payment resets it. After 10 missed days the remaining
//!    principal is written off as a bank loss (no coin moves).
//! 4. **New loans.** A bank can lend only cash above
//!    `deposits x (reserve 0.25 + buffer 0.05) + pending withdrawals`
//!    ([`Bank::lendable_cash`]) times its overhead fulfillment (see
//!    **Overhead** below), and one loan is at most 25% of that.
//!    Borrowers go to the cheapest `loan_rate` first, with total debt across
//!    banks capped. Firms short of `max(reserve target, 2 x day cost)` borrow up
//!    to 3 x `max(day cost, 5)` of total debt (minimum loan 1). Pops short of a
//!    day of basic needs borrow up to 5 days of needs (minimum loan 0.5). This
//!    is consumption and working-capital credit (`LoanKind::WorkingCapital`).
//!    Those borrowers do not compare the rate with a return or with cutting
//!    consumption. Investment loans are the exception, see **Investment
//!    borrowing** below. Investment debt does not count against the
//!    working-capital cap.
//! 5. **Deposit interest.** Paid in cash from cash above required reserves
//!    (25% of deposits). When cash is short it is capitalized into balances
//!    instead, never minted.
//! 6. **Rates and streaks.** [`Bank::adjust_rates`] moves rates by
//!    `BANK_RATE_STEP` (0.00005): queued withdrawals or thin reserves raise
//!    both rates (loan rate a full step with queued withdrawals, half a step
//!    for thin reserves), a bank near its deposit capacity cuts `deposit_rate`
//!    a step (down to 0, the "please withdraw" signal), a bank well under
//!    capacity with earning assets courts deposits back up to the initial
//!    rate, and idle cash cuts both. Arrears raise the loan rate only when
//!    more than 10% of principal is late, and with no pressure the loan rate
//!    relaxes toward the initial 0.0015. There are no upper ceilings.
//!    The floors are `deposit_rate >= 0`, `loan_rate >= max(deposit_rate +
//!    0.0004, 0.0005)`, and non-finite values reset to the initial rates.
//!
//! **Overhead.** A bank needs clerical work (good 110, `clerical_work`) to run
//! its books. Paper is not demanded directly: it is an optional booster of the
//! clerical work process. [`Bank::overhead_need`] gives
//! the day's need: `clerical = 0.1 + 0.002 x accounts + 0.01 x sqrt(deposits +
//! loan principal)` units (accounts are depositors plus loans). In the market phase a bank bids for the units it is short
//! of, whole units at up to 2 x market price (`Bank::overhead_orders`),
//! shows the demand on the day's book at the market price (so an unmet bid
//! does not push the price up), and spends only cash above required reserves
//! and queued withdrawals and never more than its own equity
//! ([`Bank::overhead_budget`]), so it never spends depositor principal. The
//! coin paid comes off the day's net (`day_net`, `BankStats::overhead_spent`).
//! Clerical work rots overnight but is bought in whole units, so unused
//! fractions carry over as `clerical_credit` instead of being thrown away
//! (without that, small banks paid for 2-3 times what they used and closed).
//! At the start of the bank day the bank uses what it holds. Its
//! `fulfillment` is the share of its clerical work met, at least
//! `BANK_MIN_OVERHEAD_CAPACITY` (0.25, a bootstrap floor, as supply of both
//! goods is thin early on), and it scales new loan origination. Deposits are
//! deliberately not throttled: a deposit throttle (tried at floors of 0.25 and
//! 0.5) left banks lending against deposits they could not grow, which
//! drove both rates up a step every day until the spread was gone and banks
//! closed. The goods are looked up by name, and a world without them has no
//! overhead. [`Bank::founding_terms`] takes the expected daily cost of the
//! entrant's overhead off its expected profit at current prices.
//!
//! **Investment borrowing.** A firm may borrow to fund a planned expansion
//! instead of only to cover a shortfall. The expansion is a new production line
//! added in `PlayState::add_firm_lines`, which a firm pays for from its free
//! profit surplus or its owner pays for into `Firm::line_fund`. With neither
//! available, a firm that made a profit today, has a positive smoothed profit
//! and is above its reserve target may borrow the gap
//! (`cost - max(self-funded spare, 0)`, at least 1) from the cheapest bank that
//! can lend all of it (see [`investment_offer`]). It borrows only if the line's
//! expected profit a day covers the loan's level daily payment (60-day
//! amortization, `LOAN_INVESTMENT_TERM_DAYS`) times a safety margin of
//! `1.5 - 0.5 x aggression`: 1.0 for the most aggressive firm, 2.0 for the most
//! passive, and a firm at or under aggression -0.75 never borrows to invest. A
//! dearer `loan_rate` raises the payment and so closes the gate; the rate is not
//! otherwise negotiated. Investment principal across all banks is capped at
//! `10 x max(day cost, 5)`, apart from the 3 x working-capital cap, and one
//! loan is at most 25% of the bank's lendable cash like any other. The coin
//! moves bank -> firm and the same amount is added to `Firm::line_fund`, the
//! earmark that keeps it out of dividends, deposits and withdrawals until the
//! new line has spent it (the earmark is a claim on the firm's coin, not extra
//! coin). The bank books a [`Loan`] of kind `LoanKind::Investment` and counts it
//! in `BankStats::investment_loans_originated`; repayment, arrears and
//! write-off are the same as any loan. **Boosted lines.** A firm that made a
//! profit, is above its reserve, is not a bank, has aggression above -0.75 and
//! faces unmet demand of at least 1.5 runs of the line may open it at 1.5x to
//! 2x its usual starting target ([`line_boost`]: aim `1.5 + 0.5 x aggression`
//! for aggression above 0, capped by demand in runs and 2.0), after checking the
//! larger inputs are obtainable. It borrows the boosted cost beyond what it has
//! for the line (its spare, plus the owner's payment when the owner pays in,
//! counted once) on the same return gate with the boosted margin. If the loan
//! is refused it opens the usual 1x line (with the usual loan if it was
//! bank-funded). Boosted lines are counted in `BankStats::boosted_lines` and
//! `boost_sum`. Pops do not borrow to found firms: the
//! new firm has no profit record yet, so the loan would rest on the founder's
//! income, which is consumption-credit risk. See `econ_module/investment.rs`.
//!
//! **Bonds and foreign debt.** [`Bank::bond_rate`] is
//! `0.85 x loan_rate`, at least `deposit_rate + 0.0002`. When the nation has a
//! shortfall within its debt cap it borrows from the cheaper of the cheapest
//! domestic bank (bank cash above lendable cash, transferred as real coin and
//! recorded in `Nation.bonds`) and its dynamic foreign rate (`foreign_debt`,
//! entering and leaving through `border_in`/`border_out`), then the other,
//! and only then prints fiat debt. A sovereign default writes off bonds as
//! bank losses.
//!
//! **Founding and closing.** [`Bank::founding_terms`] scores a bank as a
//! candidate beside processes and merchants in `found_once`. There is no cap on
//! the number of banks. A new one needs spare coin, credit demand that existing
//! banks' idle lendable cash does not already cover, existing banks averaging
//! a positive return, and an expected profit above a return hurdle on its
//! startup batch (see that function for the exact rule). A bank closes after
//! 40 idle days with no obligations, 30 consecutive loss days, or 30 days below
//! viable equity (20 coin). On closure depositors are paid pro rata out of
//! cash, remaining loans are cleared, and its bonds are dropped before shares
//! are liquidated. A dying borrower's deposit is returned and its loans
//! recovered first. Merged pops migrate their records and pruned pops are
//! written off. Pops' deposits are cached in `Pop::bank_deposits` each day and
//! count toward their savings targets and `effective_savings`.

use std::collections::{BTreeMap};
use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::pop::Pop;

use super::constants::{
    BANK_BASE_CLERICAL, BANK_CLERICAL_PER_ACCOUNT, BANK_CLERICAL_PER_SQRT_BOOK,
    BANK_OVERHEAD_PRICE_MULT, BANK_ACTOR_MIN_RATE_FLOOR, BANK_ARREARS_RATE_SHARE, BANK_BOND_RATE_DISCOUNT, BANK_DEFAULT_RESERVE_RATIO,
    BANK_DEPOSIT_FULL_SHARE, BANK_DEPOSIT_WANT_SHARE, BANK_FIRM_AGGRESSIVE_MIN_RATE,
    BANK_FIRM_PASSIVE_MIN_RATE, BANK_INTEREST_COVER, BANK_POP_MAX_MIN_RATE,
    BANK_POP_NEUTRAL_MIN_RATE, BANK_SEED_DEPOSIT_MIN, BANK_SEED_DEPOSIT_MULT,
    BANK_TARGET_UTILIZATION, BANK_IDLE_CLOSE_DAYS,
    BANK_FOUNDING_MIN_RETURN, BANK_INITIAL_DEPOSIT_RATE, BANK_INITIAL_LOAN_RATE, BANK_LIQUIDITY_BUFFER,
    BANK_LOSS_CLOSE_DAYS, BANK_MIN_AMOUNT,
    BANK_MIN_CAPITAL_DAYS, BANK_MIN_DEPOSIT_RATE, BANK_MIN_LOAN_RATE, BANK_MIN_SPREAD,
    BANK_POP_DEPOSIT_BUFFER_DAYS, BANK_RATE_STEP, BANK_RESERVE_BUFFER, BANK_VIABLE_CAPITAL,
};
use super::domestic_merchant::{BuyOrder, FoundingTerms};
use crate::game::factuals::Factuals;

/// What a loan was lent for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoanKind {
    /// Short-term credit to cover a shortfall: pop consumption and firm
    /// working capital, amortized over `LOAN_DEFAULT_TERM_DAYS`.
    #[default]
    WorkingCapital,
    /// Funds a firm's planned expansion, amortized over the longer
    /// `LOAN_INVESTMENT_TERM_DAYS`, see [`super::investment`].
    Investment,
}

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
    /// What the loan was lent for.
    pub kind: LoanKind,
    /// Fiduciary credit this loan carried when sold by a closing bank, not yet retired.
    pub transferred_fiduciary: f64,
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
            kind: LoanKind::WorkingCapital,
            transferred_fiduciary: 0.0,
        }
    }

    /// # Transferred Fiduciary Due
    ///
    /// Fiduciary credit to retire after [paid_principal] was collected on
    /// this loan, whose current principal already excludes that payment.
    /// The whole remainder is due when the loan is fully repaid.
    pub fn transferred_fiduciary_due(&self, paid_principal: f64) -> f64 {
        let before = self.principal.max(0.0) + paid_principal.max(0.0);
        if self.transferred_fiduciary <= 0.0 || paid_principal <= 0.0 || before <= 0.0 {
            return 0.0;
        }
        if self.principal <= BANK_MIN_AMOUNT {
            return self.transferred_fiduciary;
        }
        (self.transferred_fiduciary * paid_principal / before).min(self.transferred_fiduciary)
    }

    /// Creates an investment loan, see [`LoanKind::Investment`].
    pub fn investment(borrower: Actor, principal: f64, rate: f64, term_days: u32) -> Self {
        Self { kind: LoanKind::Investment, ..Self::new(borrower, principal, rate, term_days) }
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
    /// Of `loans_originated`, the principal of investment loans.
    pub investment_loans_originated: f64,
    /// Number of investment loans originated.
    pub investment_loan_count: u32,
    /// Investment loans that funded a boosted line (a line opened at
    /// `LOAN_LINE_BOOST_MIN` to `LOAN_LINE_BOOST_MAX` x the usual target).
    pub boosted_lines: u32,
    /// Sum of the boost multipliers of those lines, for the average.
    pub boost_sum: f64,
    /// Loan principal repaid early by borrowers with spare coin (also counted
    /// in `loans_repaid`).
    pub early_repayments: f64,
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
    /// Total coin spent on clerical work (booked against daily net).
    pub overhead_spent: f64,
    /// Total units of clerical work consumed.
    pub clerical_consumed: f64,
    /// Sum of each day's overhead fulfillment, for the average.
    pub fulfillment_sum: f64,
    /// Days overhead was settled.
    pub fulfillment_days: u32,
}

/// Basic banking economic module hosted on a [`Firm`].
///
/// Depositor coin sits physically inside the host firm's property (no
/// sub-wallets), while `deposits`, `loans`, and `pending_withdrawals` track
/// each counterparty's book claim.
#[derive(Debug, Clone)]
pub struct Bank {
    /// Whether this bank accepts new deposits and originates new loans.
    pub enabled: bool,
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
    /// Consecutive days deposits plus loans stayed tiny relative to upkeep.
    pub tiny_days: u32,
    /// Consecutive days with negative `day_net`.
    pub loss_days: u32,
    /// Consecutive days with own equity below [`BANK_VIABLE_CAPITAL`].
    pub low_capital_days: u32,
    /// Coin paid today for clerical work in the market phase, booked
    /// against `day_net` when the bank phase settles overhead.
    pub overhead_paid_today: f64,
    /// Units of clerical work bought and not yet used. Clerical work is bought
    /// in whole units but needed in fractions, so what a day does not use
    /// carries over to the next day's need instead of being thrown away.
    pub clerical_credit: f64,
    /// Share of capacity (`BANK_MIN_OVERHEAD_CAPACITY`..=1) the bank could run
    /// at today given the clerical work it got. Throttles new
    /// loan origination, not deposits.
    pub fulfillment: f64,
    /// When true, a player-controlled bank adjusts deposit and loan rates
    /// with the same daily logic AI banks use.
    pub rates_auto: bool,
    /// True while this bank is winding down its accounts.
    pub closing: bool,
    /// Day an orderly closure finished, while the closed bank is kept for its grace period.
    pub closed_on: Option<u64>,
    /// True when the module itself was dropped and should be removed once its books are zero.
    pub drop_requested: bool,
    /// Days spent closing.
    pub closing_days: u32,
    /// Turn on which closure last advanced, so later liquidations the same day do not advance it again.
    pub closure_step_turn: u64,
    /// Principal sold to other banks during closure.
    pub loans_sold: f64,
    /// Coin paid to depositors during closure.
    pub deposits_repaid: f64,
    /// Share of deposit claims written off at the end of closure, 0..=1.
    pub haircut: f64,
    /// Note for the player if their deposit was paid or their loan moved.
    pub closure_note: String,
    /// Lifetime telemetry.
    pub stats: BankStats,
    /// Fiduciary credit carried by loans bought from closing fiduciary banks.
    pub fiduciary_outstanding: f64,
    /// Fiduciary coin destroyed by this savings bank's collections, not yet booked to the ledger.
    pub fiduciary_unbooked: f64,
}

impl Default for Bank {
    fn default() -> Self {
        Self::new()
    }
}

impl Bank {
    /// # Get Fiduciary Outstanding
    ///
    /// Returns fiduciary credit this savings bank acquired with purchased
    /// loans and has not retired.
    pub fn get_fiduciary_outstanding(&self) -> f64 {
        self.fiduciary_outstanding.max(0.0)
    }

    /// # Get Deposits
    ///
    /// Returns this savings bank's deposit balances by actor.
    pub fn get_deposits(&self) -> &BTreeMap<crate::game::actor::Actor, f64> {
        &self.deposits
    }

    /// Creates a new bank with default rates and fractional reserve ratio.
    pub fn new() -> Self {
        Self {
            enabled: true,
            deposits: BTreeMap::new(),
            loans: Vec::new(),
            deposit_rate: BANK_INITIAL_DEPOSIT_RATE,
            loan_rate: BANK_INITIAL_LOAN_RATE,
            reserve_ratio: BANK_DEFAULT_RESERVE_RATIO,
            pending_withdrawals: BTreeMap::new(),
            day_net: 0.0,
            ema_profit: 0.0,
            idle_days: 0,
            tiny_days: 0,
            loss_days: 0,
            low_capital_days: 0,
            overhead_paid_today: 0.0,
            clerical_credit: 0.0,
            fulfillment: 1.0,
            rates_auto: false,
            closing: false,
            closed_on: None,
            drop_requested: false,
            closing_days: 0,
            closure_step_turn: u64::MAX,
            loans_sold: 0.0,
            deposits_repaid: 0.0,
            haircut: 0.0,
            closure_note: String::new(),
            stats: BankStats::default(),
            fiduciary_outstanding: 0.0,
            fiduciary_unbooked: 0.0,
        }
    }

    /// Total depositor claims on the bank's books.
    pub fn total_deposits(&self) -> f64 {
        self.deposits.values().copied().filter(|v| *v > 0.0).sum()
    }

    /// Outstanding principal of investment loans on the bank's books.
    pub fn investment_loans(&self) -> f64 {
        self.loans.iter().filter(|l| l.kind == LoanKind::Investment).map(|l| l.principal.max(0.0)).sum()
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

    /// Daily clerical work (units) a bank with `accounts` accounts
    /// and a book of `book` coin needs: a base floor plus a per-account and a
    /// square-root-of-book term.
    pub fn overhead_for(accounts: f64, book: f64) -> f64 {
        BANK_BASE_CLERICAL
            + BANK_CLERICAL_PER_ACCOUNT * accounts.max(0.0)
            + BANK_CLERICAL_PER_SQRT_BOOK * book.max(0.0).sqrt()
    }

    /// Today's clerical work need for this bank's books, see
    /// [`Self::overhead_for`]. Accounts are depositors plus loans, the book is
    /// deposits plus loan principal.
    pub fn overhead_need(&self) -> f64 {
        let accounts = (self.deposits.len() + self.loans.len()) as f64;
        Self::overhead_for(accounts, self.total_deposits() + self.total_loans())
    }

    /// The most coin the bank may spend on overhead today: cash above required
    /// reserves and queued withdrawals, and never more than its own equity,
    /// so it never spends depositor principal.
    pub fn overhead_budget(&self, cash: f64) -> f64 {
        (cash - self.required_reserves() - self.total_pending_withdrawals())
            .max(0.0)
            .min(self.equity(cash, 0.0).max(0.0))
    }

    /// What the bank bids for today in the market phase: clerical work,
    /// whole units short of what it holds (`held`) and its credit, at up to
    /// [`BANK_OVERHEAD_PRICE_MULT`] times the market price, within
    /// [`Self::overhead_budget`]. Empty where the world does not define it.
    pub fn overhead_orders(
        &self,
        cash: f64,
        market: &Market,
        factuals: &Factuals,
        held: &dyn Fn(usize) -> f64,
    ) -> Vec<BuyOrder> {
        let clerical = self.overhead_need();
        let Some(good) = clerical_good(factuals) else { return Vec::new() };
        let budget = self.overhead_budget(cash);
        let max_price = market.price(good) * BANK_OVERHEAD_PRICE_MULT;
        if !(max_price.is_finite() && max_price > 0.0) {
            return Vec::new();
        }
        let have = held(good) + self.clerical_credit;
        let short = (clerical - have).max(0.0).ceil();
        let units = short.min((budget / max_price).floor());
        if units < 1.0 {
            return Vec::new();
        }
        vec![BuyOrder { good, max_price, units }]
    }

    /// Books coin paid for overhead goods in the market phase.
    pub fn record_overhead_buy(&mut self, paid: f64) {
        if paid.is_finite() && paid > 0.0 {
            self.overhead_paid_today += paid;
        }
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
        let deposits = self.total_deposits();
        if self.closing || !self.enabled {
            return 0.0;
        }
        // Do not take deposits the bank cannot use: no earning assets and the
        // seed pool is already filled, or the host no longer holds the deposits.
        if self.total_loans() <= BANK_MIN_AMOUNT && bonds_held <= BANK_MIN_AMOUNT && deposits >= BANK_SEED_DEPOSIT_MIN {
            return 0.0;
        }
        if deposits > BANK_MIN_AMOUNT && cash + 1e-9 < deposits {
            return 0.0;
        }
        (self.deposit_capacity(cash, bonds_held) - deposits).max(0.0)
    }

    /// Daily interest rate this bank requires to buy sovereign bonds.
    /// Priced below private loans (lower risk) while preserving a positive spread
    /// over `deposit_rate`.
    pub fn bond_rate(&self) -> f64 {
        let rate = (self.loan_rate * BANK_BOND_RATE_DISCOUNT)
            .max(self.deposit_rate + BANK_MIN_SPREAD * 0.5)
            .max(BANK_MIN_LOAN_RATE * 0.5);
        if rate.is_finite() {
            rate
        } else {
            BANK_INITIAL_LOAN_RATE * BANK_BOND_RATE_DISCOUNT
        }
    }

    /// Coin the host firm must hold back from `Market::pay_owners` so
    /// depositor funds are never paid out as shareholder dividends.
    pub fn reserve_need(&self, cash: f64) -> f64 {
        if !cash.is_finite() || cash <= 0.0 || self.is_closed() {
            return 0.0;
        }
        let dep_shield = self.total_deposits() * (1.0 + BANK_RESERVE_BUFFER);
        let floor = dep_shield.max(BANK_VIABLE_CAPITAL);
        floor.min(cash)
    }

    /// # Is Closed
    ///
    /// Whether this bank finished an orderly closure and holds no accounts.
    /// Its former reserve belongs to the host firm's general cash.
    pub fn is_closed(&self) -> bool {
        self.closed_on.is_some() && !self.enabled && !self.closing
            && !self.has_unsettled_obligations()
            && self.total_pending_withdrawals() <= BANK_MIN_AMOUNT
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

        if pending > BANK_MIN_AMOUNT {
            // Rate increases are only for liquidity shortfalls from withdrawals.
            self.deposit_rate += BANK_RATE_STEP;
            self.loan_rate += BANK_RATE_STEP;
        } else if deposits > BANK_MIN_AMOUNT && cash < deposits * (self.reserve_ratio + 0.10) {
            // Thin reserves without queued withdrawals ration credit, but do not
            // raise the deposit rate.
            self.loan_rate += BANK_RATE_STEP * 0.5;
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

        // No upper ceilings: rates may rise as far as liquidity pressure pushes
        // them. Only lower floors and a finite-number guard remain.
        if !self.deposit_rate.is_finite() {
            self.deposit_rate = BANK_INITIAL_DEPOSIT_RATE;
        }
        if !self.loan_rate.is_finite() {
            self.loan_rate = BANK_INITIAL_LOAN_RATE;
        }
        self.deposit_rate = self.deposit_rate.max(BANK_MIN_DEPOSIT_RATE);
        let income = self.total_loans().max(0.0) * self.loan_rate.max(0.0) + bonds_held.max(0.0) * self.bond_rate();
        let supported = if deposits > BANK_MIN_AMOUNT && income > 0.0 {
            (income * BANK_INTEREST_COVER / deposits).min(BANK_INITIAL_DEPOSIT_RATE)
        } else if income > 0.0 {
            BANK_INITIAL_DEPOSIT_RATE
        } else {
            0.0
        };
        if self.deposit_rate > supported {
            self.deposit_rate = supported.max(0.0);
        }
        self.deposit_rate = self.deposit_rate.min(BANK_INITIAL_DEPOSIT_RATE.max(supported));
        self.loan_rate = self
            .loan_rate
            .max(self.deposit_rate + BANK_MIN_SPREAD)
            .max(BANK_MIN_LOAN_RATE);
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

    /// Scores founding a new bank in `market`, returning `None` when it is not
    /// viable. There is no cap on the number of banks. The gates are:
    ///
    /// 1. some good has traded (an active market);
    /// 2. spare coin (pops above 3 days of needs, firms above their keep) is at
    ///    least twice [`BANK_VIABLE_CAPITAL`];
    /// 3. there is unmet credit demand: shortfalls against pop needs and firm
    ///    targets, less the `lendable_cash` existing banks already hold idle, is
    ///    at least `BANK_VIABLE_CAPITAL`. Banks with idle lendable cash cover
    ///    the demand, so no new bank is needed;
    /// 4. the existing banks are earning their keep: with live banks, their
    ///    average `ema_profit` must reach [`BANK_FOUNDING_MIN_RETURN`] a day on
    ///    [`BANK_VIABLE_CAPITAL`], so nobody piles into a sector that is losing
    ///    money or barely breaking even;
    /// 5. the entrant clears a return hurdle. Deposits it could win are half
    ///    the spare coin less the deposit room existing banks still have. It
    ///    lends `min(unmet demand, deposits x (1 - reserve ratio))`, funded by
    ///    deposits of `loans / (1 - reserve ratio)`, at the prevailing average
    ///    loan and deposit rates (the initial rates with no banks). Expected
    ///    daily profit is `loans x loan_rate - deposits x deposit_rate` and must
    ///    exceed `batch x BANK_FOUNDING_MIN_RETURN`.
    ///
    /// The terms (that profit over a batch of `max(20, 10% of expected
    /// deposits)`, at most 200) then compete with every other founding
    /// candidate in `found_once` through the usual selection scores, and a
    /// founder must be able to pay the batch.
    pub fn founding_terms(
        market: &Market,
        pops: &HashMap<usize, Pop>,
        firms: &HashMap<usize, Firm>,
        factuals: &Factuals,
    ) -> Option<FoundingTerms> {
        let coin = market.principal()?;
        // Require an active market with observed trade volume before founding a bank.
        if !market.goods.values().any(|g| g.volume > 0.0) {
            return None;
        }
        // What the existing banks already offer: idle lendable cash, deposit
        // room, average earnings and prevailing rates.
        let mut bank_ids: Vec<usize> = firms
            .iter()
            .filter(|(_, f)| !f.is_dead() && f.is_bank())
            .map(|(id, _)| *id)
            .collect();
        bank_ids.sort_unstable();
        let live_banks = bank_ids.len();
        let (mut existing_lendable, mut existing_room, mut ema_sum) = (0.0, 0.0, 0.0);
        let (mut loan_rate_sum, mut deposit_rate_sum) = (0.0, 0.0);
        for id in &bank_ids {
            let firm = &firms[id];
            if let Some(bank) = firm.bank() {
                let cash = firm.holding(coin);
                existing_lendable += bank.lendable_cash(cash);
                existing_room += bank.deposit_room(cash, 0.0);
                ema_sum += bank.ema_profit;
                loan_rate_sum += bank.loan_rate;
                deposit_rate_sum += bank.deposit_rate;
            }
        }

        // Sort IDs for bit-for-bit deterministic float summation.
        let mut pop_ids: Vec<usize> = market.pops.iter().copied().collect();
        pop_ids.sort_unstable();
        let mut firm_ids: Vec<usize> = market.firms.iter().copied().collect();
        firm_ids.sort_unstable();

        // Estimate potential spare coin available for deposits AND real credit demand.
        let mut spare_coin = 0.0;
        let mut borrow_demand = 0.0;
        let (mut borrowers, mut savers) = (0.0_f64, 0.0_f64);
        for id in pop_ids {
            if let Some(pop) = pops.get(&id) {
                let basic = pop.day_savings(market);
                let keep = basic * BANK_POP_DEPOSIT_BUFFER_DAYS;
                let cash = pop.holding(coin);
                spare_coin += (cash - keep).max(0.0);
                if cash > keep {
                    savers += 1.0;
                }
                if basic > BANK_MIN_AMOUNT && cash < basic {
                    borrow_demand += (basic - cash).max(0.0);
                    borrowers += 1.0;
                }
            }
        }
        for id in firm_ids {
            if let Some(firm) = firms.get(&id) {
                if !firm.is_dead() && !firm.is_bank() {
                    let cash = firm.holding(coin);
                    let keep = firm.reserve_target * 1.5 + firm.line_fund + firm.plan.fund;
                    spare_coin += (cash - keep).max(0.0);
                    if cash > keep {
                        savers += 1.0;
                    }
                    let day_cost = firm.day_cost().unwrap_or(0.0);
                    let target = firm.reserve_target.max(day_cost * 2.0);
                    if target > cash {
                        borrow_demand += (target - cash).max(0.0);
                        borrowers += 1.0;
                    }
                }
            }
        }

        // A bank is only viable when there is spare coin to deposit and credit
        // demand the existing banks' idle lendable cash does not already cover.
        let unmet_demand = (borrow_demand - existing_lendable).max(0.0);
        if spare_coin < BANK_VIABLE_CAPITAL * 2.0 || unmet_demand < BANK_VIABLE_CAPITAL {
            return None;
        }
        // Do not pile into a sector that is losing money or barely breaking even.
        if live_banks > 0
            && ema_sum / (live_banks as f64) < BANK_VIABLE_CAPITAL * BANK_FOUNDING_MIN_RETURN
        {
            return None;
        }

        let (loan_rate, deposit_rate) = if live_banks > 0 {
            (loan_rate_sum / live_banks as f64, deposit_rate_sum / live_banks as f64)
        } else {
            (BANK_INITIAL_LOAN_RATE, BANK_INITIAL_DEPOSIT_RATE)
        };
        let reserve_free = 1.0 - BANK_DEFAULT_RESERVE_RATIO;
        let winnable_deposits = (spare_coin * 0.5 - existing_room).max(0.0);
        let expected_loans = unmet_demand.min(winnable_deposits * reserve_free);
        let expected_deposits = expected_loans / reserve_free;
        let interest = expected_loans * loan_rate - expected_deposits * deposit_rate;
        // The entrant also pays for the clerical work its books need
        // at today's market prices: its expected accounts are the share of the
        // borrowers and savers it wins.
        let loan_accounts = borrowers * (expected_loans / borrow_demand.max(BANK_MIN_AMOUNT)).min(1.0);
        let deposit_accounts = savers * (expected_deposits / (spare_coin * 0.5).max(BANK_MIN_AMOUNT)).min(1.0);
        let clerical =
            Self::overhead_for(loan_accounts + deposit_accounts, expected_deposits + expected_loans);
        let overhead = clerical_good(factuals).map_or(0.0, |g| clerical * market.price(g).max(0.0));
        let profit = interest - overhead;
        let batch = (BANK_VIABLE_CAPITAL.max(expected_deposits * 0.1)).min(200.0);
        if profit <= batch * BANK_FOUNDING_MIN_RETURN {
            return None;
        }
        Some(FoundingTerms {
            opportunities: 1,
            batch,
            spend: batch,
            profit,
        })
    }
}

/// The goods id of clerical work by name, [`None`] where the world
/// does not define it (a minimal test world). Lowest id wins a duplicate name.
pub fn clerical_good(factuals: &Factuals) -> Option<usize> {
    factuals.goods.iter().filter(|(_, g)| g.name == "clerical_work").map(|(id, _)| *id).min()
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
