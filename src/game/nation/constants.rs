//! Tuning constants of the nation: thresholds, rates, weights and caps.
//!
//! Each constant names a number that used to sit inline in the code and says
//! what it governs. The values are unchanged. The nation submodules import what
//! they use from here.

// ----------------------------------------------------------------------
// Shared
// ----------------------------------------------------------------------

/// Amounts of coin or goods at or below this are treated as zero when
/// deciding whether anything is left to spend, pay or skim.
pub(super) const EPS_LOOSE: f64 = 1e-6;

/// Tolerance for comparing coin and rates: a difference smaller than this is
/// rounding noise, not a real change.
pub(super) const EPS: f64 = 1e-9;

/// Tightest tolerance, used to drop dust: stock, quantities and prices this
/// small are treated as nothing.
pub(super) const EPS_TIGHT: f64 = 1e-12;

/// Good id of bureaucracy, the administrative capacity a nation consumes to
/// run its laws.
pub(super) const BUREAUCRACY_GOOD: usize = 111;

/// Good id of enforcement, the policing capacity a nation consumes to back
/// its laws and hold authority.
pub(super) const ENFORCEMENT_GOOD: usize = 112;

/// Process id the nation's own chancellery prefers when it makes bureaucracy
/// (see BUREAUCRACY_GOOD).
pub(super) const BUREAUCRACY_PROCESS: usize = 121;

/// Good id of blades, one set of which adds force to a soldier.
pub(super) const BLADES_GOOD: usize = 17;

/// Good id of armor, one set of which adds protection to a soldier.
pub(super) const ARMOR_GOOD: usize = 116;

/// Good id of military supplies, consumed to keep an army in the field.
pub(super) const SUPPLIES_GOOD: usize = 117;

/// The goods a nation buys and holds for its army, in the order blades,
/// armor, supplies.
pub(super) const MILITARY_GOODS: [usize; 3] = [BLADES_GOOD, ARMOR_GOOD, SUPPLIES_GOOD];

/// Good id of the coin to use when the market names no principal currency.
pub(super) const FALLBACK_COIN: usize = 5;

/// Households that one unit of bureaucracy (and of enforcement) covers: the
/// base admin need is households / this.
pub(super) const HOUSEHOLDS_PER_ADMIN_UNIT: f64 = 100.0;

/// Lowest share of an assessed tax or decree the people will pay, however low
/// legitimacy falls. Below this, dodging stops getting worse.
pub(super) const MIN_COMPLIANCE: f64 = 0.2;

/// Smallest target cash buffer the treasury plans around, in coin, so a
/// nation with no revenue yet still keeps a reserve.
pub(super) const MIN_CASH_BUFFER: f64 = 10.0;

/// Floor on a market price the nation uses when it sizes a bid or a budget,
/// so a zero or missing price never yields a free good.
pub(super) const MIN_QUOTE_PRICE: f64 = 0.01;

/// Normal daily interest rate on national debt: 5% per 50 days. A new nation
/// starts here and borrowing costs relax back to it.
pub(super) const BASE_INTEREST_RATE: f64 = 0.05 / 50.0;

// ----------------------------------------------------------------------
// Bureaucracy and enforcement
// ----------------------------------------------------------------------

/// Administrative complexity weight of a sales tax: bureaucracy needed per
/// unit of base need.
pub(super) const ADMIN_WEIGHT_SALES_TAX: f64 = 1.0;

/// Administrative complexity weight of a poll tax: bureaucracy needed per
/// unit of base need.
pub(super) const ADMIN_WEIGHT_POLL_TAX: f64 = 0.5;

/// Administrative complexity weight of a baby tax: bureaucracy needed per
/// unit of base need.
pub(super) const ADMIN_WEIGHT_BABY_TAX: f64 = 0.5;

/// Administrative complexity weight of a wealth tax, which must value
/// holdings: bureaucracy needed per unit of base need.
pub(super) const ADMIN_WEIGHT_WEALTH_TAX: f64 = 1.5;

/// Administrative complexity weight of an income tax: bureaucracy needed per
/// unit of base need.
pub(super) const ADMIN_WEIGHT_INCOME_TAX: f64 = 1.2;

/// Administrative complexity weight of a VAT, the costliest tax to
/// administer: bureaucracy needed per unit of base need.
pub(super) const ADMIN_WEIGHT_VAT: f64 = 2.0;

/// Administrative complexity weight of a sales ban: bureaucracy needed per
/// unit of base need.
pub(super) const ADMIN_WEIGHT_BAN: f64 = 0.6;

/// Administrative complexity weight of a charter or monopoly charter:
/// bureaucracy needed per unit of base need.
pub(super) const ADMIN_WEIGHT_CHARTER: f64 = 0.4;

/// Administrative complexity weight of a public provision law: bureaucracy
/// needed per unit of base need.
pub(super) const ADMIN_WEIGHT_PUBLIC_PROVISION: f64 = 0.5;

/// Administrative complexity weight of a tariff or subvention: bureaucracy
/// needed per unit of base need.
pub(super) const ADMIN_WEIGHT_BORDER: f64 = 0.8;

/// Extra enforcement a tariff or subvention needs for customs, per unit of
/// base need.
pub(super) const ENFORCEMENT_WEIGHT_BORDER: f64 = 0.5;

