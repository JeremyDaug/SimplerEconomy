//! The external market's data file: per-good rows, defaults and TOML loading.

use std::collections::{BTreeMap};
use crate::game::util::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use serde::Deserialize;

use crate::game::good::Good;

use super::*;

/// One good's row of [`ExternalMarketData`].
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalGoodData {
    /// The price the external market centers on, in the principal currency.
    pub base_price: f64,
    /// This good's transport rate, or `None` for the market's.
    pub transport_rate: Option<f64>,
    /// Daily net volume this good's global market absorbs before price
    /// movement accelerates, or `None` for [`ExternalMarketData::default_capacity`].
    /// TODO(future): derive from `globe_stats` global production/consumption.
    pub capacity: Option<f64>,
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
    /// Scenario trade switch, `true` by default. A file that sets it `false`
    /// turns trade across the border off entirely: no external market, no
    /// foreign trader, no local merchants, no border tariffs. This is for
    /// "challenge" scenarios where the whole world is the one market. See
    /// [`Factuals::external_market`](crate::game::factuals::Factuals::external_market).
    pub enabled: bool,
    /// Share of a good's price a shipment costs, each way.
    pub transport_rate: f64,
    /// How many times slower the external price moves than a local one
    /// from the same net trade.
    pub amv_sensitivity_divisor: f64,
    /// Legacy daily random step of an external price, kept for compatibility.
    pub volatility: f64,
    /// Refresh intervals (in days) for the 3 global price momentum layers.
    pub momentum_intervals: [u64; 3],
    /// Per-layer random momentum roll range (+/- this fraction, default 0.02).
    pub momentum_range: f64,
    /// Default daily net volume per good the global market absorbs before
    /// price movement accelerates.
    /// TODO(future): derive from `globe_stats` (global pops, owners, firms,
    /// production and consumption).
    pub default_capacity: f64,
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
            enabled: true,
            transport_rate: DEFAULT_TRANSPORT_RATE,
            amv_sensitivity_divisor: DEFAULT_AMV_SENSITIVITY_DIVISOR,
            volatility: DEFAULT_VOLATILITY,
            momentum_intervals: DEFAULT_MOMENTUM_INTERVALS,
            momentum_range: DEFAULT_MOMENTUM_RANGE,
            default_capacity: DEFAULT_CAPACITY,
            mean_reversion: DEFAULT_MEAN_REVERSION,
            handling_per_bulk: DEFAULT_HANDLING_PER_BULK,
            min_bulk: DEFAULT_MIN_BULK,
            crew_per_handling: DEFAULT_CREW_PER_HANDLING,
            min_margin: DEFAULT_MIN_MARGIN,
            merchant_capital_days: DEFAULT_MERCHANT_CAPITAL_DAYS,
            merchant_idle_days: DEFAULT_MERCHANT_IDLE_DAYS,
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
    #[serde(default)]
    capacity: Option<f64>,
    /// Live price written by a scenario export. Read by the visualizer.
    #[allow(dead_code)]
    price: Option<f64>,
    /// Live momentum written by a scenario export. Read by the visualizer.
    #[allow(dead_code)]
    momentum: Option<[f64; 3]>,
}

/// An external market file. Every key is optional, so a scenario can
/// override one value or one good.
#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ExternalFile {
    enabled: Option<bool>,
    transport_rate: Option<f64>,
    amv_sensitivity_divisor: Option<f64>,
    volatility: Option<f64>,
    #[serde(default)]
    momentum_intervals: Option<[u64; 3]>,
    #[serde(default)]
    momentum_range: Option<f64>,
    #[serde(default)]
    default_capacity: Option<f64>,
    mean_reversion: Option<f64>,
    handling_per_bulk: Option<f64>,
    min_bulk: Option<f64>,
    crew_per_handling: Option<f64>,
    min_margin: Option<f64>,
    merchant_capital_days: Option<f64>,
    merchant_idle_days: Option<u32>,
    #[serde(default)]
    goods: Vec<ExternalGoodRow>,
    /// Live trade history written by a scenario export. Read by the visualizer.
    #[allow(dead_code)]
    state: Option<toml::Value>,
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
        if let Some(v) = file.enabled {
            next.enabled = v;
        }
        if let Some(v) = file.transport_rate {
            next.transport_rate = check_range("transport_rate", v, 0.0, 0.9)?;
        }
        if let Some(v) = file.amv_sensitivity_divisor {
            next.amv_sensitivity_divisor = check_range("amv_sensitivity_divisor", v, 1.0, 1e9)?;
        }
        if let Some(v) = file.volatility {
            next.volatility = check_range("volatility", v, 0.0, 1.0)?;
        }
        if let Some(v) = file.momentum_intervals {
            if v.iter().any(|&d| d == 0) {
                return Err(ExternalMarketLoadError::Invalid("momentum_intervals must each be >= 1".into()));
            }
            next.momentum_intervals = v;
        }
        if let Some(v) = file.momentum_range {
            next.momentum_range = check_range("momentum_range", v, 0.0, 0.5)?;
        }
        if let Some(v) = file.default_capacity {
            next.default_capacity = check_range("default_capacity", v, 1.0, 1e12)?;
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
        if let Some(v) = file.merchant_capital_days {
            next.merchant_capital_days = check_range("merchant_capital_days", v, 0.0, 1e6)?;
        }
        if let Some(v) = file.merchant_idle_days {
            next.merchant_idle_days = v;
        }
        let by_name: HashMap<&str, usize> = goods.iter().map(|(&id, good)| (good.name.as_str(), id)).collect();
        let mut seen = HashSet::default();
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
            let capacity = match row.capacity {
                Some(v) => Some(check_range("capacity", v, 1.0, 1e12)?),
                None => None,
            };
            next.goods.insert(id, ExternalGoodData { base_price: row.base_price, transport_rate, capacity });
        }
        *self = next;
        Ok(())
    }
}
