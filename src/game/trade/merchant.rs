//! Merchants: the marker for a trading firm, the foreign trader, and the
//! port-handling arithmetic that decides what a trade can afford.

use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::Market;

use super::*;

/// # Max Affordable Handling
///
/// The most a trade can pay per unit of port handling: half its gross margin
/// (before the handling fee) over the handling units it takes. 0 for a loss.
pub fn max_affordable_handling(gross_margin: f64, handling_units: f64) -> f64 {
    if handling_units <= 0.0 || !gross_margin.is_finite() {
        return 0.0;
    }
    (gross_margin / handling_units * HANDLING_MARGIN_SHARE).max(0.0)
}

/// # Port Handling Bid
///
/// The stand-in bid for port handling, and whether it is a raise, from one
/// day's trade. Pure, so the price path can be tested day over day.
///
/// - **Up.** Short of handling, with a dock to answer, each candidate in
///   \`ups\` (max affordable per unit, weight) bids one \`deal_step\` above
///   \`price\`, never above its max affordable. Only candidates that can afford
///   more than the price bid. The result is their weighted mean, so it can
///   never exceed the best max affordable.
/// - **Down.** With no such bid, on a day no handling sold, a price above
///   \`best_affordable\` (the most any trade could pay) bids one \`deal_step\`
///   under, floored at [\`MIN_PRICE\`].
/// - Otherwise no bid: the price holds, with no dock to answer it or nothing
///   that wants to move it.
pub fn port_handling_bid(
    price: f64,
    deal_step: f64,
    has_dock: bool,
    ups: &[(f64, f64)],
    best_affordable: Option<f64>,
    handling_sold: f64,
) -> Option<(f64, bool)> {
    let price = price.max(MIN_PRICE);
    if has_dock {
        let mut weighted = 0.0;
        let mut weight_sum = 0.0;
        for &(max_affordable, weight) in ups {
            if max_affordable <= price || weight <= 0.0 {
                continue;
            }
            weighted += (price * (1.0 + deal_step)).min(max_affordable) * weight;
            weight_sum += weight;
        }
        if weight_sum > 0.0 {
            return Some(((weighted / weight_sum).max(MIN_PRICE), true));
        }
    }
    if handling_sold <= EPS_LOOSE && best_affordable.is_some_and(|best| price > best) {
        return Some(((price * (1.0 - deal_step)).max(MIN_PRICE), false));
    }
    None
}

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
