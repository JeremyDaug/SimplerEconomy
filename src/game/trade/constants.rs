//! Named tuning constants for trade across the border.
//!
//! Gathered here so each number has one place, one name and one explanation.
//! The `DEFAULT_*` values at the end are what [`ExternalMarketData`] starts from.

/// Good id of the daily dock throughput service. Matches the world data.
pub use crate::game::good::PORT_HANDLING;

/// Id of the transient foreign trading firm, see [`foreign_trader`].
pub const FOREIGN_TRADER_ID: usize = usize::MAX / 2;

/// The share a local price moves in a day on a full imbalance of its good.
///
/// The external price moves this over [`ExternalMarket::amv_sensitivity_divisor`].
pub const LOCAL_AMV_STEP: f64 = 0.05;

/// Gap over the band, as a share of the band edge, at which a trade reaches
/// the good's whole daily depth.
pub(super) const GAP_FULL: f64 = 0.25;

/// Most of a good's posted local offers an export may take in a day.
pub(super) const EXPORT_SHARE: f64 = 0.5;

/// How far a held import's ask floor falls each day it sits unsold.
pub(super) const FLOOR_DECAY: f64 = 0.97;

/// The external price is held within this many times its base, either way.
pub(super) const PRICE_SWING: f64 = 10.0;

/// External price threshold below which random momentum rolls bias upward so
/// the global market can never bottom out like a local market.
pub const PRICE_FLOOR_THRESHOLD: f64 = 0.1;

/// Hard positive floor for external prices when base is tiny.
pub(super) const PRICE_HARD_FLOOR: f64 = 0.01;

/// Default refresh intervals (in days) for the 3 global price momentum layers.
pub const DEFAULT_MOMENTUM_INTERVALS: [u64; 3] = [1, 10, 50];

/// Default per-layer random momentum roll range (+/-2%).
pub const DEFAULT_MOMENTUM_RANGE: f64 = 0.02;

/// Default daily volume per good the global market absorbs before price
/// movement accelerates.
/// TODO(future): derive global market capacity and base prices from a
/// `globe_stats` abstraction (global pops, owners, firms, production and
/// consumption).
pub const DEFAULT_CAPACITY: f64 = 500.0;

/// Daily cap on the fractional price push from net trade flow, so extreme
/// single-day volume can never NaN or blow up.
pub(super) const MAX_FLOW_STEP: f64 = 0.25;

/// Exponential moving average weight for rolling border coin flows used in
/// [`ExternalMarket::trade_imbalance`].
pub(super) const IMBALANCE_EMA_ALPHA: f64 = 0.10;

/// Tolerance for "is there anything left" checks on goods units, handling
/// units and handling supply (one millionth).
pub(super) const EPS_LOOSE: f64 = 1e-6;

/// Tolerance for coin comparisons: whether a merchant's cash covers a cost,
/// and whether the border flows are big enough to read an imbalance from.
pub(super) const EPS: f64 = 1e-9;

/// Tolerance for float dust on a single unit take or price comparison.
pub(super) const EPS_TIGHT: f64 = 1e-12;

/// Most units of one opportunity counted when costing a merchant's first
/// batch, so a deep opportunity does not demand all of its capital up front.
pub(super) const FIRST_BATCH_MAX_UNITS: f64 = 10.0;

/// Strength of the quadratic push on an external price once net trade passes
/// its daily capacity: the share of the price moved per unit of
/// (excess + excess squared), where excess is the overshoot as a share of
/// capacity. The total push is still capped by [`MAX_FLOW_STEP`].
pub(super) const FLOW_ACCEL_RATE: f64 = 0.005;

/// Chance a momentum roll goes up when the price is healthy: a fair coin.
pub(super) const MOMENTUM_BASE_UP_CHANCE: f64 = 0.5;

/// Extra chance of an upward momentum roll for a price near zero, added to
/// [`MOMENTUM_BASE_UP_CHANCE`] and scaled by how far the price is under the
/// floor threshold: at a price of zero the chance reaches 95%.
pub(super) const MOMENTUM_FLOOR_UP_BOOST: f64 = 0.45;

/// Share of a trade's gross margin (before the handling fee) a merchant will
/// spend on port handling; the rest is its profit.
pub(super) const HANDLING_MARGIN_SHARE: f64 = 0.5;

/// Share of the configured minimum margin ([`ExternalMarketData::min_margin`])
/// a trade must clear its landed cost by to be opened: half, since the margin
/// is the target price and not the hurdle to start a deal.
pub(super) const MARGIN_HURDLE_SHARE: f64 = 0.5;

/// Smallest step by which a handling bid moves per round, whatever the
/// scenario's configured deal step, so bidding always makes progress.
pub(super) const MIN_DEAL_STEP: f64 = 0.01;

/// Default share of a good's price a shipment costs, each way.
pub(super) const DEFAULT_TRANSPORT_RATE: f64 = 0.10;

/// Default for how many times slower the external price moves than a local one.
pub(super) const DEFAULT_AMV_SENSITIVITY_DIVISOR: f64 = 1000.0;

/// Default legacy daily random step of an external price.
pub(super) const DEFAULT_VOLATILITY: f64 = 0.002;

/// Default share of the gap to base an external price closes each day.
pub(super) const DEFAULT_MEAN_REVERSION: f64 = 0.02;

/// Default units of port handling one unit of bulk needs.
pub(super) const DEFAULT_HANDLING_PER_BULK: f64 = 0.05;

/// Default least bulk a unit of any good counts as.
pub(super) const DEFAULT_MIN_BULK: f64 = 0.1;

/// Default days of local time a merchant's crew spends per unit of handling.
pub(super) const DEFAULT_CREW_PER_HANDLING: f64 = 0.25;

/// Default share a trade must clear the band edge by to be worth doing.
pub(super) const DEFAULT_MIN_MARGIN: f64 = 0.02;

/// Default days of its basic needs a founder puts into a merchant.
pub(super) const DEFAULT_MERCHANT_CAPITAL_DAYS: f64 = 40.0;

/// Default days a merchant may trade nothing and hold nothing before it
/// winds up.
pub(super) const DEFAULT_MERCHANT_IDLE_DAYS: u32 = 60;
