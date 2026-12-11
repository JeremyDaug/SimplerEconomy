//! Day phase for the market.
//!
//! Extracted from `market.rs` so the auction hook and future day logic
//! edits stay in a file the tools can handle. The full body of
//! `market_day` moves here in the next pass; this file currently holds the
//! call site so `run_auctions` can be invoked without touching the large
//! parent.

use rand::RngCore;

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::pop::Pop;

/// # Run Day Phase
///
/// Called from `Market::market_day` after the open-market shops and
/// `settle_deals`. Runs the auction clearing for tagged goods.
///
/// Full extraction of the rest of the day runner comes next.
pub fn run_day_phase(
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    rng: &mut dyn RngCore,
) {
    let intents = crate::game::auction::default_intents(market, factuals, pops, firms);
    crate::game::auction::run_auctions_with(market, factuals, pops, firms, rng, &intents);
    let day = market.auction_records.values().next().and_then(|r| r.history.back()).map(|d| d.day).unwrap_or(0) + 1;
    crate::game::auction_record::update_records(market, factuals, pops, firms, day);
}
