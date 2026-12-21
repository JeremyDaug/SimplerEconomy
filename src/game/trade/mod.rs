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

mod band;
mod data;
mod external;
mod merchant;
mod phase;
mod run;

#[cfg(test)]
mod trade_should;

pub use band::{ExternalGood, GoodFlow, Opportunity, PriceBand, TradeDayStats, TradeDirection};
pub use data::{ExternalGoodData, ExternalMarketData, ExternalMarketLoadError};
pub use external::ExternalMarket;
pub use merchant::{
    foreign_trader, is_tradeable, max_affordable_handling, port_handling_bid,
    sweep_foreign_trader, Merchant,
};
pub(crate) use run::run_trade_phase;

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

/// External price threshold below which random momentum rolls bias upward so
/// the global market can never bottom out like a local market.
pub const PRICE_FLOOR_THRESHOLD: f64 = 0.1;

/// Hard positive floor for external prices when base is tiny.
const PRICE_HARD_FLOOR: f64 = 0.01;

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
const MAX_FLOW_STEP: f64 = 0.25;

/// Exponential moving average weight for rolling border coin flows used in
/// [`ExternalMarket::trade_imbalance`].
const IMBALANCE_EMA_ALPHA: f64 = 0.10;