/// Minimum admin-weighted mean module effectiveness a state must hold
/// before it may enact further (non-emergency) laws. Below this the
/// bureaucracy is already failing to staff what it has.
pub(super) const ADMIN_MIN_COVERAGE: f64 = 0.85;

/// A single admin-weighted module below this effectiveness means the
/// bureaucracy is strained (same threshold as the BureaucracyReform
/// decree trigger).
pub(super) const ADMIN_MIN_MODULE_EFFECTIVENESS: f64 = 0.70;

/// Mean effectiveness below which the marginal projection in
/// `admin_can_support` is applied (a fully funded state is trusted
/// to have headroom; a partly strained one is not).
pub(super) const ADMIN_HEALTHY_COVERAGE: f64 = 0.98;

/// Lowest projected coverage a partly strained state tolerates after a
/// new law's extra bureaucracy/enforcement need is added.
pub(super) const ADMIN_MIN_PROJECTED_COVERAGE: f64 = 0.60;

/// Heaviest admin weight an emergency (fiscal stress) revenue tax may carry
/// to bypass the bureaucratic-strain gate.
pub(super) const EMERGENCY_TAX_MAX_ADMIN_WEIGHT: f64 = 1.0;

/// Share of its normal bureaucracy need a nation under a bureaucracy reform
/// decree has to cover (20% cheaper).
pub(super) const BUREAUCRACY_REFORM_NEED_FACTOR: f64 = 0.80;

/// Share of its normal enforcement need a nation under a military reform
/// decree has to cover (15% cheaper).
pub(super) const MILITARY_REFORM_NEED_FACTOR: f64 = 0.85;

/// Extra enforcement scale at zero legitimacy: enforcement need runs from 1x
/// base at full legitimacy up to 3x base at none.
pub(super) const LOW_LEGITIMACY_ENFORCEMENT_EXTRA: f64 = 2.0;

/// Days a law must have been active before its measured net return is trusted
/// for prioritising admin capacity.
pub(super) const ESTABLISHED_LAW_DAYS: u64 = 10;

/// Effectiveness at or below which a law is considered starved of admin
/// capacity, rather than a law that ran and lost money.
pub(super) const STARVED_EFFECTIVENESS: f64 = 0.10;

/// Priority score given to an untested or previously starved revenue tax
/// within its tier, so it gets a fair chance to recover.
pub(super) const UNTESTED_TAX_SCORE: f64 = 0.5;

/// Share of base need the ruler's informal court supplies when no formal
/// bureaucracy or enforcement is held, which prevents a Day-1 deadlock.
pub(super) const COURT_BASELINE_SHARE: f64 = 0.25;

/// Effectiveness bonus a funded law gets while a bureaucracy reform decree is
/// active.
pub(super) const BUREAUCRACY_REFORM_BONUS: f64 = 0.10;

/// Share of the army kept as enforcement at neutral aggression and
/// centralization, before pressure raises it.
pub(super) const ENFORCEMENT_FLOOR_BASE: f64 = 0.30;

/// How much a fully aggressive government lowers the enforcement floor (it
/// favors the field army).
pub(super) const ENFORCEMENT_FLOOR_AGG: f64 = 0.15;

/// How much a fully centralized government raises the enforcement floor.
pub(super) const ENFORCEMENT_FLOOR_CEN: f64 = 0.15;

/// Lowest enforcement share the personality can set as a floor.
pub(super) const ENFORCEMENT_FLOOR_MIN: f64 = 0.15;

/// Highest enforcement share the personality can set as a floor.
pub(super) const ENFORCEMENT_FLOOR_MAX: f64 = 0.45;

/// Authority at or above which the nation feels no policing pressure; below
/// it, pressure grows in proportion to the shortfall.
pub(super) const AUTHORITY_COMFORT: f64 = 0.70;

// ----------------------------------------------------------------------
// Debt, budget and crises
// ----------------------------------------------------------------------

/// Window of the rolling average of daily tax revenue: each new day moves the
/// average 1/20 of the way to the day's take.
pub(super) const REVENUE_EMA_DAYS: f64 = 20.0;

/// Daily decay of the revenue average on a day with no revenue, so a nation
/// that stops collecting does not plan around old income forever.
pub(super) const REVENUE_EMA_IDLE_DECAY: f64 = 0.95;

/// Debt as a share of the debt cap up to which spending runs at full speed.
pub(super) const DEBT_BRAKE_FREE_RATIO: f64 = 0.5;

/// How fast spending is throttled past the free ratio; 2.0 takes it from full
/// to nothing between 50% and 100% of the cap.
pub(super) const DEBT_BRAKE_SLOPE: f64 = 2.0;

/// Share of treasury cash above the target buffer that is added to the daily
/// budget on top of revenue.
pub(super) const EXCESS_BUFFER_SPEND_SHARE: f64 = 0.25;

/// Extra dividend share, at most, a fully decentralized government (a weaker
/// state, a richer court) pays its ruler.
pub(super) const RULER_DIVIDEND_DECENTRALIZED_BONUS: f64 = 0.5;

/// Lowest share of treasury surplus the ruler dividend skims.
pub(super) const RULER_DIVIDEND_MIN_SHARE: f64 = 0.1;

/// Highest share of treasury surplus the ruler dividend skims.
pub(super) const RULER_DIVIDEND_MAX_SHARE: f64 = 0.75;

