//! Trade across the border: the external market, the price band around it,
//! and the merchants and foreign traders who move goods through it.
//!
//! The outside world is an [`ExternalMarket`]: for each tradeable good an
//! effectively endless supply and demand at one price. That price drifts
//! slowly: a small mean-reverting random walk around an explicit base price,
//! plus a push from the day's net trade that is [`LOCAL_AMV_STEP`] over
//! [`ExternalMarket::amv_sensitivity_divisor`] (1,000 by default) of what the
//! same imbalance would do to a local price.
//!
//! Around that price sits a band set by transport, tariffs and the cost of
//! port handling, see [`PriceBand`]. A local price inside the band trades
//! nothing. A local price above [`PriceBand::import_cost`] pays someone to
//! import. A local price under [`PriceBand::export_net`] pays someone to export.
//!
//! Both are done by traders, in the market day, see [`run_trade_phase`]:
//!
//! 1. **Local merchants** are real firms, see [`Merchant`]. They buy
//!    `port_handling` from the local docks and hire local crew with local
//!    time, so the dock fees, the crew's wages and the arbitrage profit all
//!    stay in the market. Only the price of the goods themselves crosses the
//!    border, as [`CoinFlows::border_out`] on an import and
//!    [`CoinFlows::border_in`] on an export. They act first.
//! 2. **Foreign traders** fill whatever profitable port handling the local
//!    merchants left, so trade works from the first day. They are one
//!    transient firm a day, paid in from the border for what they spend here
//!    (dock fees, tariffs, the goods they buy) and swept back out at the
//!    day's close for what they take (their sales), see
//!    [`sweep_foreign_trader`].
//!
//! Every coin that crosses the border is booked, so the ledger still
//! balances.
//!
//! [`CoinFlows::border_in`]: crate::game::ledger::CoinFlows::border_in
//! [`CoinFlows::border_out`]: crate::game::ledger::CoinFlows::border_out

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::Deserialize;

use crate::game::actor::Actor;
use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::{Good, TIME};
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::{Pop, SellOffer, ShopBook};

/// Good id of the daily dock throughput service. Matches the world data.
pub const PORT_HANDLING: usize = 120;

/// Id of the transient foreign trading firm, see [`foreign_trader`].
pub const FOREIGN_TRADER_ID: usize = usize::MAX / 2;

/// The share a local price moves in a day on a full imbalance of its good.
///
/// The external price moves this over [`ExternalMarket::amv_sensitivity_divisor`].
pub const LOCAL_AMV_STEP: f64 = 0.05;

/// Gap over the band, as a share of the band edge, at which a trade reaches
/// the good's whole daily depth.
const GAP_FULL: f64 = 0.25;

/// Most of a good's posted local offers an export may take in a day.
const EXPORT_SHARE: f64 = 0.5;

/// How far a held import's ask floor falls each day it sits unsold.
const FLOOR_DECAY: f64 = 0.97;

/// The external price is held within this many times its base, either way.
const PRICE_SWING: f64 = 10.0;

/// # Is Tradeable
///
/// Whether `good` may cross the border of `market`.
///
/// A good tagged untradeable, restricted, immobile, skill, auctioned or land
/// use, a share, and a good that is an active currency of `market` stay
/// home, as does a good `factuals` does not know. Labor and local services
/// are restricted in the world data. Returns that check.
pub fn is_tradeable(factuals: &Factuals, market: &Market, good: usize) -> bool {
    let Some(row) = factuals.get_good(good) else {
        return false;
    };
    !(row.is_untradeable()
        || row.is_restricted()
        || row.is_immobile()
        || row.is_skill()
        || row.is_auctioned()
        || row.is_land_use()
        || row.is_share()
        || market.is_currency(factuals, good))
}

// ---------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------

/// One good's row of [`ExternalMarketData`].
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalGoodData {
    /// The price the external market centers on, in the principal currency.
    pub base_price: f64,
    /// This good's transport rate, or `None` for the market's.
    pub transport_rate: Option<f64>,
}

/// # External Market Data
///
/// The fixed definition of an external market, loaded from
/// `external_market.toml`: the world's defaults, then a scenario's override.
///
/// TODO(future): global technology and the processes open to the world should
/// push and pull these base prices, a good getting cheaper abroad as the
/// world learns to make it. For now they are defined explicitly.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalMarketData {
    /// Share of a good's price a shipment costs, each way.
    pub transport_rate: f64,
    /// How many times slower the external price moves than a local one
    /// from the same net trade.
    pub amv_sensitivity_divisor: f64,
    /// Daily random step of an external price, as a share of its base.
    pub volatility: f64,
    /// Share of the gap to its base an external price closes each day.
    pub mean_reversion: f64,
    /// Units of port handling one unit of bulk needs.
    pub handling_per_bulk: f64,
    /// Least bulk a unit of any good counts as, so a light good still uses
    /// some port handling.
    pub min_bulk: f64,
    /// Days of local time a merchant's crew spends per unit of port handling.
    pub crew_per_handling: f64,
    /// Share a trade must clear the band edge by before it is worth doing.
    pub min_margin: f64,
    /// Chance a day that a pop founds a merchant firm, while arbitrage pays.
    pub merchant_found_chance: f64,
    /// Days of its basic needs a founder puts into a merchant.
    pub merchant_capital_days: f64,
    /// Days a merchant may trade nothing and hold nothing before it winds up.
    pub merchant_idle_days: u32,
    /// Each tradeable good, by id.
    pub goods: BTreeMap<usize, ExternalGoodData>,
}

impl Default for ExternalMarketData {
    fn default() -> Self {
        Self {
            transport_rate: 0.10,
            amv_sensitivity_divisor: 1000.0,
            volatility: 0.002,
            mean_reversion: 0.02,
            handling_per_bulk: 0.05,
            min_bulk: 0.1,
            crew_per_handling: 0.25,
            min_margin: 0.02,
            merchant_found_chance: 0.02,
            merchant_capital_days: 40.0,
            merchant_idle_days: 60,
            goods: BTreeMap::new(),
        }
    }
}

/// An external market file that could not be read or applied.
#[derive(Debug)]
pub enum ExternalMarketLoadError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    /// A row names a good the world does not have.
    UnknownGood(String),
    /// A value is out of range, or a good is listed twice.
    Invalid(String),
}

impl fmt::Display for ExternalMarketLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "read external market: {err}"),
            Self::Toml(err) => write!(f, "parse external market: {err}"),
            Self::UnknownGood(name) => write!(f, "external market names unknown good {name}"),
            Self::Invalid(msg) => write!(f, "external market: {msg}"),
        }
    }
}

impl std::error::Error for ExternalMarketLoadError {}

/// One `[[goods]]` row of an external market file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalGoodRow {
    name: String,
    base_price: f64,
    #[serde(default)]
    transport_rate: Option<f64>,
}

/// An external market file. Every key is optional, so a scenario can
/// override one value or one good.
#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ExternalFile {
    transport_rate: Option<f64>,
    amv_sensitivity_divisor: Option<f64>,
    volatility: Option<f64>,
    mean_reversion: Option<f64>,
    handling_per_bulk: Option<f64>,
    min_bulk: Option<f64>,
    crew_per_handling: Option<f64>,
    min_margin: Option<f64>,
    merchant_found_chance: Option<f64>,
    merchant_capital_days: Option<f64>,
    merchant_idle_days: Option<u32>,
    #[serde(default)]
    goods: Vec<ExternalGoodRow>,
}

/// # Check Range
///
/// Errors unless `value` is finite and within `low..=high`.
fn check_range(name: &str, value: f64, low: f64, high: f64) -> Result<f64, ExternalMarketLoadError> {
    if value.is_finite() && value >= low && value <= high {
        Ok(value)
    } else {
        Err(ExternalMarketLoadError::Invalid(format!("{name} must be within {low}..={high}, got {value}")))
    }
}

impl ExternalMarketData {
    /// # Load From Toml
    ///
    /// `text` is an external market file and `goods` the world's goods, to
    /// resolve names.
    ///
    /// Starts from [`Self::default`] and applies the file, see
    /// [`Self::apply_toml`]. Returns that data, or the first error.
    pub fn load_from_toml(text: &str, goods: &HashMap<usize, Good>) -> Result<Self, ExternalMarketLoadError> {
        let mut data = Self::default();
        data.apply_toml(text, goods)?;
        Ok(data)
    }

    /// # Load From Path
    ///
    /// `path` is an external market file. Reads it and loads it with
    /// [`Self::load_from_toml`]. Returns that data, or the first error.
    pub fn load_from_path(path: impl AsRef<Path>, goods: &HashMap<usize, Good>) -> Result<Self, ExternalMarketLoadError> {
        let text = std::fs::read_to_string(path.as_ref()).map_err(ExternalMarketLoadError::Io)?;
        Self::load_from_toml(&text, goods)
    }

    /// # Apply Path
    ///
    /// Reads the file at `path` and applies it with [`Self::apply_toml`].
    pub fn apply_path(&mut self, path: impl AsRef<Path>, goods: &HashMap<usize, Good>) -> Result<(), ExternalMarketLoadError> {
        let text = std::fs::read_to_string(path.as_ref()).map_err(ExternalMarketLoadError::Io)?;
        self.apply_toml(&text, goods)
    }

