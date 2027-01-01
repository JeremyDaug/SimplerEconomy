//! Tuning knobs for economic modules, see [`super::EconomicModule`].
//!
//! Every number a module reads is named here with what it means, so a tuning
//! pass changes one line and no rule hides in a literal.

// ---------------------------------------------------------------------------
// Shared
// ---------------------------------------------------------------------------

/// Float tolerance for "is there any left" tests on units and coin.
pub const EPS: f64 = 1e-9;

/// The smallest lot a market will move: one whole unit. A smaller remainder is
/// dust, it cannot be offered, see [`crate::game::market::Market::whole_offers`].
pub const MIN_LOT: f64 = 1.0;

/// Share of a module host's capital (cash plus stock at cost) held back from
/// owner payouts as working capital, see
/// [`super::EconomicModule::reserve_need`]. The rest may leave as excess
/// dividend, so owners are paid out of profit and idle float, never out of the
/// stock the module needs to keep trading.
pub const RESERVE_SHARE: f64 = 0.75;

// ---------------------------------------------------------------------------
// Domestic merchant: what it will trade
// ---------------------------------------------------------------------------

/// The fastest a good may rot, a share of the stock a day, and still be stored
/// for a trade. Faster than this and a merchant holding it would lose its
/// margin to spoilage before it could resell.
pub const MAX_DAILY_DECAY: f64 = 0.05;

// ---------------------------------------------------------------------------
// Domestic merchant: the margin it needs
// ---------------------------------------------------------------------------

/// Profit a trade must clear over its carrying costs, as a share of the buy
/// price. A merchant that buys at `p` needs to resell at
/// `p * (1 + carry_hurdle)`, see [`super::DomesticMerchant::carry_hurdle`].
pub const MIN_MARGIN: f64 = 0.06;

/// Days a merchant expects to hold a lot before it resells, used to price the
/// spoilage and storage a trade has to cover. Short, because the merchant
/// buys dips that are expected to recover quickly.
pub const EXPECTED_HOLD_DAYS: f64 = 4.0;

/// Storage and logistics overhead, a share of a unit's value per day held. It
/// is a *hurdle*, not a charge: no coin is spent on it, because coin only
/// leaves a host to a real counterparty. A trade has to be wide enough to have
/// paid for the warehouse and the cart had they existed.
pub const STORAGE_COST_RATE: f64 = 0.0005;

// ---------------------------------------------------------------------------
// Domestic merchant: how much it will hold
// ---------------------------------------------------------------------------

/// Warehouse capacity of one domestic merchant, in bulk, see
/// [`crate::game::good::Good::bulk`] (mass plus 400 times volume). It stops a
/// merchant from cornering the stock of a heavy good with a small purse.
pub const STORAGE_BULK_CAPACITY: f64 = 5_000.0;

/// Most of a merchant's capital (cash plus stock at cost) that may sit in one
/// good, so one bad read of one price cannot take the whole purse.
pub const MAX_GOOD_SHARE: f64 = 0.5;

/// Most of the units on offer in one good a merchant buys in a day, as a share
/// of the posted supply. It keeps the merchant from sweeping a market empty
/// and from paying the whole price move itself.
pub const MAX_SUPPLY_SHARE: f64 = 0.25;

/// Share of each held lot a merchant offers for sale on a day its price
/// clears. Selling in slices lets the market absorb the stock without
/// the merchant dumping its own price.
pub const SELL_SHARE_PER_DAY: f64 = 0.5;

/// Share of the units a merchant bought this morning that it re-offers the
/// same day, see [`super::DomesticMerchant::same_day_plans`]. 1 offers all of
/// them: stock that sells the day it was bought never sleeps in the warehouse,
/// so it cannot rot, and the merchant is a middleman between the cheapest
/// seller and the later buyers (firms, pops, border merchants). Units that do
/// not sell stay held and follow the normal sale plan from tomorrow, so
/// [`SELL_SHARE_PER_DAY`] still governs the carried stock. The ask is never
/// under the lot's cost basis plus [`MIN_MARGIN`].
pub const SAME_DAY_OFFER_SHARE: f64 = 1.0;