/// Multiple of the base interest rate that borrowing costs can climb to in
/// Full Default.
pub(super) const FULL_DEFAULT_RATE_CAP_MULT: f64 = 4.0;

/// Multiple of the base interest rate that borrowing costs can climb to in a
/// single-flag budgetary crisis.
pub(super) const BUDGETARY_RATE_CAP_MULT: f64 = 2.0;

/// Daily growth factor of the interest rate while in crisis.
pub(super) const CRISIS_RATE_STEP_UP: f64 = 1.1;

/// Daily shrink factor of the interest rate outside crisis, back toward the
/// base rate.
pub(super) const CRISIS_RATE_RELAX: f64 = 0.95;

/// Daily legitimacy push down while in Full Default.
pub(super) const FULL_DEFAULT_LEGITIMACY_HIT: f64 = 0.15;

/// Daily authority push down while in Full Default.
pub(super) const FULL_DEFAULT_AUTHORITY_HIT: f64 = 0.10;

/// Daily legitimacy push down in a budgetary crisis.
pub(super) const BUDGETARY_LEGITIMACY_HIT: f64 = 0.05;

/// Daily authority push down in a budgetary crisis.
pub(super) const BUDGETARY_AUTHORITY_HIT: f64 = 0.03;

/// Floor of the multiple applied to the default grace period; it rises by the
/// average of legitimacy, authority and mood to at most 1.5x.
pub(super) const GRACE_MULT_BASE: f64 = 0.5;

/// A personality axis weaker than this is not simply negated by a regime
/// collapse; it is pushed to the fallback value instead.
pub(super) const REGIME_FLIP_DEADZONE: f64 = 0.15;

/// Magnitude a near-neutral personality axis takes (opposite in sign) after a
/// regime collapse.
pub(super) const REGIME_FLIP_FALLBACK: f64 = 0.50;

/// Legitimacy a nation is left with after a regime collapse.
pub(super) const POST_COLLAPSE_LEGITIMACY: f64 = 0.25;

/// Authority a nation is left with after a regime collapse.
pub(super) const POST_COLLAPSE_AUTHORITY: f64 = 0.25;

// ----------------------------------------------------------------------
// Legitimacy, authority and law effects
// ----------------------------------------------------------------------

/// Legitimacy score of a content pop, and of a nation with no households to
/// ask.
pub(super) const CONTENT_BASELINE: f64 = 0.75;

/// How much a fully happy pop adds to its legitimacy score above the content
/// baseline.
pub(super) const HAPPINESS_LEGITIMACY_WEIGHT: f64 = 0.25;

/// How much a fully angry pop subtracts from its legitimacy score.
pub(super) const ANGER_LEGITIMACY_WEIGHT: f64 = 0.5;

/// Share of the gap to target that authority closes each day.
pub(super) const AUTHORITY_DRIFT_RATE: f64 = 0.1;

/// Share of the gap to target that legitimacy closes each day.
pub(super) const LEGITIMACY_DRIFT_RATE: f64 = 0.1;

/// Effectiveness below which a tariff or subvention is too poorly
/// administered to act at the border at all.
pub(super) const MIN_LAW_EFFECTIVENESS: f64 = 0.25;

/// Cap on the combined tariff or subvention rate in either direction, so
/// border law can never take or pay the whole value.
pub(super) const MAX_BORDER_RATE: f64 = 0.9;

/// Smallest admin weight used when dividing net return by admin cost, so a
/// near-free law does not look infinitely efficient.
pub(super) const MIN_ADMIN_WEIGHT_FOR_EFFICIENCY: f64 = 0.1;

// ----------------------------------------------------------------------
// Taxes
// ----------------------------------------------------------------------

/// Tax load a unit-priced (days-of-needs) rate counts as, per unit of its
/// amount, when estimating how heavy a tax is.
pub(super) const UNIT_RATE_LOAD_FACTOR: f64 = 0.1;

/// Flat tax load counted for a poll tax, baby tax or flat sales tax, which
/// have no ad-valorem rate to measure.
pub(super) const PER_HEAD_TAX_LOAD: f64 = 0.03;

/// A wealth tax hits stocks, not flows, so its rate counts this many times
/// toward the load.
pub(super) const WEALTH_TAX_LOAD_MULT: f64 = 2.0;

/// A tariff only touches border trade, so it counts this share of its rate
/// per direction.
pub(super) const TARIFF_LOAD_SHARE: f64 = 0.5;

/// A tariff on one good rather than all goods counts this share of the load
/// again.
pub(super) const GOOD_SPECIFIC_TARIFF_SCOPE: f64 = 0.5;

/// Tax load a neutral government can sustain before personality adjusts it.
pub(super) const TAX_CAPACITY_BASE: f64 = 0.20;

/// Tax capacity gained per unit of centralization (a strong center collects
/// more).
pub(super) const TAX_CAPACITY_CEN: f64 = 0.06;

/// Tax capacity gained per unit of intervention.
pub(super) const TAX_CAPACITY_INTV: f64 = 0.04;

/// Tax capacity gained per unit of aggression.
pub(super) const TAX_CAPACITY_AGG: f64 = 0.03;

/// Lowest tax capacity personality can give a state.
pub(super) const TAX_CAPACITY_MIN: f64 = 0.10;

/// Highest tax capacity personality can give a state.
pub(super) const TAX_CAPACITY_MAX: f64 = 0.35;

