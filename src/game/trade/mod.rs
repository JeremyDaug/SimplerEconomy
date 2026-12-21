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
mod constants;
mod data;
mod external;
mod merchant;
mod phase;
mod run;

#[cfg(test)]
mod trade_should;

pub use band::{ExternalGood, GoodFlow, Opportunity, PriceBand, TradeDayStats, TradeDirection};
pub use constants::{
    DEFAULT_CAPACITY, DEFAULT_MOMENTUM_INTERVALS, DEFAULT_MOMENTUM_RANGE, FOREIGN_TRADER_ID, LOCAL_AMV_STEP,
    PORT_HANDLING, PRICE_FLOOR_THRESHOLD,
};
use constants::{
    DEFAULT_AMV_SENSITIVITY_DIVISOR, DEFAULT_CREW_PER_HANDLING, DEFAULT_HANDLING_PER_BULK, DEFAULT_MERCHANT_CAPITAL_DAYS,
    DEFAULT_MERCHANT_IDLE_DAYS, DEFAULT_MEAN_REVERSION, DEFAULT_MIN_BULK, DEFAULT_MIN_MARGIN, DEFAULT_TRANSPORT_RATE,
    DEFAULT_VOLATILITY, EPS, EPS_LOOSE, EPS_TIGHT, EXPORT_SHARE, FIRST_BATCH_MAX_UNITS, FLOOR_DECAY, FLOW_ACCEL_RATE,
    GAP_FULL, HANDLING_MARGIN_SHARE, IMBALANCE_EMA_ALPHA, MARGIN_HURDLE_SHARE, MAX_FLOW_STEP, MIN_DEAL_STEP,
    MOMENTUM_BASE_UP_CHANCE, MOMENTUM_FLOOR_UP_BOOST, PRICE_HARD_FLOOR, PRICE_SWING,
};
pub use data::{ExternalGoodData, ExternalMarketData, ExternalMarketLoadError};
pub use external::ExternalMarket;
pub use merchant::{
    foreign_trader, is_tradeable, max_affordable_handling, port_handling_bid,
    sweep_foreign_trader, Merchant,
};
pub(crate) use phase::{offer_available, offer_price};
pub(crate) use run::run_trade_phase;