// ---------------------------------------------------------------------------
// Domestic merchant: reference prices and stale stock
// ---------------------------------------------------------------------------

/// Smoothing of the per-good reference price, the share of the gap to today's
/// price taken each day. Slow, so a dip reads as a dip for days before the
/// reference follows it down.
pub const REFERENCE_ALPHA: f64 = 0.05;

/// Days a lot may be held before it counts as stale and is run down whatever
/// the price, so stock never freezes in a warehouse.
pub const MAX_HOLD_DAYS: f64 = 20.0;

/// Days over which a stale lot's ask floor falls from cost plus margin to the
/// price floor. The merchant sheds a growing share of the lot each day too.
pub const LIQUIDATION_DAYS: f64 = 10.0;

// ---------------------------------------------------------------------------
// Domestic merchant: when it closes
// ---------------------------------------------------------------------------

/// Days in a row with no trade and no stock before the merchant closes. Long,
/// because a merchant that waits for a dip is not idle for nothing.
pub const IDLE_GRACE_DAYS: u32 = 120;

/// Days in a row of a negative smoothed profit (and a lifetime loss) before a
/// merchant with no stock left closes.
pub const LOSS_GRACE_DAYS: u32 = 120;

/// Smoothing of the daily profit, the share of the gap to today's net taken
/// each day.
pub const PROFIT_ALPHA: f64 = 0.1;

/// The least trading equity, cash plus the held stock at today's prices, that
/// a merchant needs to be worth running, in coin of the principal currency. A
/// merchant under it can only buy a few units a day and every trade is a
/// rounding error, so it is a zombie. About a fifth of a typical founding
/// capital (see [`FOUNDING_CAPITAL_DAYS`]) in the shipped worlds. Counted in
/// coin, so a world with a very different money scale tunes it here.
pub const MIN_VIABLE_EQUITY: f64 = 30.0;

/// Days in a row a merchant's trading equity may stay under
/// [`MIN_VIABLE_EQUITY`] before it closes, whatever stock it still holds. The
/// firm is then liquidated to its owners like any other closed firm, goods
/// and coin both, so nothing is burned. Long enough for a lean patch between
/// a purchase and its sale, short enough that a depleted merchant does not
/// limp along for months.
pub const LOW_CAPITAL_GRACE_DAYS: u32 = 30;

// ---------------------------------------------------------------------------
// Domestic merchant: founding
// ---------------------------------------------------------------------------

/// Most domestic merchants alive at once, however many dips there are. Keeps
/// the world from filling with identical arbitrageurs who would trade away
/// each other's margin.
pub const MAX_DOMESTIC_MERCHANTS: usize = 4;

/// Days of its owner share's basic needs a new domestic merchant is seeded
/// with, the same standard as a border merchant, see
/// [`crate::game::trade::ExternalMarket::merchant_capital_days`].
pub const FOUNDING_CAPITAL_DAYS: f64 = 40.0;

/// Most units of a good a founding scan counts for the first batch, so the
/// batch is a real first trade and not the whole market.
pub const FIRST_BATCH_MAX_UNITS: f64 = 10.0;

/// Share of the founding scan's unit size that does not depend on surplus: a
/// dip with no surplus still counts half, a dip with a full surplus counts in
/// full.
pub const SURPLUS_BASE_SHARE: f64 = 0.5;

/// The salability a domestic merchant is scored with, the middle of the
/// range, as a border merchant is, see
/// [`crate::game::market::selection_scores`].
pub const FOUNDING_SALABILITY: f64 = 0.5;

// ---------------------------------------------------------------------------
// Domestic merchant: storage services
// ---------------------------------------------------------------------------

/// Share of the rot a unit of a storage service saves that a merchant will pay
/// for it, see [`super::DomesticMerchant::storage_orders`]. Under 1, so the
/// merchant keeps a margin on every unit it buys: a unit that costs the whole
/// of what it saves is not worth the trouble.
pub const STORAGE_BID_SHARE: f64 = 0.75;