    /// # Apply Toml
    ///
    /// Lays an external market file over this data. This is how a scenario
    /// overrides the world's defaults.
    ///
    /// A key the file sets replaces this data's value. A good the file lists
    /// replaces that good's row, and one the file leaves out is kept. A good
    /// name must be in `goods`, a good appears once in a file, a base price
    /// is finite and above 0, and each rate is finite and within its range.
    /// Nothing is applied on an error. Returns the first error.
    pub fn apply_toml(&mut self, text: &str, goods: &HashMap<usize, Good>) -> Result<(), ExternalMarketLoadError> {
        let file: ExternalFile = toml::from_str(text).map_err(ExternalMarketLoadError::Toml)?;
        let mut next = self.clone();
        if let Some(v) = file.transport_rate {
            next.transport_rate = check_range("transport_rate", v, 0.0, 0.9)?;
        }
        if let Some(v) = file.amv_sensitivity_divisor {
            next.amv_sensitivity_divisor = check_range("amv_sensitivity_divisor", v, 1.0, 1e9)?;
        }
        if let Some(v) = file.volatility {
            next.volatility = check_range("volatility", v, 0.0, 1.0)?;
        }
        if let Some(v) = file.mean_reversion {
            next.mean_reversion = check_range("mean_reversion", v, 0.0, 1.0)?;
        }
        if let Some(v) = file.handling_per_bulk {
            next.handling_per_bulk = check_range("handling_per_bulk", v, 0.0, 1e6)?;
        }
        if let Some(v) = file.min_bulk {
            next.min_bulk = check_range("min_bulk", v, 0.0, 1e6)?;
        }
        if let Some(v) = file.crew_per_handling {
            next.crew_per_handling = check_range("crew_per_handling", v, 0.0, 1e6)?;
        }
        if let Some(v) = file.min_margin {
            next.min_margin = check_range("min_margin", v, 0.0, 10.0)?;
        }
        if let Some(v) = file.merchant_found_chance {
            next.merchant_found_chance = check_range("merchant_found_chance", v, 0.0, 1.0)?;
        }
        if let Some(v) = file.merchant_capital_days {
            next.merchant_capital_days = check_range("merchant_capital_days", v, 0.0, 1e6)?;
        }
        if let Some(v) = file.merchant_idle_days {
            next.merchant_idle_days = v;
        }
        let by_name: HashMap<&str, usize> = goods.iter().map(|(&id, good)| (good.name.as_str(), id)).collect();
        let mut seen = HashSet::new();
        for row in file.goods {
            let Some(&id) = by_name.get(row.name.as_str()) else {
                return Err(ExternalMarketLoadError::UnknownGood(row.name));
            };
            if !seen.insert(id) {
                return Err(ExternalMarketLoadError::Invalid(format!("good {} is listed twice", row.name)));
            }
            if !(row.base_price.is_finite() && row.base_price > 0.0) {
                return Err(ExternalMarketLoadError::Invalid(format!("base_price of {} must be above 0", row.name)));
            }
            let transport_rate = match row.transport_rate {
                Some(v) => Some(check_range("transport_rate", v, 0.0, 0.9)?),
                None => None,
            };
            next.goods.insert(id, ExternalGoodData { base_price: row.base_price, transport_rate });
        }
        *self = next;
        Ok(())
    }
}

// ---------------------------------------------------------------------
// The live external market
// ---------------------------------------------------------------------

/// One good's live external price.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalGood {
    /// The price the walk reverts to.
    pub base_price: f64,
    /// Today's price, in the principal currency.
    pub price: f64,
    /// This good's transport rate, each way.
    pub transport_rate: f64,
}

/// One good's trade in a day, in units.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GoodFlow {
    pub import_units: f64,
    pub export_units: f64,
}

/// # Trade Day Stats
///
/// What crossed the border in one day, or over many days when summed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TradeDayStats {
    /// Units imported.
    pub import_units: f64,
    /// Units exported.
    pub export_units: f64,
    /// Imports at the external price, before transport and tariff.
    pub import_value: f64,
    /// Exports at the external price, before transport and tariff.
    pub export_value: f64,
    /// Tariff coin the nation took on imports.
    pub import_tariffs: f64,
    /// Tariff coin the nation took on exports.
    pub export_tariffs: f64,
    /// Units traded by local merchants.
    pub local_units: f64,
    /// Units traded by foreign traders.
    pub foreign_units: f64,
    /// Port handling units bought.
    pub handling_units: f64,
    /// Coin paid to docks for port handling.
    pub handling_paid: f64,
    /// Coin paid to local crews, by local merchants.
    pub crew_wages: f64,
    /// Coin that came in from the border, by currency good.
    pub border_in: BTreeMap<usize, f64>,
    /// Coin that left over the border, by currency good.
    pub border_out: BTreeMap<usize, f64>,
    /// Each good's units, by good id.
    pub by_good: BTreeMap<usize, GoodFlow>,
}

impl TradeDayStats {
    /// # Foreign Share
    ///
    /// The share of traded units foreign traders moved. 0 with no trade.
    pub fn foreign_share(&self) -> f64 {
        let total = self.local_units + self.foreign_units;
        if total > 0.0 { self.foreign_units / total } else { 0.0 }
    }

    /// # Border In Total
    ///
    /// All coin that came in, over every currency.
    pub fn border_in_total(&self) -> f64 {
        self.border_in.values().sum()
    }

    /// # Border Out Total
    ///
    /// All coin that left, over every currency.
    pub fn border_out_total(&self) -> f64 {
        self.border_out.values().sum()
    }

    /// # Add
    ///
    /// Adds `other` into these totals.
    pub fn add(&mut self, other: &TradeDayStats) {
        self.import_units += other.import_units;
        self.export_units += other.export_units;
        self.import_value += other.import_value;
        self.export_value += other.export_value;
        self.import_tariffs += other.import_tariffs;
        self.export_tariffs += other.export_tariffs;
        self.local_units += other.local_units;
        self.foreign_units += other.foreign_units;
        self.handling_units += other.handling_units;
        self.handling_paid += other.handling_paid;
        self.crew_wages += other.crew_wages;
        for (&coin, &units) in &other.border_in {
            *self.border_in.entry(coin).or_insert(0.0) += units;
        }
        for (&coin, &units) in &other.border_out {
            *self.border_out.entry(coin).or_insert(0.0) += units;
        }
        for (&good, flow) in &other.by_good {
            let row = self.by_good.entry(good).or_default();
            row.import_units += flow.import_units;
            row.export_units += flow.export_units;
        }
    }
}

/// Which way a good crosses the border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradeDirection {
    Import,
    Export,
}

/// # Price Band
///
/// The prices a local price floats within for one good.
///
/// `import_cost = ext * (1 + transport + import_tariff) + handling_price *
/// handling_units` and `export_net = ext * (1 - transport - export_tariff) -
/// handling_price * handling_units`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceBand {
    /// The external price.
    pub ext_price: f64,
    /// Transport share, each way.
    pub transport_rate: f64,
    /// Tariff share on an import.
    pub import_tariff: f64,
    /// Tariff share on an export.
    pub export_tariff: f64,
    /// Units of port handling one unit of the good needs.
    pub handling_units: f64,
    /// Coin per unit of port handling.
    pub handling_price: f64,
    /// What an importer pays to land one unit here, the local price above
    /// which importing pays.
    pub import_cost: f64,
    /// What an exporter nets from one unit, the local price under which
    /// exporting pays.
    pub export_net: f64,
}

