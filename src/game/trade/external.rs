//! The live external market: its goods, price walk, trade terms and bands.

use std::collections::BTreeMap;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::game::config::MIN_PRICE;
use crate::game::firm::Firm;
use crate::game::market::Market;

use super::*;

/// # External Market
///
/// The outside world's prices, and the record of what crossed to it.
///
/// A market with none (`None` on [`Market::external`]) trades nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalMarket {
    /// Each tradeable good's live price, by good id.
    pub goods: BTreeMap<usize, ExternalGood>,
    /// Default transport share, each way. A good's own rate overrides it.
    pub transport_rate: f64,
    /// How many times slower an external price moves than a local one.
    pub amv_sensitivity_divisor: f64,
    /// Legacy daily random step, as a share of base.
    pub volatility: f64,
    /// Refresh intervals (in days) for the 3 global price momentum layers.
    pub momentum_intervals: [u64; 3],
    /// Per-layer random momentum roll range (+/- this fraction).
    pub momentum_range: f64,
    /// Default daily net volume per good the global market absorbs before
    /// price movement accelerates.
    /// TODO(future): connect to `globe_stats` global pops/firms/consumption.
    pub default_capacity: f64,
    /// Share of the gap to base closed a day.
    pub mean_reversion: f64,
    /// Port handling units per unit of bulk.
    pub handling_per_bulk: f64,
    /// Least bulk a unit counts as.
    pub min_bulk: f64,
    /// Crew days per unit of port handling.
    pub crew_per_handling: f64,
    /// Share a trade must clear the band edge by.
    pub min_margin: f64,
    /// Days of basic needs a merchant founder puts in.
    pub merchant_capital_days: f64,
    /// Idle days before a merchant winds up.
    pub merchant_idle_days: u32,
    /// Today's trade. [`run_trade_phase`] starts it over.
    pub today: TradeDayStats,
    /// Every day's trade, summed.
    pub total: TradeDayStats,
    /// Days of trade run.
    pub days: u64,
    /// Rolling EMA of daily border coin inflow.
    pub rolling_border_in: f64,
    /// Rolling EMA of daily border coin outflow.
    pub rolling_border_out: f64,
    /// Signed rolling trade imbalance in `[-1.0, +1.0]`: `+1.0` = pure import
    /// coin drain, `-1.0` = pure export coin inflow, `0.0` = balanced or idle.
    pub trade_imbalance: f64,
    /// Last day count folded into `trade_imbalance`, to avoid double counting.
    pub(super) imbalance_days: u64,
    /// Today's chances to trade, best gap first.
    pub opportunities: Vec<Opportunity>,
    /// Snapshot of `Self::trade_potential` taken at the end of the last trade
    /// phase, for telemetry. Zero before any trade phase has run.
    pub last_trade_potential: f64,
}

impl Default for ExternalMarket {
    fn default() -> Self {
        Self::from_data(&ExternalMarketData::default())
    }
}

impl ExternalMarket {
    /// # New
    ///
    /// An empty external market: default settings and no goods.
    pub fn new() -> Self {
        Self::default()
    }

    /// # From Data
    ///
    /// The live market for `data`: each good starts at its base price.
    pub fn from_data(data: &ExternalMarketData) -> Self {
        let goods = data
            .goods
            .iter()
            .map(|(&id, row)| {
                (
                    id,
                    ExternalGood::new(
                        row.base_price,
                        row.transport_rate.unwrap_or(data.transport_rate),
                        row.capacity.unwrap_or(data.default_capacity),
                    ),
                )
            })
            .collect();
        Self {
            goods,
            transport_rate: data.transport_rate,
            amv_sensitivity_divisor: data.amv_sensitivity_divisor,
            volatility: data.volatility,
            momentum_intervals: data.momentum_intervals,
            momentum_range: data.momentum_range,
            default_capacity: data.default_capacity,
            mean_reversion: data.mean_reversion,
            handling_per_bulk: data.handling_per_bulk,
            min_bulk: data.min_bulk,
            crew_per_handling: data.crew_per_handling,
            min_margin: data.min_margin,
            merchant_capital_days: data.merchant_capital_days,
            merchant_idle_days: data.merchant_idle_days,
            today: TradeDayStats::default(),
            total: TradeDayStats::default(),
            days: 0,
            rolling_border_in: 0.0,
            rolling_border_out: 0.0,
            trade_imbalance: 0.0,
            imbalance_days: 0,
            opportunities: Vec::new(),
            last_trade_potential: 0.0,
        }
    }