/// Share of its tax capacity a state with no legitimacy keeps; legitimacy
/// adds the rest.
pub(super) const TAX_CAPACITY_LEGITIMACY_FLOOR: f64 = 0.6;

/// Share of tax capacity that depends on legitimacy (floor and weight sum to
/// 1).
pub(super) const TAX_CAPACITY_LEGITIMACY_WEIGHT: f64 = 0.4;

/// Multiple of tax capacity a state allows itself under fiscal stress.
pub(super) const FISCAL_STRESS_CAPACITY_MULT: f64 = 1.25;

// ----------------------------------------------------------------------
// Military
// ----------------------------------------------------------------------

/// Share of soldier time a new military spends on enforcement (policing)
/// rather than combat.
pub(super) const DEFAULT_ENFORCEMENT_SHARE: f64 = 0.50;

/// Multiple on combat manpower and on gear ratings while a military reform
/// decree is active (+15% readiness).
pub(super) const MILITARY_REFORM_READINESS: f64 = 1.15;

/// Daily decay rate assumed for a military good the world data does not
/// describe, when costing gear upkeep.
pub(super) const DEFAULT_GEAR_DECAY_RATE: f64 = 0.05;

/// Share of the market price a buy-and-resell provision law is assumed to
/// recover when its fixed price is not a plain coin amount.
pub(super) const UNPRICED_RESALE_SHARE: f64 = 0.7;

/// Smallest net cost per unit, as a share of the market price, a subsidized
/// provision law is sized against, so cheap resale cannot blow up its unit
/// target.
pub(super) const MIN_NET_COST_SHARE: f64 = 0.1;

/// Cap on the units a subsidized provision law is sized to buy in a day.
pub(super) const MAX_SUBSIDY_UNITS: f64 = 5000.0;

// ----------------------------------------------------------------------
// Nation market buying
// ----------------------------------------------------------------------

/// Smallest bid the nation will ever hold for a good.
pub(super) const MIN_BID: f64 = 1e-9;

/// When a buy filled and the bid sits above this share of its ceiling, the
/// nation eases the bid down to save cost.
pub(super) const BID_EASE_TRIGGER: f64 = 0.85;

/// Smallest fractional step down when easing a bid that is near its ceiling.
pub(super) const MIN_BID_EASE: f64 = 0.02;

/// An eased bid never falls below this share of the market price.
pub(super) const BID_EASE_FLOOR_SHARE: f64 = 0.5;

/// Floor on a tax's effectiveness when weighing how much admin the revenue
/// taxes need, so a starved tax still counts.
pub(super) const ADMIN_BID_MIN_EFFECTIVENESS: f64 = 0.25;

/// Smallest share of base bureaucracy need the revenue taxes are assumed to
/// require.
pub(super) const ADMIN_BID_TAX_NEED_FLOOR_SHARE: f64 = 0.25;

/// Per-unit ceiling for admin goods, in coin, before the first tax has ever
/// been collected (Day-1 bootstrap).
pub(super) const ADMIN_BID_BOOTSTRAP_CEILING: f64 = 5.0;

/// Share of tax receipts per unit of admin that the nation will bid at most,
/// so admin never consumes all of its revenue.
pub(super) const ADMIN_SPEND_CAP_SHARE: f64 = 0.75;

/// How strongly spending laws (as a share of admin weight) pull the admin bid
/// ceiling down.
pub(super) const ADMIN_SPENDING_PRESSURE: f64 = 0.35;

/// Operating floor of the admin bid ceiling, as a share of revenue per unit
/// of total admin need.
pub(super) const ADMIN_BID_OPERATING_FLOOR_SHARE: f64 = 0.25;

/// Lowest admin bid ceiling, in coin per unit.
pub(super) const ADMIN_BID_MIN_CEILING: f64 = 0.25;

/// Smallest quantity a military buy divides its budget by when setting a
/// ceiling, so tiny needs do not make it huge.
pub(super) const MIN_CEILING_UNITS: f64 = 0.1;

/// Multiple of an even per-unit budget share a military buy may bid at most.
pub(super) const MILITARY_CEILING_MARKUP: f64 = 2.0;

/// Minimum per-buy budget bound for a military good, in coin.
pub(super) const MIN_MILITARY_CEILING: f64 = 10.0;

/// Multiple of the estimated market price a provision buy may bid up to.
pub(super) const PROVISION_CEILING_MARKUP: f64 = 1.25;

/// Lowest bid ceiling, in coin, for a provision buy when its budget has no
/// finite limit.
pub(super) const UNBOUNDED_PROVISION_CEILING: f64 = 5.0;

// ----------------------------------------------------------------------
// Laws and decrees
// ----------------------------------------------------------------------

/// Review cooldowns a law, or a decree, stays locked out for after it is
/// enacted or repealed, to stop the government flip-flopping.
pub(super) const LOCKOUT_CYCLES: u64 = 3;

/// Shortest review recess after a decree, in days; the recess is half the
/// normal cooldown but never less than this.
pub(super) const MIN_REVIEW_RECESS_DAYS: u64 = 10;

/// Days a special tax decree runs. Its rate is a total, collected in equal
/// shares over these days.
pub(super) const SPECIAL_TAX_DAYS: u64 = 20;

/// Days a goodwill disbursement decree runs.
pub(super) const GOODWILL_DAYS: u64 = 1;