/// Most nights a merchant counts a durable storage unit's life at when it
/// values it, see [`super::DomesticMerchant::storage_orders`]. A bucket or pot
/// lasts a hundred nights or more, but a merchant that stocks the shelf pays
/// back inside this horizon, not over the whole life, so it does not sink its
/// cash into containers it may not need that long.
pub const PAYBACK_CAP_DAYS: f64 = 30.0;

/// Most of its cash a merchant spends on storage in one day, as a share. A
/// bad read of the stock cannot take the purse that buys the stock.
pub const STORAGE_CASH_SHARE: f64 = 0.25;

/// Share of the stock a merchant expects to still hold overnight before it has
/// seen a day close: the guess that is used until the first night is
/// observed. Half, because most of what a merchant offers sells.
pub const OVERNIGHT_SHARE_INITIAL: f64 = 0.5;

/// Smoothing of the observed overnight share, the part of the gap to the
/// day's share taken each day. The share is the stock left at close over the
/// stock held when storage was bought, so storage is sized to what really
/// survives the day's sales and not to the whole stock.
pub const OVERNIGHT_SHARE_ALPHA: f64 = 0.1;

// ---------------------------------------------------------------------------
// Bank
// ---------------------------------------------------------------------------

/// Minimum coin or claim amount treated as nonzero in banking books.
pub const BANK_MIN_AMOUNT: f64 = 1e-6;

/// Starting daily deposit interest rate (0.05%/day ≈ 2.5% per 50 days).
pub const BANK_INITIAL_DEPOSIT_RATE: f64 = 0.0005;

/// Starting daily loan interest rate (0.15%/day ≈ 7.5% per 50 days).
pub const BANK_INITIAL_LOAN_RATE: f64 = 0.0015;

/// Floor on a bank's daily deposit rate. Zero lets a bank flooded with idle
/// deposits signal "please withdraw": every actor's minimum acceptable rate is
/// strictly positive, so depositors leave at a zero rate.
pub const BANK_MIN_DEPOSIT_RATE: f64 = 0.0;

/// Floor on a bank's daily loan rate.
pub const BANK_MIN_LOAN_RATE: f64 = 0.0005;

/// Minimum spread between a bank's loan rate and deposit rate.
pub const BANK_MIN_SPREAD: f64 = 0.0004;

/// Default fractional reserve ratio held against total deposits.
pub const BANK_DEFAULT_RESERVE_RATIO: f64 = 0.25;

/// Extra buffer on top of deposits shielded by `Bank::reserve_need` so
/// `Market::pay_owners` never pays out depositor funds as dividends.
pub const BANK_RESERVE_BUFFER: f64 = 0.05;

/// Extra liquidity cushion above `reserve_ratio * total_deposits` kept before
/// originating new loans.
pub const BANK_LIQUIDITY_BUFFER: f64 = 0.05;

/// Daily step size for nudging deposit and loan rates in response to reserve
/// tightness or idle liquidity.
pub const BANK_RATE_STEP: f64 = 0.00005;

/// Discount applied to a bank's loan rate when pricing sovereign bonds
/// (sovereign debt carries lower pricing than private loans).
pub const BANK_BOND_RATE_DISCOUNT: f64 = 0.85;

/// A bank's seed deposit capacity as a multiple of its own equity
/// (cash + loans + bonds - deposits), so a brand-new bank with no loans can
/// still take a starter pool of deposits and begin lending.
pub const BANK_SEED_DEPOSIT_MULT: f64 = 2.0;

/// Smallest seed deposit capacity, regardless of equity.
pub const BANK_SEED_DEPOSIT_MIN: f64 = 40.0;

/// Target share of deposits that a bank wants out in earning assets (loans and
/// bonds). Operating deposit capacity is `earning_assets / this`.
pub const BANK_TARGET_UTILIZATION: f64 = 0.6;

/// Share of the bank's daily earning-asset interest that deposit interest may
/// consume when sizing deposit capacity (only applies at a positive deposit rate).
pub const BANK_INTEREST_COVER: f64 = 0.8;