/// One good's chance to trade today.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opportunity {
    pub good: usize,
    pub direction: TradeDirection,
    /// How far the local price is outside the band, as a share of the edge.
    pub gap: f64,
    /// The local price.
    pub local_price: f64,
    /// The band.
    pub band: PriceBand,
    /// Whole units the day's depth lets be traded.
    pub units: f64,
}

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
    /// Daily random step, as a share of base.
    pub volatility: f64,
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
    /// Daily chance of founding a merchant while arbitrage pays.
    pub merchant_found_chance: f64,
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
    /// Today's chances to trade, best gap first.
    pub opportunities: Vec<Opportunity>,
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
                    ExternalGood {
                        base_price: row.base_price,
                        price: row.base_price,
                        transport_rate: row.transport_rate.unwrap_or(data.transport_rate),
                    },
                )
            })
            .collect();
        Self {
            goods,
            transport_rate: data.transport_rate,
            amv_sensitivity_divisor: data.amv_sensitivity_divisor,
            volatility: data.volatility,
            mean_reversion: data.mean_reversion,
            handling_per_bulk: data.handling_per_bulk,
            min_bulk: data.min_bulk,
            crew_per_handling: data.crew_per_handling,
            min_margin: data.min_margin,
            merchant_found_chance: data.merchant_found_chance,
            merchant_capital_days: data.merchant_capital_days,
            merchant_idle_days: data.merchant_idle_days,
            today: TradeDayStats::default(),
            total: TradeDayStats::default(),
            days: 0,
            opportunities: Vec::new(),
        }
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
        let row = self.goods.get(&good)?;
        let handling_units = self.handling_units(bulk);
        let fee = handling_price.max(0.0) * handling_units;
        let import_cost = row.price * (1.0 + row.transport_rate + import_tariff.max(0.0)) + fee;
        let export_net = row.price * (1.0 - row.transport_rate - export_tariff.max(0.0)) - fee;
        Some(PriceBand {
            ext_price: row.price,
            transport_rate: row.transport_rate,
            import_tariff: import_tariff.max(0.0),
            export_tariff: export_tariff.max(0.0),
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
    }

    /// # Step Prices
    ///
    /// Moves every external price one day.
    ///
    /// Each good takes [`Self::walk_step`] with a noise drawn from a
    /// generator seeded by `seed` and the good, then [`Self::flow_step`] on its
    /// net import in `net_import` against its depth in `depth`. A good
    /// missing from either map has no flow.
    pub fn step_prices(&mut self, seed: u64, net_import: &BTreeMap<usize, f64>, depth: &BTreeMap<usize, f64>) {
        let (reversion, volatility, divisor) = (self.mean_reversion, self.volatility, self.amv_sensitivity_divisor);
        for (&good, row) in self.goods.iter_mut() {
            let mut rng = StdRng::seed_from_u64(seed ^ (good as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            // A sum of three uniforms, centered and scaled to about -1..=1.
            let noise = (rng.r#gen::<f64>() + rng.r#gen::<f64>() + rng.r#gen::<f64>() - 1.5) * (2.0 / 3.0);
            let mut price = Self::walk_step(row.price, row.base_price, reversion, volatility, noise);
            let net = net_import.get(&good).copied().unwrap_or(0.0);
            if net != 0.0 {
                let depth = depth.get(&good).copied().unwrap_or(1.0);
                price = Self::flow_step(price, net, depth, divisor).clamp(row.base_price / PRICE_SWING, row.base_price * PRICE_SWING);
            }
            row.price = price;
        }
    }
}

// ---------------------------------------------------------------------
// Merchants
// ---------------------------------------------------------------------

/// # Merchant
///
/// What marks a [`Firm`] as a trader across the border.
///
/// A merchant has no production line. It spends its coin on port handling,
/// crew, tariffs and the goods themselves, see [`run_trade_phase`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Merchant {
    /// True for the transient foreign trader, which has no owners and works
    /// on coin paid in from the border.
    pub foreign: bool,
    /// Days in a row this merchant traded nothing and held no stock.
    pub idle_days: u32,
    /// Units this merchant has imported, over its life.
    pub imported: f64,
    /// Units this merchant has exported, over its life.
    pub exported: f64,
}

/// # Foreign Trader
///
/// The day's foreign trading firm, with nothing in hand.
///
/// It is [`FOREIGN_TRADER_ID`], carries a foreign [`Merchant`], and is added
/// to the day's firms for the market day only, then swept and dropped, see
/// [`sweep_foreign_trader`].
pub fn foreign_trader() -> Firm {
    let mut firm = Firm::new(FOREIGN_TRADER_ID, "foreign traders".to_string());
    firm.merchant = Some(Merchant { foreign: true, ..Merchant::default() });
    firm
}

/// # Sweep Foreign Trader
///
/// Takes the foreign trader's coin out over the border and books it.
///
/// Every currency of `market` the firm holds is removed and added to
/// `stats.border_out`, and any goods it still holds are dropped (carried
/// home). Returns nothing.
pub fn sweep_foreign_trader(market: &Market, trader: &mut Firm, stats: &mut TradeDayStats) {
    for &coin in &market.currencies {
        let held = trader.holding(coin);
        if held > 0.0 {
            let out = trader.release_good(coin, held);
            if out > 0.0 {
                *stats.border_out.entry(coin).or_insert(0.0) += out;
            }
        }
    }
    trader.property.clear();
}

// ---------------------------------------------------------------------
// The trade phase
// ---------------------------------------------------------------------

/// One offer's share of a planned purchase.
#[derive(Debug, Clone, Copy)]
struct Fill {
    offer: usize,
    take: f64,
    price: f64,
}

/// A good the phase will try to trade today.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    op: Opportunity,
    left: f64,
}

/// # Offer Available
///
/// Units `offer`'s seller can give: the offer, held to the seller's unreserved
/// stock. 0 for a seller that is not in `pops` or `firms`.
fn offer_available(offer: &SellOffer, pops: &[Pop], firms: &[Firm]) -> f64 {
    let held = match offer.seller {
        Actor::Pop(id) => pops
            .iter()
            .find(|p| p.id == id)
            .and_then(|p| p.property.get(&offer.good))
            .map(|row| (row.quantity - row.reserved).max(0.0)),
        Actor::Firm(id) => firms
            .iter()
            .find(|f| f.id == id)
            .and_then(|f| f.property.get(&offer.good))
            .map(|row| (row.quantity - row.reserve).max(0.0)),
        _ => None,
    };
    held.unwrap_or(0.0).min(offer.amount).max(0.0)
}

/// # Offer Price
///
/// What a buyer pays one unit from `offer`: the seller's posted ask, or the
/// market price when it has none. Time costs [`Market::time_price`].
fn offer_price(market: &Market, offer: &SellOffer) -> f64 {
    if offer.good == TIME {
        return market.time_price;
    }
    market
        .deal_asks
        .get(&(offer.seller, offer.good))
        .copied()
        .unwrap_or_else(|| market.price(offer.good))
        .max(MIN_PRICE)
}

/// Everything a day's trade reads and writes.
struct Phase<'a> {
    market: &'a Market,
    factuals: &'a Factuals,
    ext: &'a mut ExternalMarket,
    pops: &'a mut [Pop],
    firms: &'a mut [Firm],
    offers: &'a mut Vec<SellOffer>,
    nation: Option<&'a mut Nation>,
    sales: &'a mut HashMap<(Actor, usize), (f64, f64)>,
    book: &'a mut ShopBook,
    coin: usize,
}