/// Days a bureaucracy or military reform decree runs.
pub(super) const REFORM_DAYS: u64 = 30;

/// Legitimacy change when a special tax decree is enacted.
pub(super) const SPECIAL_TAX_LEGITIMACY_DELTA: f64 = -0.02;

/// Legitimacy change when a goodwill disbursement decree is enacted.
pub(super) const GOODWILL_LEGITIMACY_DELTA: f64 = 0.04;

/// Legitimacy change when a reform decree is enacted.
pub(super) const REFORM_LEGITIMACY_DELTA: f64 = 0.01;

/// Share of treasury cash above the target buffer that a goodwill
/// disbursement hands out each day it runs.
pub(super) const GOODWILL_BUDGET_SHARE: f64 = 0.12;

/// Happiness and hope a pop gains, and anger it loses, from a goodwill
/// payment.
pub(super) const GOODWILL_SENTIMENT_DELTA: f64 = 0.03;

/// Legitimacy push a day of goodwill disbursement gives the nation.
pub(super) const GOODWILL_LEGITIMACY_PUSH: f64 = 0.04;

/// Day of the first law review of a new nation.
pub(super) const FIRST_LAW_REVIEW_DAY: u64 = 30;

/// Share of collected tax a new nation gives its ruler each day.
pub(super) const DEFAULT_RULER_SHARE: f64 = 0.1;

/// Legitimacy of a new nation: moderate.
pub(super) const DEFAULT_LEGITIMACY: f64 = 0.5;

/// Authority of a new nation.
pub(super) const DEFAULT_AUTHORITY: f64 = 0.5;

// ----------------------------------------------------------------------
// Nation-owned firms
// ----------------------------------------------------------------------

/// Share of a new state-owned firm's shares the treasury holds; the rest are
/// left on the firm for others to buy.
pub(super) const NATION_SHARE_FRACTION: f64 = 0.6;

/// Share of treasury coin a newly founded chancellery gets as its operating
/// seed.
pub(super) const CHANCELLERY_SEED_SHARE: f64 = 0.10;

/// Most coin a chancellery is seeded with.
pub(super) const CHANCELLERY_SEED_CAP: f64 = 5.0;

/// Working float, in coin, the chancellery is topped up to so it can buy
/// clerical work and paper on a zero-treasury start.
pub(super) const CHANCELLERY_MIN_FLOAT: f64 = 10.0;

/// Working capital the chancellery keeps; coin above this is remitted to the
/// treasury.
pub(super) const CHANCELLERY_RESERVE: f64 = 50.0;

// ----------------------------------------------------------------------
// Tax rate bounds
// ----------------------------------------------------------------------

/// (min, max, step) rates the review keeps a percent sales tax, VAT or income
/// tax within.
pub(super) const RATE_BOUNDS_PERCENT_TAX: (f64, f64, f64) = (0.02, 0.25, 0.02);

/// (min, max, step) rates for a wealth tax, which hits stocks and so stays
/// small.
pub(super) const RATE_BOUNDS_WEALTH_TAX: (f64, f64, f64) = (0.005, 0.05, 0.005);

/// (min, max, step) rates for a poll tax or baby tax.
pub(super) const RATE_BOUNDS_PER_HEAD_TAX: (f64, f64, f64) = (0.05, 0.50, 0.05);

/// (min, max, step) rates for a tariff or subvention.
pub(super) const RATE_BOUNDS_BORDER: (f64, f64, f64) = (0.02, 0.50, 0.02);

// ----------------------------------------------------------------------
// Law review: triggers and thresholds
// ----------------------------------------------------------------------

/// Enforcement pressure, per unit of base need, that implementing a law adds
/// for the day.
pub(super) const PRESSURE_IMPLEMENT: f64 = 0.50;

/// Enforcement pressure, per unit of base need, that repealing a law adds for
/// the day.
pub(super) const PRESSURE_REPEAL: f64 = 0.25;

/// Enforcement pressure, per unit of base need, that modifying a law adds for
/// the day.
pub(super) const PRESSURE_MODIFY: f64 = 0.10;

/// Enforcement pressure, per unit of base need, that a decree adds for the
/// day.
pub(super) const PRESSURE_DECREE: f64 = 0.10;

/// Days between law reviews for a ruler with no novelty; novelty shortens it.
pub(super) const REVIEW_COOLDOWN_BASE_DAYS: f64 = 50.0;

/// Days a fully novelty-seeking ruler takes off the review cooldown (so 20
/// days at most novelty).
pub(super) const REVIEW_COOLDOWN_NOVELTY_SPAN: f64 = 30.0;

/// Shortest gap between law reviews outside a budgetary crisis.
pub(super) const MIN_PEACETIME_REVIEW_COOLDOWN: u64 = 20;

/// Debt brake below which the state counts itself under fiscal stress.
pub(super) const STRESS_DEBT_BRAKE: f64 = 0.90;

/// Treasury below this share of the target buffer counts as fiscal stress.
pub(super) const STRESS_TREASURY_SHARE: f64 = 0.5;

/// Treasury above this multiple of the target buffer, debt-free, counts as
/// flush.
pub(super) const FLUSH_TREASURY_MULT: f64 = 2.0;

/// Shrink bias (a small-state ruler: decentralizing, hands-off, peaceful)
/// above which the state is trimmed and does not grow.
pub(super) const DEREGULATION_BIAS: f64 = 0.20;

