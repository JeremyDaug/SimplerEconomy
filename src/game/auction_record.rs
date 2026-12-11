//! Central auction record for one good.
//!
//! Holds the market price, the revenue stream, the liquidation value, a
//! short history, and a smoothed trend. Shares fill revenue from the
//! dividend and liquidation from the firm's wealth. Land fills revenue
//! from the holders' land-use stream and has no liquidation.

use std::collections::VecDeque;

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::SHARE_BASE;
use crate::game::market::Market;
use crate::game::pop::Pop;

/// Days of history kept.
const HISTORY: usize = 14;

/// Weight for the newest day in the trend.
const TREND_SMOOTH: f64 = 0.3;

/// One day's snapshot.
#[derive(Debug, Clone, Copy, Default)]
pub struct AuctionDay {
    pub day: u64,
    pub price: f64,
    pub revenue: f64,
    pub liquidation: f64,
}

/// The market's record of one auctioned good.
#[derive(Debug, Clone, Default)]
pub struct AuctionRecord {
    pub price: f64,
    pub revenue: f64,
    pub liquidation: f64,
    pub history: VecDeque<AuctionDay>,
    pub trend: f64,
}

impl AuctionRecord {
    fn push(&mut self, day: u64, price: f64, revenue: f64, liquidation: f64) {
        let prev = self.history.back().map(|d| d.price).unwrap_or(price);
        let change = if prev > 1e-9 { (price - prev) / prev } else { 0.0 };
        self.trend += TREND_SMOOTH * (change - self.trend);
        self.price = price;
        self.revenue = revenue;
        self.liquidation = liquidation;
        self.history.push_back(AuctionDay { day, price, revenue, liquidation });
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
    }
}

/// Update the record for every auctioned good.
pub fn update_records(
    market: &mut Market,
    factuals: &Factuals,
    pops: &[Pop],
    firms: &[Firm],
    day: u64,
) {
    let goods: Vec<usize> = factuals.each_good()
        .filter(|g| (g.is_auctioned() || g.is_share()) && g.id != SHARE_BASE)
        .map(|g| g.id)
        .collect();
    for good in goods {
        let price = market.price(good);
        let (revenue, liquidation) = if factuals.get_good(good).is_some_and(|g| g.is_share()) {
            share_stream(good, market, firms)
        } else {
            land_stream(good, market, factuals, pops, firms)
        };
        market.auction_records.entry(good).or_default().push(day, price, revenue, liquidation);
    }
}

fn share_stream(good: usize, market: &Market, firms: &[Firm]) -> (f64, f64) {
    let firm_id = good.saturating_sub(SHARE_BASE);
    let Some(firm) = firms.iter().find(|f| f.id == firm_id) else { return (0.0, 0.0); };
    let v = crate::game::share::value_share(firm, market, good);
    // Revenue is the daily dividend per share, not the 30-day valuation.
    (firm.budget.dividend / crate::game::good::SHARES_PER_FIRM.max(1.0), v.liquidation)
}

fn land_stream(
    good: usize, market: &Market, factuals: &Factuals,
    pops: &[Pop], firms: &[Firm],
) -> (f64, f64) {
    let mut revenue = 0.0;
    for pop in pops {
        let held = pop.holding(good);
        if held >= 1.0 {
            if let Some(note) = pop.auction_notes.get(&good) {
                revenue += note.daily * held;
            }
        }
    }
    for firm in firms {
        let held = firm.holding(good);
        if held >= 1.0 {
            if let Some(note) = firm.auction_notes.get(&good) {
                revenue += note.daily * held;
            }
        }
    }
    let _ = (market, factuals);
    (revenue, 0.0)
}