    /// # First Batch Cost
    ///
    /// The coin a merchant needs to run a real first trade batch: the cost of
    /// up to 10 units, with every cost in [`Opportunity::unit_cost`] (handling and
    /// local crew at `time_price` included), of the cheapest opportunity that
    /// has a whole unit to trade. `0.0` when there is none.
    pub fn first_batch_cost(&self, time_price: f64) -> f64 {
        let need = self
            .opportunities
            .iter()
            .filter(|op| op.units >= 1.0)
            .map(|op| op.unit_cost(self.crew_per_handling, time_price) * op.units.min(FIRST_BATCH_MAX_UNITS))
            .fold(f64::INFINITY, f64::min);
        if need.is_finite() { need } else { 0.0 }
    }

    /// # Trade Terms
    ///
    /// The day's profitable [`Self::opportunities`] in the terms a process is
    /// scored on: the daily `(profit, cost)`, each opportunity's units (the
    /// whole units the day's depth lets trade, [`Opportunity::units`]) times its
    /// [`Opportunity::unit_profit`] and [`Opportunity::unit_cost`] at `time_price`,
    /// summed. Opportunities with no units, no cost or no profit add nothing.
    /// `(0.0, 0.0)` when there are none.
    pub fn trade_terms(&self, time_price: f64) -> (f64, f64) {
        let (mut profit, mut cost) = (0.0, 0.0);
        for op in &self.opportunities {
            let units = op.units.max(0.0);
            let unit_cost = op.unit_cost(self.crew_per_handling, time_price);
            let unit_profit = op.unit_profit(self.crew_per_handling, time_price);
            if units <= 0.0 || unit_cost <= 0.0 || unit_profit <= 0.0 || !unit_profit.is_finite() {
                continue;
            }
            profit += units * unit_profit;
            cost += units * unit_cost;
        }
        (profit, cost)
    }

    /// # Trade Potential
    ///
    /// How profitable the day's [`Self::opportunities`] are, read like the
    /// profit margin of a process: the return on the coin a trader would lay
    /// out. It is the profit of every profitable opportunity over its cost,
    /// each weighted by the whole units the day's depth lets trade
    /// ([`Opportunity::units`]):
    ///
    /// `trade_potential = Σ(units × unit_profit) / Σ(units × unit_cost)`
    ///
    /// with both from [`Opportunity::unit_profit`] / [`Opportunity::unit_cost`],
    /// summed by [`Self::trade_terms`] (handling, local crew at `time_price` and
    /// tariffs included). A 0.30 is a
    /// 30% return on the capital. It is `0.0` with no opportunities, or when
    /// none has both positive units and positive profit, and it rises with
    /// any opportunity's margin.
    pub fn trade_potential(&self, time_price: f64) -> f64 {
        let (profit, cost) = self.trade_terms(time_price);
        if cost > 0.0 { profit / cost } else { 0.0 }
    }


    /// # Price
    ///
    /// The external price of `good`, or `None` when it has none.
    pub fn price(&self, good: usize) -> Option<f64> {
        self.goods.get(&good).map(|row| row.price)
    }

    /// # Handling Units
    ///
    /// Units of port handling one unit of a good of `bulk` needs.
    ///
    /// `bulk` is held to at least [`Self::min_bulk`]. Returns that bulk times
    /// [`Self::handling_per_bulk`].
    pub fn handling_units(&self, bulk: f64) -> f64 {
        bulk.max(self.min_bulk) * self.handling_per_bulk
    }

    /// # Band
    ///
    /// The price band of `good`, or `None` when it has no external price.
    ///
    /// `import_tariff` and `export_tariff` are the nation's shares,
    /// `handling_price` is coin per unit of port handling and `bulk` the
    /// good's bulk per unit, see [`Self::handling_units`].
    pub fn band(
        &self,
        good: usize,
        import_tariff: f64,
        export_tariff: f64,
        handling_price: f64,
        bulk: f64,
    ) -> Option<PriceBand> {
        self.band_with_subvention(good, import_tariff, export_tariff, 0.0, 0.0, handling_price, bulk)
    }