/// Authority above the repeal cost needed to repeal a dud law or cut expenses
/// in a crisis.
pub(super) const REPEAL_AUTHORITY_MARGIN: f64 = 0.05;

/// Authority above the repeal cost needed for a small-state ruler to
/// deregulate.
pub(super) const DEREGULATION_AUTHORITY_MARGIN: f64 = 0.10;

/// Authority above the implement cost needed to enact a new law.
pub(super) const ENACT_AUTHORITY_MARGIN: f64 = 0.15;

/// Authority above the modify cost needed to change a tax rate.
pub(super) const MODIFY_AUTHORITY_MARGIN: f64 = 0.15;

/// Authority above the repeal cost needed to prune a law that clashes with
/// the ruler's drifted personality.
pub(super) const CLASH_AUTHORITY_MARGIN: f64 = 0.15;

/// Authority above the decree cost needed to issue a decree.
pub(super) const DECREE_AUTHORITY_MARGIN: f64 = 0.12;

/// Legitimacy needed to enact a new law outside Full Default.
pub(super) const ENACT_MIN_LEGITIMACY: f64 = 0.40;

/// Days a revenue tax must have been active before it can be repealed as a
/// dud, so it is never judged on a short run.
pub(super) const MIN_TAX_AGE_FOR_REPEAL: u64 = 20;

/// Effectiveness below which an established tax is repealed as starved,
/// outside a crisis.
pub(super) const UNDERPERFORMING_EFFECTIVENESS: f64 = 0.25;

/// Legitimacy or mood below which the ruler repeals a law to relieve unrest.
pub(super) const UNREST_THRESHOLD: f64 = 0.35;

/// Legitimacy change from repealing spending in Full Default.
pub(super) const EMERGENCY_REPEAL_LEGITIMACY_DELTA: f64 = -0.02;

/// Legitimacy change from cutting expenses in a budgetary crisis.
pub(super) const EXPENSE_REPEAL_LEGITIMACY_DELTA: f64 = -0.01;

/// Legitimacy change from repealing a dud tax (people approve).
pub(super) const DUD_REPEAL_LEGITIMACY_DELTA: f64 = 0.03;

/// Legitimacy change from repealing a law to relieve unrest.
pub(super) const UNREST_REPEAL_LEGITIMACY_DELTA: f64 = 0.04;

/// Legitimacy change from small-state deregulation.
pub(super) const DEREGULATION_LEGITIMACY_DELTA: f64 = 0.02;

/// Legitimacy change from pruning a law that clashes with the ruler's
/// personality.
pub(super) const CLASH_REPEAL_LEGITIMACY_DELTA: f64 = 0.01;

/// Legitimacy change from raising a tax rate.
pub(super) const TAX_RAISE_LEGITIMACY_DELTA: f64 = -0.02;

/// Legitimacy change from cutting a tax rate.
pub(super) const TAX_CUT_LEGITIMACY_DELTA: f64 = 0.02;

/// Tax load room, on top of the current load, a sole tax needs before the
/// state looks for a second tax to diversify to.
pub(super) const DIVERSIFY_LOAD_ALLOWANCE: f64 = 0.03;

/// Rate at which a sole percent sales tax, VAT or income tax counts as
/// already raised, so the state diversifies.
pub(super) const CRANKED_RATE_PERCENT: f64 = 0.14;

/// Rate at which a sole poll tax counts as already raised.
pub(super) const CRANKED_RATE_POLL: f64 = 0.25;

/// Rate at which a sole wealth tax counts as already raised.
pub(super) const CRANKED_RATE_WEALTH: f64 = 0.02;

/// Legitimacy needed to raise a tax rate outside Full Default.
pub(super) const TAX_RAISE_MIN_LEGITIMACY: f64 = 0.45;

/// Legitimacy or mood below which, with no fiscal stress, the ruler cuts a
/// tax to ease the burden.
pub(super) const TAX_CUT_UNREST_THRESHOLD: f64 = 0.45;

/// Trade imbalance above which coin is draining out through the border enough
/// to act on.
pub(super) const TRADE_DEFICIT_IMBALANCE: f64 = 0.2;

/// Range over which a deficit bonus rises, from TRADE_DEFICIT_IMBALANCE to
/// full imbalance.
pub(super) const TRADE_DEFICIT_RANGE: f64 = 0.8;

/// Lowest intervention at which a ruler responds to a trade deficit; stronger
/// free-traders refuse.
pub(super) const TRADE_DEFICIT_MIN_INTERVENTION: f64 = -0.35;

/// Centralization, intervention or aggression above this makes a ruler want
/// more taxes.
pub(super) const TAX_APPETITE_AXIS: f64 = 0.15;

/// Candidate laws within this of the best score are all considered; one is
/// picked among them.
pub(super) const CLOSE_SCORE_BAND: f64 = 0.12;

/// Days per step of the rotating index that picks among equally good
/// candidates.
pub(super) const PICK_DAY_STRIDE: u64 = 10;

/// Novelty above which a ruler prunes laws that clash with a drifted
/// personality.
pub(super) const DRIFT_REPEAL_MIN_NOVELTY: f64 = 0.20;

/// Intervention below which provision, bans and border laws clash with the
/// ruler.
pub(super) const CLASH_MAX_INTERVENTION: f64 = -0.35;