/// Share of deposit capacity above which a bank counts as full and cuts its
/// deposit rate by a full step.
pub const BANK_DEPOSIT_FULL_SHARE: f64 = 0.95;

/// Below this share of deposit capacity a bank with earning assets wants more
/// deposits and nudges its deposit rate back up (to the initial rate at most).
pub const BANK_DEPOSIT_WANT_SHARE: f64 = 0.5;

/// A depositor only leaves because of a low rate once the bank's deposit rate
/// falls below this share of the depositor's minimum rate (it still refuses new
/// deposits anywhere below the minimum itself). The gap keeps a one-step dip
/// from sending everyone who just deposited back out.
pub const BANK_WITHDRAW_HYSTERESIS_MULT: f64 = 0.75;

/// Share of a deposit a rate-triggered withdrawal pulls per day.
pub const BANK_RATE_WITHDRAW_SHARE: f64 = 0.20;

/// Share pulled per day when the bank's deposit rate is zero.
pub const BANK_RATE_WITHDRAW_ZERO_SHARE: f64 = 0.35;

/// A rate-triggered withdrawal takes the whole balance once it is at or under
/// this many coin.
pub const BANK_RATE_WITHDRAW_DUST: f64 = 1.0;

/// Share of loan principal in arrears above which a bank raises its loan rate.
pub const BANK_ARREARS_RATE_SHARE: f64 = 0.10;

/// Lowest daily deposit rate any actor accepts (strictly positive).
pub const BANK_ACTOR_MIN_RATE_FLOOR: f64 = 0.0001;

/// Daily deposit rate a neutral pop (time preference 1, aggression 0) requires.
pub const BANK_POP_NEUTRAL_MIN_RATE: f64 = 0.00025;

/// Highest daily deposit rate a pop can require.
pub const BANK_POP_MAX_MIN_RATE: f64 = 0.0008;

/// Daily deposit rate the most passive firm requires.
pub const BANK_FIRM_PASSIVE_MIN_RATE: f64 = 0.0001;

/// Daily deposit rate the most aggressive firm requires.
pub const BANK_FIRM_AGGRESSIVE_MIN_RATE: f64 = 0.0006;

/// Default amortization term for bank loans, in days.
pub const LOAN_DEFAULT_TERM_DAYS: u32 = 30;

/// Consecutive missed payment days before a bank writes off a loan as a loss.
pub const LOAN_DEFAULT_DAYS: u32 = 10;

/// Maximum firm loan principal as a multiple of daily operating cost.
pub const LOAN_FIRM_MAX_LEVERAGE: f64 = 3.0;

/// Maximum pop loan principal as a multiple of daily basic needs.
pub const LOAN_POP_MAX_DAYS_NEEDS: f64 = 5.0;

/// Maximum share of a bank's lendable cash committed to a single new loan.
pub const LOAN_MAX_SINGLE_SHARE: f64 = 0.25;

/// Amortization term for investment loans, in days (working-capital and
/// consumption loans use [`LOAN_DEFAULT_TERM_DAYS`]).
pub const LOAN_INVESTMENT_TERM_DAYS: u32 = 60;

/// Maximum investment principal a firm may owe, as a multiple of
/// `max(daily operating cost, 5)`. Kept apart from the working-capital cap.
pub const LOAN_INVESTMENT_MAX_LEVERAGE: f64 = 10.0;

/// Smallest funding gap worth an investment loan.
pub const LOAN_INVESTMENT_MIN_AMOUNT: f64 = 1.0;

/// Times its loan payment a neutral (aggression 0) firm needs an expansion's
/// expected daily profit to be before it borrows for it.
pub const LOAN_INVESTMENT_SAFETY_NEUTRAL: f64 = 1.5;

/// How much that safety margin falls per point of aggression: 1.0 at +1 and
/// 2.0 at -1.
pub const LOAN_INVESTMENT_SAFETY_AGGRESSION_SLOPE: f64 = 0.5;

/// A firm with aggression at or under this never borrows to invest and
/// self-funds its expansions.
pub const LOAN_INVESTMENT_MIN_AGGRESSION: f64 = -0.75;