impl Phase<'_> {
    /// # Plan Buy
    ///
    /// Plans a purchase of up to `want` units of `good` off the posted offers.
    ///
    /// Offers go cheapest first, an offer of `buyer` itself is skipped, and
    /// an offer asking more than `max_price` is left. `cash` caps the spend.
    /// With `whole`, each take is cut to whole units. Returns the fills. The
    /// plan changes nothing.
    fn plan_buy(&self, good: usize, want: f64, max_price: Option<f64>, cash: f64, buyer: Actor, whole: bool) -> Vec<Fill> {
        let mut order: Vec<(f64, usize)> = self
            .offers
            .iter()
            .enumerate()
            .filter(|(_, offer)| offer.good == good && offer.amount > 0.0 && offer.seller != buyer)
            .map(|(at, offer)| (offer_price(self.market, offer), at))
            .collect();
        order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        let mut fills = Vec::new();
        let mut still = want;
        let mut cash_left = cash;
        for (price, at) in order {
            if still <= 1e-12 {
                break;
            }
            if max_price.is_some_and(|max| price > max + 1e-12) {
                break;
            }
            let mut take = still.min(offer_available(&self.offers[at], self.pops, self.firms));
            if price > 0.0 {
                take = take.min(cash_left / price);
            }
            if whole {
                take = take.floor();
            }
            if take <= 1e-12 {
                continue;
            }
            still -= take;
            cash_left -= take * price;
            fills.push(Fill { offer: at, take, price });
        }
        fills
    }

    /// # Fills Cost
    ///
    /// The coin and units a plan comes to.
    fn fills_total(fills: &[Fill]) -> (f64, f64) {
        fills.iter().fold((0.0, 0.0), |(units, cost), fill| (units + fill.take, cost + fill.take * fill.price))
    }

    /// # Supply
    ///
    /// Units of `good` the posted offers can give `buyer`.
    fn supply(&self, good: usize, buyer: Actor) -> f64 {
        self.offers
            .iter()
            .filter(|offer| offer.good == good && offer.seller != buyer)
            .map(|offer| offer_available(offer, self.pops, self.firms))
            .sum()
    }

    /// # Execute Fills
    ///
    /// Carries out a plan: `trader` pays each seller and the units leave
    /// them.
    ///
    /// The goods are not added to `trader`, so a caller that keeps them adds
    /// them. A foreign `trader` is paid in from the border for each fill,
    /// booked on `border_in`. A local one pays from its purse, and a fill it
    /// cannot pay is cut. Each sale goes onto the day's `sales` and the
    /// book, as the nation's buys do. Returns the units and coin that moved.
    fn execute_fills(&mut self, trader: &mut Firm, good: usize, fills: &[Fill], foreign: bool) -> (f64, f64) {
        let coin = self.coin;
        let mut units = 0.0;
        let mut spent = 0.0;
        for fill in fills {
            let offer = self.offers[fill.offer];
            let mut take = fill.take.min(offer_available(&offer, self.pops, self.firms));
            if !foreign && fill.price > 0.0 {
                take = take.min(trader.holding(coin) / fill.price);
            }
            if take <= 1e-12 {
                continue;
            }
            let paid = take * fill.price;
            if foreign {
                trader.receive_good(coin, paid);
                *self.ext.today.border_in.entry(coin).or_insert(0.0) += paid;
            }
            let paid = trader.release_good(coin, paid);
            match offer.seller {
                Actor::Pop(id) => {
                    let pop = self.pops.iter_mut().find(|p| p.id == id).expect("seller checked");
                    let row = pop.property.get_mut(&good).expect("seller row checked");
                    row.spend_aged_first(take);
                    row.quantity -= take;
                    row.sold += take;
                    pop.receive_payment(coin, paid);
                }
                Actor::Firm(id) => {
                    let seller = self.firms.iter_mut().find(|f| f.id == id).expect("seller checked");
                    let row = seller.property.get_mut(&good).expect("seller row checked");
                    row.spend_aged_first(take);
                    row.quantity -= take;
                    row.sold += take;
                    seller.budget.sold_value += paid;
                    seller.receive_good(coin, paid);
                }
                _ => continue,
            }
            self.offers[fill.offer].amount = (offer.amount - take).max(0.0);
            let entry = self.sales.entry((offer.seller, good)).or_insert((0.0, 0.0));
            entry.0 += take;
            entry.1 += paid;
            *self.book.volume.entry(good).or_insert(0.0) += take;
            *self.book.deal.traded_units.entry(good).or_insert(0.0) += take;
            *self.book.deal.traded_value.entry(good).or_insert(0.0) += paid;
            units += take;
            spent += paid;
        }
        (units, spent)
    }

    /// # Pay Tariff
    ///
    /// `trader` pays the nation `amount` coin of tariff on `good`.
    ///
    /// A foreign trader is paid in from the border first. The coin goes to
    /// the nation's treasury and onto its tariff revenue, see
    /// [`Nation::receive_tariff`]. With no nation nothing is owed. Returns
    /// the coin paid.
    fn pay_tariff(&mut self, trader: &mut Firm, good: usize, amount: f64, import: bool, foreign: bool) -> f64 {
        if amount <= 0.0 {
            return 0.0;
        }
        let coin = self.coin;
        let Some(nation) = self.nation.as_deref_mut() else {
            return 0.0;
        };
        if foreign {
            trader.receive_good(coin, amount);
            *self.ext.today.border_in.entry(coin).or_insert(0.0) += amount;
        }
        let paid = trader.release_good(coin, amount);
        if paid > 0.0 {
            let categories = self.factuals.get_good(good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
            nation.receive_tariff(coin, good, categories, import, paid);
            if import {
                self.ext.today.import_tariffs += paid;
            } else {
                self.ext.today.export_tariffs += paid;
            }
        }
        paid
    }

    /// # Trade One
    ///
    /// `trader` (the firm at `at`) trades up to `max_units` of one
    /// candidate. Returns the units traded.
    fn trade_one(&mut self, at: usize, cand: &Candidate, max_units: f64) -> f64 {
        let mut trader = std::mem::replace(&mut self.firms[at], Firm::new(usize::MAX, String::new()));
        let done = match cand.op.direction {
            TradeDirection::Import => self.import_inner(&mut trader, cand, max_units),
            TradeDirection::Export => self.export_inner(&mut trader, cand, max_units),
        };
        self.firms[at] = trader;
        done
    }

    /// # Crew Units
    ///
    /// Crew days `trader` needs per unit of a good that takes `handling`
    /// units of port handling. A foreign crew is not local, so it is 0.
    fn crew_per_unit(&self, foreign: bool, handling: f64) -> f64 {
        if foreign { 0.0 } else { handling * self.ext.crew_per_handling }
    }

    /// # Buy Handling And Crew
    ///
    /// Buys the port handling for `units` of a good, and the crew to work it.
    ///
    /// Returns `(handling_cost, crew_cost)` in coin. A plan that cannot be
    /// filled in full buys nothing and returns `None`.
    fn buy_handling_and_crew(
        &mut self,
        trader: &mut Firm,
        units: f64,
        handling: f64,
        foreign: bool,
    ) -> Option<(f64, f64)> {
        let buyer = Actor::Firm(trader.id);
        let need_h = units * handling;
        let cash = if foreign { f64::INFINITY } else { trader.holding(self.coin) };
        let plan_h = self.plan_buy(PORT_HANDLING, need_h, None, cash, buyer, false);
        let (got_h, cost_h) = Self::fills_total(&plan_h);
        if got_h + 1e-9 < need_h {
            return None;
        }
        let need_c = units * self.crew_per_unit(foreign, handling);
        let plan_c = if need_c > 0.0 {
            let plan = self.plan_buy(TIME, need_c, None, f64::INFINITY, buyer, false);
            let (got_c, _) = Self::fills_total(&plan);
            if got_c + 1e-9 < need_c {
                return None;
            }
            plan
        } else {
            Vec::new()
        };
        let (_, cost_c) = Self::fills_total(&plan_c);
        if !foreign && cost_h + cost_c > cash + 1e-9 {
            return None;
        }
        let (h_units, h_paid) = self.execute_fills(trader, PORT_HANDLING, &plan_h, foreign);
        let (_, c_paid) = self.execute_fills(trader, TIME, &plan_c, foreign);
        self.ext.today.handling_units += h_units;
        self.ext.today.handling_paid += h_paid;
        self.ext.today.crew_wages += c_paid;
        trader.budget.input_cost += h_paid + c_paid;
        *self.book.wanted.entry(PORT_HANDLING).or_insert(0.0) += 0.0;
        Some((h_paid, c_paid))
    }

    /// # Import Inner
    ///
    /// `trader` imports up to `max_units` of the candidate good.
    ///
    /// The units are capped by the port handling and crew on offer, by the
    /// trader's purse (a foreign trader has the border's), and by whether the
    /// landed cost beats the local price. The trader buys the handling and
    /// crew, pays the external price and transport over the border (a local
    /// merchant's `border_out`; a foreign trader's goods are paid for abroad),
    /// pays the tariff to the nation, takes the goods and posts them for sale
    /// with an ask no lower than what they cost. Returns the units imported.
    fn import_inner(&mut self, trader: &mut Firm, cand: &Candidate, max_units: f64) -> f64 {
        let good = cand.op.good;
        let band = cand.op.band;
        let foreign = trader.merchant.as_ref().is_some_and(|m| m.foreign);
        let buyer = Actor::Firm(trader.id);
        if let Some(nation) = self.nation.as_deref() {
            let categories = self.factuals.get_good(good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
            if !nation.may_sell(buyer, good, categories) {
                return 0.0;
            }
        }
        let h = band.handling_units;
        let crew = self.crew_per_unit(foreign, h);
        let supply_h = if h > 0.0 { (self.supply(PORT_HANDLING, buyer) / h).floor() } else { f64::INFINITY };
        let supply_c = if crew > 0.0 { (self.supply(TIME, buyer) / crew).floor() } else { f64::INFINITY };
        let mut units = max_units.min(supply_h).min(supply_c).floor();
        if units < 1.0 {
            return 0.0;
        }
        // The landed cost of a unit at today's cheapest handling and crew.
        let ext_unit = band.ext_price * (1.0 + band.transport_rate);
        let tariff_unit = band.ext_price * band.import_tariff;
        let crew_price = self.market.time_price * crew;
        let unit_cost = if foreign { band.import_cost } else { ext_unit + tariff_unit + band.handling_price * h + crew_price };
        if cand.op.local_price <= unit_cost * (1.0 + self.ext.min_margin * 0.5) {
            return 0.0;
        }
        if !foreign {
            let cash = trader.holding(self.coin);
            // A unit also costs the handling and crew; the plan checks them in full.
            units = units.min((cash / unit_cost).floor());
            if units < 1.0 {
                return 0.0;
            }
        }
        // Shrink the run until handling and crew can be had in full.
        let mut bought = None;
        for _ in 0..4 {
            if units < 1.0 {
                return 0.0;
            }
            let ext_cost = ext_unit * units;
            let tariff = tariff_unit * units;
            if !foreign && ext_cost + tariff > trader.holding(self.coin) {
                units = ((trader.holding(self.coin)) / unit_cost).floor() - 1.0;
                continue;
            }
            match self.buy_handling_and_crew(trader, units, h, foreign) {
                Some(costs) => {
                    bought = Some(costs);
                    break;
                }
                None => units -= 1.0,
            }
        }
        let Some((h_paid, c_paid)) = bought else {
            return 0.0;
        };
        let coin = self.coin;
        let ext_cost = ext_unit * units;
        let mut spent = h_paid + c_paid;
        if !foreign {
            // The goods are paid for over the border.
            let out = trader.release_good(coin, ext_cost);
            if out > 0.0 {
                *self.ext.today.border_out.entry(coin).or_insert(0.0) += out;
            }
            spent += out;
        }
        let tariff = self.pay_tariff(trader, good, tariff_unit * units, true, foreign);
        spent += tariff;
        trader.budget.input_cost += (spent - h_paid - c_paid).max(0.0);
        // Land the goods, and post all that the trader holds for sale.
        trader.receive_good(good, units);
        // A foreign trader's goods were paid for abroad, but they still cost that much to land.
        let landed = ((spent + if foreign { ext_cost } else { 0.0 }) / units).max(MIN_PRICE);
        let floor = trader.deal.ask_floor.entry(good).or_insert(landed);
        *floor = landed.max(MIN_PRICE);
        let held = trader.property.get(&good).map(|row| row.available()).unwrap_or(0.0);
        self.offers.push(SellOffer { seller: buyer, good, amount: held });
        let stats = &mut self.ext.today;
        stats.import_units += units;
        stats.import_value += band.ext_price * units;
        if foreign { stats.foreign_units += units } else { stats.local_units += units }
        stats.by_good.entry(good).or_default().import_units += units;
        if let Some(m) = trader.merchant.as_mut() {
            m.imported += units;
            m.idle_days = 0;
        }
        units
    }

    /// # Export Inner
    ///
    /// `trader` exports up to `max_units` of the candidate good.
    ///
    /// The trader buys the goods off the cheapest posted offers, at an ask
    /// that leaves a margin under the net the external market pays, buys the
    /// handling and crew, pays the tariff, and sells the goods abroad. A
    /// local merchant is paid the external price less transport, booked as
    /// `border_in`. A foreign trader is paid abroad, and everything it spent
    /// here came in from the border. Returns the units exported.
    fn export_inner(&mut self, trader: &mut Firm, cand: &Candidate, max_units: f64) -> f64 {
        let good = cand.op.good;
        let band = cand.op.band;
        let foreign = trader.merchant.as_ref().is_some_and(|m| m.foreign);
        let buyer = Actor::Firm(trader.id);
        let h = band.handling_units;
        let crew = self.crew_per_unit(foreign, h);
        let supply_h = if h > 0.0 { (self.supply(PORT_HANDLING, buyer) / h).floor() } else { f64::INFINITY };
        let supply_c = if crew > 0.0 { (self.supply(TIME, buyer) / crew).floor() } else { f64::INFINITY };
        let supply_g = self.supply(good, buyer).floor();
        let mut units = max_units.min(supply_h).min(supply_c).min(supply_g).floor();
        if units < 1.0 {
            return 0.0;
        }
        let tariff_unit = band.ext_price * band.export_tariff;
        let crew_price = self.market.time_price * crew;
        // The most a unit may cost here for the export still to pay.
        let sell_unit = band.ext_price * (1.0 - band.transport_rate);
        let overhead = tariff_unit + band.handling_price * h + crew_price;
        let max_price = (sell_unit - overhead) / (1.0 + self.ext.min_margin * 0.5);
        if max_price <= MIN_PRICE {
            return 0.0;
        }
        let cash = if foreign { f64::INFINITY } else { trader.holding(self.coin) };
        let mut done = None;
        for _ in 0..4 {
            if units < 1.0 {
                return 0.0;
            }
            let plan = self.plan_buy(good, units, Some(max_price), cash - overhead * units, buyer, true);
            let (got, cost) = Self::fills_total(&plan);
            if got < 1.0 {
                return 0.0;
            }
            if got < units {
                units = got;
            }
            if !foreign && cost + overhead * units > cash + 1e-9 {
                units -= 1.0;
                continue;
            }
            // Handling and crew first: if they cannot be had in full, the trade shrinks.
            match self.buy_handling_and_crew(trader, units, h, foreign) {
                Some((h_paid, c_paid)) => {
                    done = Some((plan, h_paid, c_paid));
                    break;
                }
                None => units -= 1.0,
            }
        }
        let Some((plan, h_paid, c_paid)) = done else {
            return 0.0;
        };
        let (taken, paid) = self.execute_fills(trader, good, &plan, foreign);
        if taken < 1.0 {
            return 0.0;
        }
        let tariff = self.pay_tariff(trader, good, tariff_unit * taken, false, foreign);
        trader.budget.input_cost += paid + tariff;
        let coin = self.coin;
        if !foreign {
            // The goods are sold abroad, and the price comes in over the border.
            let revenue = sell_unit * taken;
            trader.receive_good(coin, revenue);
            *self.ext.today.border_in.entry(coin).or_insert(0.0) += revenue;
            trader.budget.sold_value += revenue;
        }
        let _ = (h_paid, c_paid);
        let stats = &mut self.ext.today;
        stats.export_units += taken;
        stats.export_value += band.ext_price * taken;
        if foreign { stats.foreign_units += taken } else { stats.local_units += taken }
        stats.by_good.entry(good).or_default().export_units += taken;
        if let Some(m) = trader.merchant.as_mut() {
            m.exported += taken;
            m.idle_days = 0;
        }
        taken
    }
}

/// # Run Trade Phase
///
/// Runs one day of trade across the border, in the market day after the
/// offers are posted and the nation has bought early.
///
/// With no [`Market::external`], no principal currency, or no
/// [`PORT_HANDLING`] good, nothing happens. Otherwise, for each good the
/// external market prices that [`is_tradeable`], is not banned and has a local
/// price, the band is built from the nation's tariffs and the cheapest port
/// handling posted, see [`PriceBand`]. A local price over the import edge,
/// or under the export edge, is a chance to trade, and its size is the
/// good's recent depth (the larger of what was sought on average and what
/// traded) scaled by how far outside the band the price is, at least one
/// unit. An export also takes at most half of what is on offer.
///
/// Chances are worked best gap first. First every local merchant, lowest id
/// first, takes what it can, then the foreign trader fills what is left, see
/// [`Merchant`]. Port handling wanted past the docks' supply is booked on
/// `book` as sought and wanted, so the price and founding see the demand.
/// Merchants that traded nothing and hold nothing for
/// [`ExternalMarket::merchant_idle_days`] days are marked dead. Last the
/// external prices step one day, see [`ExternalMarket::step_prices`]. The
/// day's border coin is on [`ExternalMarket::today`], for the caller to book
/// on the ledger.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_trade_phase(
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    offers: &mut Vec<SellOffer>,
    nation: Option<&mut Nation>,
    banned: &HashSet<usize>,
    sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    book: &mut ShopBook,
) {
    let Some(mut ext) = market.external.take() else {
        return;
    };
    let Some(coin) = market.principal() else {
        market.external = Some(ext);
        return;
    };
    if !factuals.goods.contains_key(&PORT_HANDLING) {
        market.external = Some(ext);
        return;
    }
    ext.today = TradeDayStats::default();
    ext.opportunities.clear();
    // Merchants hold unsold imports from yesterday: list them again, and let a
    // stuck ask drift down so old stock clears.
    for firm in firms.iter_mut() {
        if firm.is_dead() || firm.merchant.as_ref().is_none_or(|m| m.foreign) {
            continue;
        }
        let mut goods: Vec<usize> = firm.property.keys().copied().collect();
        goods.sort_unstable();
        for good in goods {
            if good == TIME || good == PORT_HANDLING || market.currencies.contains(&good) || !is_tradeable(factuals, market, good) {
                continue;
            }
            let held = firm.property.get(&good).map(|row| row.available()).unwrap_or(0.0);
            if held >= 1.0 {
                if let Some(floor) = firm.deal.ask_floor.get_mut(&good) {
                    *floor = (*floor * FLOOR_DECAY).max(MIN_PRICE);
                }
                offers.push(SellOffer { seller: Actor::Firm(firm.id), good, amount: held });
            }
        }
    }
    // Asks first, so every purchase below meets the day's real asks.
    market.post_asks(factuals, pops, firms, offers);
    let handling_price = offers
        .iter()
        .filter(|offer| offer.good == PORT_HANDLING && offer.amount > 0.0)
        .map(|offer| offer_price(market, offer))
        .fold(f64::INFINITY, f64::min);
    let handling_price = if handling_price.is_finite() { handling_price } else { market.price(PORT_HANDLING) };
    // Work out the day's chances to trade.
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut wanted_handling = 0.0;
    let good_ids: Vec<usize> = ext.goods.keys().copied().collect();
    for good in good_ids {
        if banned.contains(&good) || !is_tradeable(factuals, market, good) || market.stored_amv(good).is_none() {
            continue;
        }
        let Some(row) = factuals.get_good(good) else {
            continue;
        };
        let local_price = market.price(good);
        let (import_tariff, export_tariff) = nation.as_deref().map_or((0.0, 0.0), |n| n.tariff_rates(good, &row.categories));
        let Some(band) = ext.band(good, import_tariff, export_tariff, handling_price, row.bulk()) else {
            continue;
        };
        let depth = market.goods.get(&good).map_or(1.0, |m| m.sought_avg.max(m.volume)).max(1.0);
        let margin = 1.0 + ext.min_margin;
        if local_price > band.import_cost * margin && band.import_cost > 0.0 {
            let gap = local_price / band.import_cost - 1.0;
            let units = (depth * (gap / GAP_FULL).min(1.0)).floor().max(1.0);
            let op = Opportunity { good, direction: TradeDirection::Import, gap, local_price, band, units };
            wanted_handling += units * band.handling_units;
            candidates.push(Candidate { op, left: units });
        } else if band.export_net > 0.0 && local_price * margin < band.export_net {
            let gap = band.export_net / local_price - 1.0;
            let on_offer: f64 = offers
                .iter()
                .filter(|offer| offer.good == good && !matches!(offer.seller, Actor::Firm(id) if firms.iter().any(|f| f.id == id && f.merchant.is_some())))
                .map(|offer| offer.amount)
                .sum();
            let units = (depth * (gap / GAP_FULL).min(1.0)).min(on_offer * EXPORT_SHARE).floor();
            let op = Opportunity { good, direction: TradeDirection::Export, gap, local_price, band, units };
            if units >= 1.0 {
                wanted_handling += units * band.handling_units;
                candidates.push(Candidate { op, left: units });
            }
            ext.opportunities.push(op);
            continue;
        } else {
            continue;
        }
        let op = candidates.last().expect("pushed").op;
        ext.opportunities.push(op);
    }
    candidates.sort_by(|a, b| {
        b.op.gap.partial_cmp(&a.op.gap).unwrap_or(std::cmp::Ordering::Equal).then(a.op.good.cmp(&b.op.good))
    });
    ext.opportunities.sort_by(|a, b| {
        b.gap.partial_cmp(&a.gap).unwrap_or(std::cmp::Ordering::Equal).then(a.good.cmp(&b.good))
    });
    // Port handling wanted is demand the docks and founders can see.
    if wanted_handling > 0.0 {
        *book.sought.entry(PORT_HANDLING).or_insert(0.0) += wanted_handling;
        *book.wanted.entry(PORT_HANDLING).or_insert(0.0) += wanted_handling;
    }
    // Local merchants first, lowest id first, then the foreign trader.
    let mut locals: Vec<usize> = (0..firms.len())
        .filter(|&at| !firms[at].is_dead() && firms[at].merchant.as_ref().is_some_and(|m| !m.foreign))
        .collect();
    locals.sort_by_key(|&at| firms[at].id);
    let foreign_at = firms.iter().position(|f| f.id == FOREIGN_TRADER_ID);
    let traded_before: HashMap<usize, f64> = locals
        .iter()
        .map(|&at| (firms[at].id, firms[at].merchant.as_ref().map_or(0.0, |m| m.imported + m.exported)))
        .collect();
    {
        let mut phase = Phase { market, factuals, ext: &mut ext, pops, firms, offers, nation, sales, book, coin };
        for cand in candidates.iter_mut() {
            for &at in &locals {
                if cand.left < 1.0 {
                    break;
                }
                let done = phase.trade_one(at, cand, cand.left);
                cand.left -= done;
            }
        }
        if let Some(at) = foreign_at {
            for cand in candidates.iter_mut() {
                if cand.left < 1.0 {
                    continue;
                }
                let done = phase.trade_one(at, cand, cand.left);
                cand.left -= done;
            }
        }
    }
    // A merchant with nothing to do for long enough winds up.
    let idle_limit = ext.merchant_idle_days;
    for &at in &locals {
        let firm = &mut firms[at];
        let traded = firm.merchant.as_ref().map_or(0.0, |m| m.imported + m.exported) > traded_before.get(&firm.id).copied().unwrap_or(0.0);
        let stock: f64 = firm
            .property
            .iter()
            .filter(|(good, _)| **good != TIME && is_tradeable(factuals, market, **good))
            .map(|(_, row)| row.quantity)
            .sum();
        if let Some(m) = firm.merchant.as_mut() {
            if traded || stock >= 1.0 {
                m.idle_days = 0;
            } else {
                m.idle_days += 1;
                if m.idle_days >= idle_limit && idle_limit > 0 {
                    firm.dead = true;
                }
            }
        }
    }
    // The external prices step on the net trade.
    let mut net_import: BTreeMap<usize, f64> = BTreeMap::new();
    let mut depth: BTreeMap<usize, f64> = BTreeMap::new();
    for (&good, flow) in &ext.today.by_good {
        net_import.insert(good, flow.import_units - flow.export_units);
    }
    for cand in &candidates {
        depth.insert(cand.op.good, (cand.op.units).max(1.0));
    }
    ext.step_prices(market.day_seed ^ 0xE87E_1A00_5EED, &net_import, &depth);
    let today = ext.today.clone();
    ext.total.add(&today);
    ext.days += 1;
    market.external = Some(ext);
}