/// Centralization below which VAT and income tax clash with the ruler.
pub(super) const CLASH_MAX_CENTRALIZATION: f64 = -0.45;

/// Effectiveness below which a law counts as strained for the bureaucracy-
/// reform decree.
pub(super) const ADMIN_STRAINED_EFFECTIVENESS: f64 = 0.70;

/// Enforcement share of the army above which the military counts as strained
/// for the reform decree.
pub(super) const MILITARY_STRAINED_ENFORCEMENT_SHARE: f64 = 0.45;

/// Enforcement held below this share of the need counts the military as
/// strained.
pub(super) const MILITARY_STRAINED_HELD_SHARE: f64 = 0.80;

/// Treasury above this multiple of the target buffer lets the state pay a
/// goodwill disbursement.
pub(super) const DISBURSEMENT_SURPLUS_MULT: f64 = 1.15;

/// Treasury above this multiple of the target buffer, with surplus, picks
/// goodwill over other decrees. Matches the ruler dividend reserve.
pub(super) const VERY_FLUSH_MULT: f64 = 1.6;

/// Total rate of the special tax decree, collected over its run.
pub(super) const SPECIAL_TAX_DECREE_RATE: f64 = 0.03;

// ----------------------------------------------------------------------
// Law review: scoring new laws
// ----------------------------------------------------------------------

/// Score added to every tax candidate under fiscal stress.
pub(super) const STRESS_SCORE_BONUS: f64 = 0.15;

/// Legitimacy change from enacting a new tax.
pub(super) const TAX_ENACT_LEGITIMACY_DELTA: f64 = -0.03;

/// Rate of the general sales levy.
pub(super) const SALES_RATE: f64 = 0.05;

/// Base score of the general sales levy.
pub(super) const SALES_SCORE_BASE: f64 = 0.55;

/// Score added to the sales levy for a moderate (non-centralizing, non-
/// decentralizing) ruler.
pub(super) const SALES_SCORE_MODERATION: f64 = 0.10;

/// Rate of the broad poll levy.
pub(super) const POLL_RATE: f64 = 0.10;

/// Base score of the poll levy.
pub(super) const POLL_SCORE_BASE: f64 = 0.58;

/// Score the poll levy loses per unit of centralization (a strong state
/// prefers other taxes).
pub(super) const POLL_SCORE_CEN: f64 = 0.15;

/// Score the poll levy gains per unit of aggression.
pub(super) const POLL_SCORE_AGG: f64 = 0.10;

/// Lowest centralization at which a ruler considers an income tax.
pub(super) const INCOME_MIN_CENTRALIZATION: f64 = -0.25;

/// Centralization above which the income tax uses the higher rate.
pub(super) const INCOME_CENTRALIZED: f64 = 0.25;

/// Rate of the income tax.
pub(super) const INCOME_RATE: f64 = 0.05;

/// Income tax rate under a strongly centralized ruler.
pub(super) const INCOME_RATE_CENTRALIZED: f64 = 0.06;

/// Base score of the income tax.
pub(super) const INCOME_SCORE_BASE: f64 = 0.56;

/// Score the income tax gains per unit of centralization.
pub(super) const INCOME_SCORE_CEN: f64 = 0.35;

/// Lowest centralization at which a ruler considers a VAT.
pub(super) const VAT_MIN_CENTRALIZATION: f64 = 0.15;

/// Rate of the VAT.
pub(super) const VAT_RATE: f64 = 0.06;

/// Base score of the VAT.
pub(super) const VAT_SCORE_BASE: f64 = 0.45;

/// Score the VAT gains per unit of centralization.
pub(super) const VAT_SCORE_CEN: f64 = 0.70;

/// Rate of the general import tariff.
pub(super) const TARIFF_RATE: f64 = 0.05;

/// Legitimacy change from enacting the import tariff.
pub(super) const TARIFF_ENACT_LEGITIMACY_DELTA: f64 = -0.02;

/// Base score of the import tariff.
pub(super) const TARIFF_SCORE_BASE: f64 = 0.40;

/// Score the tariff gains per unit of intervention.
pub(super) const TARIFF_SCORE_INTV: f64 = 0.45;

/// Score the tariff gains per unit of centralization.
pub(super) const TARIFF_SCORE_CEN: f64 = 0.20;

/// Score the tariff gains per unit of aggression.
pub(super) const TARIFF_SCORE_AGG: f64 = 0.10;

/// Largest score a trade deficit adds to the import tariff.
pub(super) const TARIFF_DEFICIT_BONUS: f64 = 0.35;

/// Lowest intervention at which a ruler considers a wealth tax.
pub(super) const WEALTH_MIN_INTERVENTION: f64 = 0.10;

/// Rate of the wealth levy.
pub(super) const WEALTH_RATE: f64 = 0.01;

/// Per-household wealth, in coin, below which the wealth levy takes nothing.
pub(super) const WEALTH_FLOOR: f64 = 20.0;

/// Base score of the wealth levy.
pub(super) const WEALTH_SCORE_BASE: f64 = 0.42;

/// Score the wealth levy gains per unit of intervention.
pub(super) const WEALTH_SCORE_INTV: f64 = 0.65;

/// Score the wealth levy gains per unit of centralization.
pub(super) const WEALTH_SCORE_CEN: f64 = 0.15;

/// Good ids of the staples a government will provide or subsidize, in order
/// of preference.
pub(super) const STAPLE_GOODS: [usize; 2] = [3, 1];