/// Smallest line-target boost: a bank-funded line opens at this multiple of
/// the usual starting target, and only when unmet demand covers it.
pub const LOAN_LINE_BOOST_MIN: f64 = 1.5;

/// Largest line-target boost, reached by an aggressive firm facing demand of
/// two runs or more.
pub const LOAN_LINE_BOOST_MAX: f64 = 2.0;

/// Share of the spare coin the most conservative actor (aggression -1) puts
/// toward early repayment each day; 0 for aggression 0.5 and over.
pub const BANK_EARLY_PAYDOWN_MAX_SHARE: f64 = 0.75;

/// Aggression at and over which an actor prepays nothing.
pub const BANK_EARLY_PAYDOWN_ZERO_AGGRESSION: f64 = 0.5;

/// Aggression span (from -1 up to the zero point) the prepayment share falls over.
pub const BANK_EARLY_PAYDOWN_SPAN: f64 = 1.5;

/// Days of basic needs a pop keeps on hand before depositing spare coin.
pub const BANK_POP_DEPOSIT_BUFFER_DAYS: f64 = 3.0;

/// Days of basic needs below which a pop withdraws from its bank deposit.
pub const BANK_POP_WITHDRAW_DAYS: f64 = 1.5;

/// Multiple of `reserve_target` a firm keeps on hand before depositing idle coin.
pub const BANK_FIRM_DEPOSIT_BUFFER_MULT: f64 = 1.5;

/// Consecutive idle days (no deposits and no loans) before a bank closes.
pub const BANK_IDLE_CLOSE_DAYS: u32 = 40;

/// Consecutive losing days before a bank closes.
pub const BANK_LOSS_CLOSE_DAYS: u32 = 30;

/// Consecutive days below viable equity before a bank closes.
pub const BANK_MIN_CAPITAL_DAYS: u32 = 30;

/// Minimum viable own equity (cash + loans - deposits) for a bank.
pub const BANK_VIABLE_CAPITAL: f64 = 20.0;

/// Daily clerical work (units) a bank needs just to keep its doors open.
pub const BANK_BASE_CLERICAL: f64 = 0.1;

/// Daily clerical work (units) per account on a bank's books (each depositor
/// and each loan).
pub const BANK_CLERICAL_PER_ACCOUNT: f64 = 0.002;

/// Daily clerical work (units) per square root of the book (deposits plus loan
/// principal, coin), so a larger book costs more but not in proportion.
pub const BANK_CLERICAL_PER_SQRT_BOOK: f64 = 0.01;

/// Lowest share of its capacity a bank works at when it cannot get its
/// clerical work. A bootstrap floor so a young bank can still
/// operate and show demand for them.
pub const BANK_MIN_OVERHEAD_CAPACITY: f64 = 0.25;

/// A bank bids up to this multiple of the market price for clerical work.
pub const BANK_OVERHEAD_PRICE_MULT: f64 = 2.0;

/// Days of seed capital used when scoring a bank founding candidate.
pub const BANK_FOUNDING_CAPITAL_DAYS: f64 = 15.0;

/// Daily return an entrant bank must expect on its startup batch (twice the
/// initial deposit rate, so capital does better in a bank than in a deposit).
/// Existing banks must also average this return per [`BANK_VIABLE_CAPITAL`] of
/// equity before another is founded.
pub const BANK_FOUNDING_MIN_RETURN: f64 = 0.001;

/// One-time clerical work (units) needed to establish a Share Registry module.
pub const SHARE_REGISTRY_SETUP_CLERICAL: f64 = 2.0;

/// Daily clerical work (units) a Share Registry needs at a minimum.
pub const SHARE_REGISTRY_BASE_CLERICAL: f64 = 0.05;

/// Daily clerical work (units) per outside shareholder on the register.
pub const SHARE_REGISTRY_CLERICAL_PER_HOLDER: f64 = 0.02;

/// A Share Registry bids up to this multiple of the market price for clerical work.
pub const SHARE_REGISTRY_OVERHEAD_PRICE_MULT: f64 = 2.0;