    /// # Band With Subvention
    ///
    /// [`Self::band`] with the nation's subvention shares as well:
    /// `import_subvention` lowers the landed cost of an import and
    /// `export_subvention` raises what an export nets, each by that share of the
    /// external price. The import cost is never below 0.
    #[allow(clippy::too_many_arguments)]
    pub fn band_with_subvention(
        &self,
        good: usize,
        import_tariff: f64,
        export_tariff: f64,
        import_subvention: f64,
        export_subvention: f64,
        handling_price: f64,
        bulk: f64,
    ) -> Option<PriceBand> {
        let row = self.goods.get(&good)?;
        let handling_units = self.handling_units(bulk);
        let fee = handling_price.max(0.0) * handling_units;
        let (import_tariff, export_tariff) = (import_tariff.max(0.0), export_tariff.max(0.0));
        let (import_subvention, export_subvention) = (import_subvention.max(0.0), export_subvention.max(0.0));
        let import_cost = row.price * (1.0 + row.transport_rate + import_tariff - import_subvention).max(0.0) + fee;
        let export_net = row.price * (1.0 - row.transport_rate - export_tariff + export_subvention) - fee;
        Some(PriceBand {
            ext_price: row.price,
            transport_rate: row.transport_rate,
            import_tariff,
            export_tariff,
            import_subvention,
            export_subvention,
            handling_units,
            handling_price,
            import_cost,
            export_net,
        })
    }

    /// # Walk Step
    ///
    /// One day of the mean-reverting random walk, on one price.
    ///
    /// `noise` is a draw from about `-1..=1`. The price closes
    /// `mean_reversion` of its gap to `base` and steps `volatility` times
    /// `base` times `noise`. Returns the new price, held within
    /// [`PRICE_SWING`] times `base` either way and at least [`MIN_PRICE`].
    pub fn walk_step(price: f64, base: f64, mean_reversion: f64, volatility: f64, noise: f64) -> f64 {
        let next = price + mean_reversion * (base - price) + volatility * base * noise;
        next.clamp(base / PRICE_SWING, base * PRICE_SWING).max(MIN_PRICE)
    }

    /// # Flow Step
    ///
    /// The external price after `net_import` units were imported net of
    /// exports, against a market `depth` units deep.
    ///
    /// A local price moves [`LOCAL_AMV_STEP`] of itself on a full imbalance.
    /// The external price moves that over `divisor`, so it is about a
    /// thousand times slower by default. Net imports raise it and net exports
    /// lower it. Returns the new price.
    pub fn flow_step(price: f64, net_import: f64, depth: f64, divisor: f64) -> f64 {
        let imbalance = (net_import / depth.max(1.0)).clamp(-1.0, 1.0);
        (price * (1.0 + LOCAL_AMV_STEP * imbalance / divisor.max(1.0))).max(MIN_PRICE)
    }

    /// # Flow Step With Capacity
    ///
    /// The external price after `net_import` units were imported net of
    /// exports, accounting for the global market's daily `capacity`.
    ///
    /// Imports and exports are never hard-capped by `capacity`. Within
    /// `capacity`, the external price takes the gentle [`Self::flow_step`]
    /// nudge. Once `|net_import|` exceeds `capacity`, every step past
    /// `capacity` accelerates the price movement quadratically (up on heavy
    /// net imports, down on heavy net exports), clamped to `+/-MAX_FLOW_STEP`
    /// per day so extreme volume never NaNs or blows up.
    pub fn flow_step_with_capacity(
        price: f64,
        net_import: f64,
        depth: f64,
        divisor: f64,
        capacity: f64,
    ) -> f64 {
        let cap = capacity.max(1.0);
        let imbalance = (net_import / depth.max(1.0)).clamp(-1.0, 1.0);
        let gentle = LOCAL_AMV_STEP * imbalance / divisor.max(1.0);
        let abs_net = net_import.abs();
        let accel = if abs_net > cap {
            let excess = (abs_net - cap) / cap;
            FLOW_ACCEL_RATE * (excess + excess * excess) * net_import.signum()
        } else {
            0.0
        };
        let step = (gentle + accel).clamp(-MAX_FLOW_STEP, MAX_FLOW_STEP);
        (price * (1.0 + step)).max(MIN_PRICE)
    }