/// Centralization above which (with intervention) a provision law is run by a
/// state-owned firm.
pub(super) const STATE_OWNED_MIN_CEN: f64 = 0.25;

/// Intervention above which (with centralization) a provision law is run by a
/// state-owned firm.
pub(super) const STATE_OWNED_MIN_INTV: f64 = 0.25;

/// Lowest intervention at which a ruler provides a staple.
pub(super) const PROVISION_MIN_INTERVENTION: f64 = -0.10;

/// Base score of a staple provision law.
pub(super) const PROVISION_SCORE_BASE: f64 = 0.60;

/// Score a state-owned staple enterprise gains per unit of centralization.
pub(super) const PROVISION_SCORE_CEN: f64 = 0.40;

/// Score a staple provision law gains per unit of intervention.
pub(super) const PROVISION_SCORE_INTV: f64 = 0.45;

/// Margin on the market price a buy-and-resell provision law sells at (15%
/// below).
pub(super) const PROVISION_RESALE_MARGIN: f64 = -0.15;

/// Legitimacy change from enacting a provision law.
pub(super) const PROVISION_ENACT_LEGITIMACY_DELTA: f64 = 0.02;

/// Lowest intervention at which a ruler bans a moral or luxury good.
pub(super) const BAN_MIN_INTERVENTION: f64 = 0.30;

/// Base score of a moral ban.
pub(super) const BAN_SCORE_BASE: f64 = 0.40;

/// Score a moral ban gains per unit of intervention.
pub(super) const BAN_SCORE_INTV: f64 = 0.55;

/// Score a moral ban gains per unit of aggression.
pub(super) const BAN_SCORE_AGG: f64 = 0.15;

/// Legitimacy change from enacting a ban.
pub(super) const BAN_ENACT_LEGITIMACY_DELTA: f64 = -0.02;

/// Lowest intervention at which a ruler subsidizes staple imports.
pub(super) const SUBVENTION_MIN_INTERVENTION: f64 = 0.10;

/// Rate of a staple import subvention.
pub(super) const IMPORT_SUBVENTION_RATE: f64 = 0.10;

/// Base score of a staple import subvention.
pub(super) const IMPORT_SUBVENTION_SCORE_BASE: f64 = 0.30;

/// Score a staple import subvention gains per unit of intervention.
pub(super) const IMPORT_SUBVENTION_SCORE_INTV: f64 = 0.45;

/// Lowest centralization at which a ruler subsidizes exports.
pub(super) const EXPORT_SUBVENTION_MIN_CEN: f64 = 0.15;

/// Lowest aggression at which a ruler subsidizes exports.
pub(super) const EXPORT_SUBVENTION_MIN_AGG: f64 = 0.10;

/// Rate of the general export subvention.
pub(super) const EXPORT_SUBVENTION_RATE: f64 = 0.05;

/// Base score of the export subvention.
pub(super) const EXPORT_SUBVENTION_SCORE_BASE: f64 = 0.30;

/// Score the export subvention gains per unit of aggression.
pub(super) const EXPORT_SUBVENTION_SCORE_AGG: f64 = 0.30;

/// Score the export subvention gains per unit of centralization.
pub(super) const EXPORT_SUBVENTION_SCORE_CEN: f64 = 0.20;

/// Largest score a trade deficit adds to the export subvention.
pub(super) const EXPORT_SUBVENTION_DEFICIT_BONUS: f64 = 0.20;

/// Legitimacy change from enacting a subvention.
pub(super) const SUBVENTION_ENACT_LEGITIMACY_DELTA: f64 = 0.02;

// ----------------------------------------------------------------------
// Dynamic foreign debt rate & lending cap
// ----------------------------------------------------------------------

/// Minimum daily interest rate on foreign sovereign debt.
pub(super) const FOREIGN_RATE_MIN: f64 = BASE_INTEREST_RATE * 0.5;

/// Maximum daily interest rate on foreign sovereign debt.
pub(super) const FOREIGN_RATE_MAX: f64 = BASE_INTEREST_RATE * 10.0;

/// Price-like upward sensitivity of `foreign_rate` when drawing foreign funds,
/// scaled by `draw / debt_cap`.
pub(super) const FOREIGN_DRAW_PRESSURE: f64 = 0.25;

/// Debt utilization (`total_debt / debt_cap`) above which foreign lenders
/// nudge `foreign_rate` upward each day.
pub(super) const FOREIGN_UTIL_THRESHOLD: f64 = 0.5;

/// Daily upward pressure on `foreign_rate` per unit of utilization above
/// `FOREIGN_UTIL_THRESHOLD`.
pub(super) const FOREIGN_UTIL_STEP: f64 = 0.04;

/// Daily relaxation factor pulling `foreign_rate` back toward its risk-adjusted
/// base rate when utilization is low or the nation is repaying foreign debt.
pub(super) const FOREIGN_RELAX_RATE: f64 = 0.96;

/// Explicit shock multiplier applied to `foreign_rate` on `complete_default`.
pub(super) const FOREIGN_DEFAULT_SPIKE_MULT: f64 = 2.5;

/// Maximum share of `debt_cap()` that foreign lenders will finance directly;
/// remaining room can be filled by domestic banks or last-resort printed debt.
pub(super) const FOREIGN_LENDING_CAP_SHARE: f64 = 0.75;