#[cfg(test)]
mod trade_should {
    use std::collections::{HashMap, HashSet};
    use std::path::Path;

    use super::*;
    use crate::game::good::GoodTag;
    use crate::game::market::MarketGood;
    use crate::game::module::Module;
    use crate::game::firm::FirmPRow;
    use crate::game::pop_property::PopPRow;

    const COIN: usize = 1;
    const BREAD: usize = 2;
    const DOCK: usize = 10;
    const BAKER: usize = 11;
    const MERCHANT: usize = 20;

    fn good(id: usize, name: &str, mass: f64, tags: &[GoodTag]) -> Good {
        Good {
            id,
            name: name.to_string(),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass,
            volume: 0.0,
            tags: tags.iter().cloned().collect(),
            categories: vec![],
        }
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} is not {expected}");
    }

    /// A bread market with an outside price: one pop selling 1000 time, a
    /// dock offering 10000 port handling, a baker with 200 bread and a nation.
    struct World {
        factuals: Factuals,
        market: Market,
        pops: Vec<Pop>,
        firms: Vec<Firm>,
        offers: Vec<SellOffer>,
        nation: Nation,
        stats: TradeDayStats,
    }

    /// Bread sells at `local` here and `outside` abroad, with a depth of 40.
    fn world(local: f64, outside: f64) -> World {
        let mut factuals = Factuals::new();
        factuals.goods.insert(TIME, good(TIME, "time", 0.0, &[]));
        factuals.goods.insert(COIN, good(COIN, "duckats", 1.0, &[GoodTag::Money]));
        factuals.goods.insert(BREAD, good(BREAD, "bread", 1.0, &[]));
        factuals.goods.insert(PORT_HANDLING, good(PORT_HANDLING, "port_handling", 0.0, &[GoodTag::Restricted]));
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.set_amv(BREAD, local);
        market.set_amv(PORT_HANDLING, 0.01);
        let mut row = MarketGood::new();
        row.sought_avg = 40.0;
        market.goods.insert(BREAD, row);
        let mut ext = ExternalMarket::new();
        ext.volatility = 0.0;
        ext.mean_reversion = 0.0;
        ext.goods.insert(BREAD, ExternalGood { base_price: outside, price: outside, transport_rate: 0.1 });
        market.external = Some(ext);
        let mut pop = Pop::new(1);
        pop.property.insert(TIME, PopPRow::new(1000.0));
        let mut dock = Firm::new(DOCK, "dock".into());
        dock.property.insert(PORT_HANDLING, FirmPRow::new().with_quantity(10_000.0));
        let mut baker = Firm::new(BAKER, "baker".into());
        baker.property.insert(BREAD, FirmPRow::new().with_quantity(200.0));
        let offers = vec![
            SellOffer { seller: Actor::Pop(1), good: TIME, amount: 1000.0 },
            SellOffer { seller: Actor::Firm(DOCK), good: PORT_HANDLING, amount: 10_000.0 },
        ];
        World {
            factuals,
            market,
            pops: vec![pop],
            firms: vec![dock, baker],
            offers,
            nation: Nation::new(1, "Kingdom"),
            stats: TradeDayStats::default(),
        }
    }

    impl World {
        /// A local merchant holding `coin`.
        fn with_merchant(mut self, coin: f64) -> Self {
            let mut firm = Firm::new(MERCHANT, "merchants".into());
            firm.merchant = Some(Merchant::default());
            firm.property.insert(COIN, FirmPRow::new().with_quantity(coin));
            self.firms.push(firm);
            self
        }

        /// The baker's bread goes on offer.
        fn with_bread_on_offer(mut self) -> Self {
            self.offers.push(SellOffer { seller: Actor::Firm(BAKER), good: BREAD, amount: 200.0 });
            self
        }

        fn with_tariff(mut self, rate: f64, import: bool, export: bool) -> Self {
            self.nation.push_module(Module::Tariff { good: None, rate, import, export });
            self
        }

        /// Every unit of coin in the world, the foreign trader's included.
        fn coin(&self) -> f64 {
            self.pops.iter().map(|p| p.holding(COIN)).sum::<f64>()
                + self.firms.iter().map(|f| f.holding(COIN)).sum::<f64>()
                + self.nation.holding(COIN)
        }

        /// Runs the day's trade with the foreign trader in, then sweeps it,
        /// as [`crate::playstate::PlayState`] does. Returns coin before less
        /// coin after, plus border in, less border out: 0 when every coin
        /// was booked.
        fn trade(&mut self) -> f64 {
            self.firms.push(foreign_trader());
            let before = self.coin();
            let mut sales = HashMap::new();
            let mut book = ShopBook::default();
            run_trade_phase(
                &mut self.market,
                &self.factuals,
                &mut self.pops,
                &mut self.firms,
                &mut self.offers,
                Some(&mut self.nation),
                &HashSet::new(),
                &mut sales,
                &mut book,
            );
            let mut ext = self.market.external.take().expect("external market");
            let at = self.firms.iter().position(|f| f.id == FOREIGN_TRADER_ID).expect("foreign trader");
            let mut foreign = self.firms.remove(at);
            ext.sweep_foreign_trader(&self.market, &mut foreign);
            self.stats = ext.today.clone();
            self.market.external = Some(ext);
            let after = self.coin();
            after - (before + self.stats.border_in_total() - self.stats.border_out_total())
        }

        fn merchant(&self) -> &Firm {
            self.firms.iter().find(|f| f.id == MERCHANT).expect("merchant")
        }
    }

    #[test]
    fn keep_labor_services_and_land_at_home() {
        let mut factuals = Factuals::new();
        let tags: [(usize, &[GoodTag]); 8] = [
            (1, &[]),
            (2, &[GoodTag::Untradeable]),
            (3, &[GoodTag::Restricted]),
            (4, &[GoodTag::Immobile]),
            (5, &[GoodTag::Skill]),
            (6, &[GoodTag::Auctioned]),
            (7, &[GoodTag::LandUse]),
            (8, &[GoodTag::Money]),
        ];
        for (id, tag) in tags {
            factuals.goods.insert(id, good(id, &format!("g{id}"), 1.0, tag));
        }
        let mut market = Market::new(1);
        assert!(is_tradeable(&factuals, &market, 1));
        for id in 2..=7 {
            assert!(!is_tradeable(&factuals, &market, id), "good {id} must stay home");
        }
        assert!(is_tradeable(&factuals, &market, 8), "money is tradeable until it is the market's currency");
        market.currencies.push(8);
        assert!(!is_tradeable(&factuals, &market, 8), "the market's own currency stays home");
        assert!(!is_tradeable(&factuals, &market, 99), "an unknown good stays home");
    }

    #[test]
    fn tag_the_local_services_and_shoreline_in_the_world_data() {
        let factuals = Factuals::load_from_path(Path::new(env!("CARGO_MANIFEST_DIR")).join("data/world")).expect("world data");
        for id in [0usize, 46, 110, 111, 112, 114] {
            assert!(factuals.goods[&id].is_restricted(), "good {id} must be restricted");
        }
        let shoreline = &factuals.goods[&118];
        assert!(shoreline.is_auctioned() && shoreline.is_restricted() && shoreline.is_immobile());
        near(shoreline.decay_rate, 0.0);
        for id in [119usize, 120] {
            assert!(factuals.goods[&id].is_restricted());
            near(factuals.goods[&id].decay_rate, 1.0);
        }
        assert_eq!(factuals.goods[&120].name, "port_handling");
        assert_eq!(factuals.processes[&128].name, "shoreline use");
        assert_eq!(factuals.processes[&129].outputs[0].good, PORT_HANDLING);
        assert!(factuals.processes[&129]
            .process_tags
            .iter()
            .any(|tag| matches!(tag, crate::game::process::ProcessTag::Industrial)));
        // No other good or process takes an id the shoreline uses.
        assert_eq!(factuals.processes.values().filter(|p| p.id == 128 || p.id == 129).count(), 2);
    }

    #[test]
    fn load_the_worlds_external_prices_and_a_scenarios_override() {
        let world = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let mut factuals = Factuals::load_from_path(world.join("world")).expect("world data");
        let data = factuals.external_market.clone().expect("the world has an external market");
        assert!(!data.goods.is_empty());
        near(data.amv_sensitivity_divisor, 1000.0);
        assert!((0.08..=0.12).contains(&data.transport_rate));
        let market = Market::new(1);
        for (&id, row) in &data.goods {
            assert!(row.base_price > 0.0, "good {id} needs a price");
            assert!(is_tradeable(&factuals, &market, id), "good {id} is priced abroad but cannot cross");
        }
        let names = factuals.goods.clone();
        let by_name = |data: &ExternalMarketData, name: &str| {
            let id = names.values().find(|g| g.name == name).expect(name).id;
            data.goods[&id].base_price
        };
        near(by_name(&data, "cotton"), 0.20);
        factuals.merge_external_market(world.join("firm_tester/external_market.toml")).expect("scenario file");
        let merged = factuals.external_market.clone().expect("merged");
        near(by_name(&merged, "cotton"), 0.14);
        near(by_name(&merged, "bread"), 0.30);
        near(by_name(&merged, "iron"), by_name(&data, "iron"));
        assert_eq!(merged.goods.len(), data.goods.len());
        // A scenario with no file changes nothing.
        let before = factuals.external_market.clone();
        factuals.merge_external_market(world.join("nowhere/external_market.toml")).expect("a missing file is fine");
        assert_eq!(factuals.external_market, before);
    }

    #[test]
    fn load_an_external_market_file_and_lay_another_over_it() {
        let goods: HashMap<usize, Good> = [(BREAD, good(BREAD, "bread", 1.0, &[])), (3, good(3, "beer", 1.0, &[]))].into();
        let mut data = ExternalMarketData::load_from_toml(
            "transport_rate = 0.12\n[[goods]]\nname = \"bread\"\nbase_price = 0.5\n[[goods]]\nname = \"beer\"\nbase_price = 0.2\ntransport_rate = 0.08\n",
            &goods,
        )
        .expect("loads");
        near(data.transport_rate, 0.12);
        near(data.goods[&BREAD].base_price, 0.5);
        near(data.goods[&3].transport_rate.expect("own rate"), 0.08);
        near(data.amv_sensitivity_divisor, 1000.0);
        data.apply_toml("volatility = 0.01\n[[goods]]\nname = \"bread\"\nbase_price = 0.9\n", &goods).expect("applies");
        near(data.volatility, 0.01);
        near(data.goods[&BREAD].base_price, 0.9);
        near(data.goods[&3].base_price, 0.2);
        let live = ExternalMarket::from_data(&data);
        near(live.price(BREAD).expect("priced"), 0.9);
        near(live.goods[&BREAD].transport_rate, 0.12);
        near(live.goods[&3].transport_rate, 0.08);
        assert_eq!(live.price(99), None);
    }

    #[test]
    fn refuse_a_bad_external_market_file_and_change_nothing() {
        let goods: HashMap<usize, Good> = [(BREAD, good(BREAD, "bread", 1.0, &[]))].into();
        let mut data = ExternalMarketData::default();
        let before = data.clone();
        for text in [
            "[[goods]]\nname = \"salt\"\nbase_price = 1.0\n",
            "[[goods]]\nname = \"bread\"\nbase_price = -1.0\n",
            "[[goods]]\nname = \"bread\"\nbase_price = 1.0\n[[goods]]\nname = \"bread\"\nbase_price = 2.0\n",
            "transport_rate = 2.0\n",
            "volatility = -0.1\n",
            "mystery = 1\n",
        ] {
            assert!(data.apply_toml(text, &goods).is_err(), "{text} must be refused");
            assert_eq!(data, before, "an error applies nothing");
        }
    }

    #[test]
    fn move_an_external_price_a_thousandth_as_fast_as_a_local_one() {
        let slow = ExternalMarket::flow_step(1.0, 40.0, 40.0, 1000.0) - 1.0;
        let fast = ExternalMarket::flow_step(1.0, 40.0, 40.0, 1.0) - 1.0;
        near(fast, LOCAL_AMV_STEP);
        assert!((fast / slow - 1000.0).abs() < 1e-6, "{}", fast / slow);
        assert!(ExternalMarket::flow_step(1.0, -40.0, 40.0, 1000.0) < 1.0, "net exports lower the price");
        near(ExternalMarket::new().amv_sensitivity_divisor, 1000.0);
        assert!((0.08..=0.12).contains(&ExternalMarket::new().transport_rate));
    }

    #[test]
    fn walk_an_external_price_back_toward_its_base() {
        let mut price = 2.0;
        for _ in 0..200 {
            let next = ExternalMarket::walk_step(price, 1.0, 0.05, 0.0, 0.0);
            assert!(next < price && next >= 1.0, "a price above base falls toward it");
            price = next;
        }
        assert!((price - 1.0).abs() < 1e-3);
        let mut low = 0.5;
        for _ in 0..200 {
            low = ExternalMarket::walk_step(low, 1.0, 0.05, 0.0, 0.0);
        }
        assert!((low - 1.0).abs() < 1e-3, "a price under base rises to it");
        // Noise moves it a share of base, and the walk is held in a band.
        near(ExternalMarket::walk_step(1.0, 1.0, 0.0, 0.01, 1.0), 1.01);
        near(ExternalMarket::walk_step(100.0, 1.0, 0.0, 0.0, 0.0), 10.0);
    }

    #[test]
    fn step_the_same_walk_from_the_same_seed() {
        let make = || {
            let mut ext = ExternalMarket::new();
            ext.goods.insert(BREAD, ExternalGood { base_price: 1.0, price: 1.0, transport_rate: 0.1 });
            ext
        };
        let (mut a, mut b) = (make(), make());
        for day in 0..50u64 {
            a.step_prices(day, &BTreeMap::new(), &BTreeMap::new());
            b.step_prices(day, &BTreeMap::new(), &BTreeMap::new());
        }
        assert_eq!(a, b);
        assert!(a.goods[&BREAD].price != 1.0, "noise moves the price");
        assert!((a.goods[&BREAD].price - 1.0).abs() < 0.2, "and it stays near base");
    }

    #[test]
    fn widen_the_band_by_tariffs_and_the_docks_fee() {
        let w = world(1.0, 0.5);
        let ext = w.market.external.as_ref().expect("external");
        let open = ext.band(BREAD, 0.0, 0.0, 0.01, 1.0).expect("band");
        near(open.handling_units, 0.05);
        near(open.import_cost, 0.5 * 1.1 + 0.01 * 0.05);
        near(open.export_net, 0.5 * 0.9 - 0.01 * 0.05);
        let taxed = ext.band(BREAD, 0.10, 0.20, 0.01, 1.0).expect("band");
        near(taxed.import_cost - open.import_cost, 0.05);
        near(open.export_net - taxed.export_net, 0.10);
        assert!(ext.band(99, 0.0, 0.0, 0.01, 1.0).is_none());
    }

    #[test]
    fn let_a_foreign_trader_import_what_costs_more_at_home_and_balance_the_coin() {
        let mut w = world(1.0, 0.5);
        let off = w.trade();
        assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
        near(w.stats.import_units, 40.0);
        near(w.stats.foreign_units, 40.0);
        near(w.stats.local_units, 0.0);
        near(w.stats.by_good[&BREAD].import_units, 40.0);
        // The trader is paid in for the dock's handling, 2 units at 0.01.
        near(w.stats.border_in[&COIN], 0.02);
        near(w.stats.handling_paid, 0.02);
        near(w.firms.iter().find(|f| f.id == DOCK).unwrap().holding(COIN), 0.02);
        near(w.stats.crew_wages, 0.0);
        // The goods are on offer, never below what they cost to land.
        let posted: f64 = w.offers.iter().filter(|o| o.good == BREAD).map(|o| o.amount).sum();
        near(posted, 40.0);
    }

    #[test]
    fn let_a_foreign_trader_export_what_costs_less_at_home_and_balance_the_coin() {
        let mut w = world(0.3, 0.5).with_bread_on_offer();
        let off = w.trade();
        assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
        near(w.stats.export_units, 40.0);
        near(w.stats.foreign_units, 40.0);
        let baker = w.firms.iter().find(|f| f.id == BAKER).unwrap();
        near(baker.holding(BREAD), 160.0);
        near(baker.holding(COIN), 12.0);
        // The border paid the baker 12 and the dock 0.02.
        near(w.stats.border_in[&COIN], 12.02);
        assert!(w.stats.border_out.is_empty());
    }

    #[test]
    fn let_a_local_merchant_import_and_keep_its_wages_and_profit_at_home() {
        let mut w = world(1.0, 0.5).with_merchant(1000.0);
        let off = w.trade();
        assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
        near(w.stats.local_units, 40.0);
        near(w.stats.foreign_units, 0.0);
        // The crew is paid in local coin, 0.0125 time a unit at 1 each, to a local pop.
        near(w.stats.crew_wages, 0.5);
        near(w.pops[0].holding(COIN), 0.5);
        // Only the goods, 40 at 0.5 and a tenth for transport, cross the border.
        near(w.stats.border_out[&COIN], 22.0);
        assert!(w.stats.border_in.is_empty());
        near(w.merchant().holding(COIN), 1000.0 - 22.0 - 0.02 - 0.5);
        near(w.merchant().holding(BREAD), 40.0);
        near(w.merchant().merchant.as_ref().unwrap().imported, 40.0);
        let floor = w.merchant().deal.ask_floor[&BREAD];
        assert!(floor > 0.5, "the ask floor is the landed cost, got {floor}");
    }

    #[test]
    fn let_a_local_merchant_export_and_keep_the_profit_at_home() {
        let mut w = world(0.3, 0.5).with_bread_on_offer().with_merchant(1000.0);
        let off = w.trade();
        assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
        near(w.stats.local_units, 40.0);
        near(w.stats.foreign_units, 0.0);
        // It paid the baker 12, the dock 0.02 and the crew 0.5, and was paid
        // 18 over the border: the profit stays with the merchant.
        near(w.stats.border_in[&COIN], 18.0);
        assert!(w.stats.border_out.is_empty());
        near(w.merchant().holding(COIN), 1000.0 + 18.0 - 12.0 - 0.02 - 0.5);
        near(w.pops[0].holding(COIN), 0.5);
        near(w.firms.iter().find(|f| f.id == BAKER).unwrap().holding(COIN), 12.0);
    }

    #[test]
    fn crowd_the_foreign_trader_out_with_local_merchants_first() {
        let mut rich = world(1.0, 0.5).with_merchant(1000.0);
        assert!(rich.trade().abs() < 1e-9);
        near(rich.stats.foreign_share(), 0.0);
        let mut poor = world(1.0, 0.5).with_merchant(10.0);
        let off = poor.trade();
        assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
        assert!(poor.stats.local_units > 0.0 && poor.stats.foreign_units > 0.0, "the merchant runs dry and the foreigner fills the rest");
        near(poor.stats.local_units + poor.stats.foreign_units, 40.0);
        near(poor.stats.foreign_share(), poor.stats.foreign_units / 40.0);
        assert!(poor.merchant().holding(COIN) >= 0.0);
    }

    #[test]
    fn trade_nothing_inside_the_band() {
        let mut w = world(0.52, 0.5);
        let off = w.trade();
        assert!(off.abs() < 1e-9);
        near(w.stats.import_units + w.stats.export_units, 0.0);
        assert!(w.market.external.as_ref().unwrap().opportunities.is_empty());
    }

    #[test]
    fn keep_a_banned_or_home_only_good_off_the_border() {
        let mut w = world(1.0, 0.5);
        w.factuals.goods.get_mut(&BREAD).unwrap().tags.insert(GoodTag::Restricted);
        assert!(w.trade().abs() < 1e-9);
        near(w.stats.import_units, 0.0);
        let mut w = world(1.0, 0.5);
        w.firms.push(foreign_trader());
        let mut sales = HashMap::new();
        let mut book = ShopBook::default();
        let banned = HashSet::from([BREAD]);
        run_trade_phase(&mut w.market, &w.factuals, &mut w.pops, &mut w.firms, &mut w.offers, Some(&mut w.nation), &banned, &mut sales, &mut book);
        near(w.market.external.as_ref().unwrap().today.import_units, 0.0);
    }

    #[test]
    fn do_nothing_with_no_external_market() {
        let mut w = world(1.0, 0.5);
        w.market.external = None;
        w.firms.push(foreign_trader());
        let (offers, coin) = (w.offers.len(), w.coin());
        let mut sales = HashMap::new();
        let mut book = ShopBook::default();
        run_trade_phase(&mut w.market, &w.factuals, &mut w.pops, &mut w.firms, &mut w.offers, Some(&mut w.nation), &HashSet::new(), &mut sales, &mut book);
        assert_eq!(w.offers.len(), offers);
        near(w.coin(), coin);
        assert!(w.market.external.is_none());
    }

    #[test]
    fn take_a_tariff_into_the_treasury_and_book_the_border_coin() {
        let mut w = world(1.0, 0.5).with_tariff(0.10, true, false);
        let off = w.trade();
        assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
        // 40 units, a tenth of the 0.5 outside price each.
        near(w.stats.import_tariffs, 2.0);
        near(w.nation.holding(COIN), 2.0);
        near(w.nation.last_day.tariff_collected, 2.0);
        near(w.nation.module_stats[0].today_revenue, 2.0);
        near(w.stats.border_in[&COIN], 2.02);
    }

    #[test]
    fn let_a_tariff_close_a_trade_the_open_border_allows() {
        let mut open = world(0.58, 0.5);
        assert!(open.trade().abs() < 1e-9);
        assert!(open.stats.import_units > 0.0, "0.58 is over the open import edge of 0.5505");
        let mut taxed = world(0.58, 0.5).with_tariff(0.10, true, false);
        assert!(taxed.trade().abs() < 1e-9);
        near(taxed.stats.import_units, 0.0);
        near(taxed.nation.holding(COIN), 0.0);
    }

    #[test]
    fn take_an_export_tariff_off_the_exporters_margin() {
        let mut w = world(0.3, 0.5).with_bread_on_offer().with_tariff(0.10, false, true);
        let off = w.trade();
        assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
        near(w.stats.export_units, 40.0);
        near(w.stats.export_tariffs, 2.0);
        near(w.nation.holding(COIN), 2.0);
        near(w.stats.import_tariffs, 0.0);
    }

    #[test]
    fn scale_a_tariff_by_its_administrative_effectiveness() {
        let mut w = world(1.0, 0.5).with_tariff(0.10, true, false);
        w.nation.module_stats[0].effectiveness = 0.5;
        let off = w.trade();
        assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
        near(w.stats.import_tariffs, 1.0);
        near(w.nation.holding(COIN), 1.0);
    }

    #[test]
    fn total_the_border_coin_over_many_days_with_the_sweep() {
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        let mut ext = ExternalMarket::new();
        let (mut want_in, mut want_out) = (0.0, 0.0);
        for day in 1..=4 {
            // The trade phase books the day, and folds it in, before the sweep.
            ext.today = TradeDayStats::default();
            let paid_in = 2.0 * day as f64;
            let paid_out = 0.5 * day as f64;
            *ext.today.border_in.entry(COIN).or_insert(0.0) += paid_in;
            *ext.today.border_out.entry(COIN).or_insert(0.0) += paid_out;
            let today = ext.today.clone();
            ext.total.add(&today);
            // Then the foreign trader sells its imports and is swept out.
            let mut trader = foreign_trader();
            let takings = 10.0 * day as f64;
            trader.property.insert(COIN, FirmPRow::new().with_quantity(takings));
            ext.sweep_foreign_trader(&market, &mut trader);
            near(trader.holding(COIN), 0.0);
            near(ext.today.border_out[&COIN], paid_out + takings);
            want_in += paid_in;
            want_out += paid_out + takings;
            near(ext.total.border_in[&COIN], want_in);
            near(ext.total.border_out[&COIN], want_out);
        }
        near(ext.total.border_in_total(), 2.0 + 4.0 + 6.0 + 8.0);
        near(ext.total.border_out_total(), 0.5 + 1.0 + 1.5 + 2.0 + 100.0);
    }

    #[test]
    fn keep_the_border_totals_in_step_with_each_days_books_over_many_days() {
        // A merchant importing pays the border out, one exporting is paid in.
        for (mut w, importing) in [(world(1.0, 0.5).with_merchant(1000.0), true), (world(0.3, 0.5).with_bread_on_offer().with_merchant(1000.0), false)] {
            let (mut day_in, mut day_out) = (0.0, 0.0);
            for _ in 0..3 {
                let off = w.trade();
                assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
                day_in += w.stats.border_in_total();
                day_out += w.stats.border_out_total();
            }
            let ext = w.market.external.as_ref().expect("external market");
            if importing {
                assert!(day_out > 0.0, "an import is paid for over the border");
            } else {
                assert!(day_in > 0.0, "an export is paid for from the border");
            }
            near(ext.total.border_in_total(), day_in);
            near(ext.total.border_out_total(), day_out);
            assert_eq!(ext.days, 3);
        }
    }

    #[test]
    fn sweep_the_foreign_traders_coin_and_goods_out() {
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        let mut trader = foreign_trader();
        trader.property.insert(COIN, FirmPRow::new().with_quantity(7.5));
        trader.property.insert(BREAD, FirmPRow::new().with_quantity(3.0));
        let mut stats = TradeDayStats::default();
        sweep_foreign_trader(&market, &mut trader, &mut stats);
        near(stats.border_out[&COIN], 7.5);
        near(trader.holding(COIN), 0.0);
        near(trader.holding(BREAD), 0.0);
        assert!(trader.is_foreign_trader());
        assert_eq!(trader.id, FOREIGN_TRADER_ID);
    }
}