    /// # Roll Momentum Layer
    ///
    /// Rolls one layer's momentum value in `[-range, +range]`. When `price`
    /// dips below [`PRICE_FLOOR_THRESHOLD`] (`0.1`), the probability of an
    /// upward roll increases smoothly toward 95% as price approaches 0, so the
    /// global market can never bottom out like a local market.
    pub fn roll_momentum_layer(rng: &mut impl Rng, price: f64, range: f64) -> f64 {
        if !(range.is_finite() && range > 0.0) {
            return 0.0;
        }
        let bias = if price < PRICE_FLOOR_THRESHOLD {
            ((PRICE_FLOOR_THRESHOLD - price) / PRICE_FLOOR_THRESHOLD).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p_up = MOMENTUM_BASE_UP_CHANCE + MOMENTUM_FLOOR_UP_BOOST * bias;
        let magnitude = rng.r#gen::<f64>() * range;
        if rng.r#gen::<f64>() < p_up { magnitude } else { -magnitude }
    }

    /// # Update Trade Imbalance
    ///
    /// Folds one day's total border coin inflow and outflow into the rolling
    /// EMA and recomputes [`Self::trade_imbalance`] in `[-1.0, +1.0]`.
    pub fn update_trade_imbalance(&mut self, border_in: f64, border_out: f64) {
        self.rolling_border_in =
            (1.0 - IMBALANCE_EMA_ALPHA) * self.rolling_border_in + IMBALANCE_EMA_ALPHA * border_in.max(0.0);
        self.rolling_border_out =
            (1.0 - IMBALANCE_EMA_ALPHA) * self.rolling_border_out + IMBALANCE_EMA_ALPHA * border_out.max(0.0);
        let total = self.rolling_border_in + self.rolling_border_out;
        self.trade_imbalance = if total > EPS {
            ((self.rolling_border_out - self.rolling_border_in) / total).clamp(-1.0, 1.0)
        } else {
            0.0
        };
    }

    /// # Sweep Foreign Trader
    ///
    /// Sweeps the foreign trader out over the border at the day's close and
    /// books what it took on both [`Self::today`] and [`Self::total`].
    ///
    /// [`run_trade_phase`] folds the day into the total before the trader has
    /// sold its imports, so its sweep, which is most of the coin that leaves
    /// the border, comes after. Booking it here keeps the total's
    /// `border_out` in step with the day's ledger. Returns nothing.
    pub fn sweep_foreign_trader(&mut self, market: &Market, trader: &mut Firm) {
        let mut swept = TradeDayStats::default();
        sweep_foreign_trader(market, trader, &mut swept);
        self.today.add(&swept);
        self.total.add(&swept);
        if self.days > self.imbalance_days {
            self.update_trade_imbalance(self.today.border_in_total(), self.today.border_out_total());
            self.imbalance_days = self.days;
        }
    }

    /// # Step Prices
    ///
    /// Moves every external price one day.
    ///
    /// Each good refreshes any of its 3 momentum layers whose interval divides
    /// [`Self::days`] (default 1, 10, and 50 days, rolling in `+/-momentum_range`
    /// with an upward bias when `price < 0.1`), sums all three layers daily
    /// alongside gentle mean reversion toward `base_price`, and then applies
    /// [`Self::flow_step_with_capacity`] on its net import in `net_import`.
    pub fn step_prices(&mut self, seed: u64, net_import: &BTreeMap<usize, f64>, depth: &BTreeMap<usize, f64>) {
        let (reversion, divisor) = (self.mean_reversion, self.amv_sensitivity_divisor);
        let (intervals, range, day) = (self.momentum_intervals, self.momentum_range, self.days);
        for (&good, row) in self.goods.iter_mut() {
            let mut rng = StdRng::seed_from_u64(seed ^ (good as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            for (layer, &interval) in intervals.iter().enumerate() {
                if interval > 0 && day % interval == 0 {
                    row.momentum[layer] = Self::roll_momentum_layer(&mut rng, row.price, range);
                }
            }
            let combined = row.momentum[0] + row.momentum[1] + row.momentum[2];
            let floor = (row.base_price / PRICE_SWING).max(PRICE_HARD_FLOOR).max(MIN_PRICE);
            let ceil = (row.base_price * PRICE_SWING).max(floor);
            let mut price = (row.price * (1.0 + combined) + reversion * (row.base_price - row.price))
                .clamp(floor, ceil);
            let net = net_import.get(&good).copied().unwrap_or(0.0);
            if net != 0.0 {
                let d = depth.get(&good).copied().unwrap_or(1.0);
                price = Self::flow_step_with_capacity(price, net, d, divisor, row.capacity).clamp(floor, ceil);
            }
            row.price = price;
        }
    }
}
