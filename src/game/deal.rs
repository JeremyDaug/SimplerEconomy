//! Bids and asks: each buyer's and seller's own price for a good, and how
//! they meet.
//!
//! A buyer keeps a bid differential per good it buys, and a seller an ask
//! differential per good it sells, each a signed share of the market price,
//! in a [`DealBook`]. With `deal.enabled` on, a buyer meets a seller only
//! when its bid is at least the seller's ask, and they trade at the
//! midpoint. The market price still moves on the pooled ledger, and the
//! day's effective trade price pulls it, see
//! [`crate::game::market::Market::market_day`]. The keys are in
//! [`crate::game::config::DealConfig`].

use crate::game::util::{HashMap, HashSet};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::game::actor::Actor;
use crate::game::config::DealConfig;

/// One agent's bid and ask differentials, by good.
///
/// Each is a signed share of the market price: a bid differential of 0.05
/// bids 5% over it, and an ask differential of -0.05 asks 5% under it. A good
/// with no entry has not been bought or sold yet, and its first value is
/// drawn by [`start_draw`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DealBook {
    /// Bid differential, by good. Kept for the step logic; the posted
    /// price is [`Self::bid_abs`].
    pub bid: HashMap<usize, f64>,
    /// Ask differential, by good. Kept for the step logic; the posted
    /// price is [`Self::ask_abs`].
    pub ask: HashMap<usize, f64>,
    /// Absolute bid price last posted, by good. Stepped on outcomes and
    /// seeded from the market price on first use.
    pub bid_abs: HashMap<usize, f64>,
    /// Absolute ask price last posted, by good. Stepped on outcomes and
    /// seeded from the market price on first use.
    pub ask_abs: HashMap<usize, f64>,
    /// Recent share of what this agent sought of each good that it bought,
    /// by good, see [`fold_share`].
    pub bid_fill: HashMap<usize, f64>,
    /// Recent share of what this agent offered of each good that it sold,
    /// by good, see [`fold_share`].
    pub ask_fill: HashMap<usize, f64>,
    /// Recent price this agent paid in its deals, by good, see
    /// [`fold_price`]. A good it has not bought has no entry.
    pub paid_price: HashMap<usize, f64>,
    /// Recent price this agent sold at in its deals, by good, see
    /// [`fold_price`]. A good it has not sold has no entry.
    pub sale_price: HashMap<usize, f64>,
    /// Days in a row the recent sale price of each good sat under the
    /// seller's break-even, by good. The market's deal settling writes it,
    /// and a firm steps the line that makes the good down one run once it
    /// reaches `deal.margin_window_days`.
    pub under_cost_days: HashMap<usize, u32>,
    /// Days in a row this seller's posted offer of each good sold nothing, by
    /// good. The market's deal settling writes it: a day with an offer and no
    /// sale adds one, a sale clears it, and a day with no offer of the good
    /// clears it too. At `deal.zero_sale_days` the ask is cut as a fire sale.
    pub unsold_days: HashMap<usize, u32>,
    /// The least this pop asks for each labor good it makes, by good:
    /// `deal.labor_ask_floor` of its break-even, its time at its time price.
    /// The market's deal settling writes it for a pop's posted labor, and the
    /// ask is held to it through every cut and through the market pull, and
    /// when the next day's ask is posted.
    pub ask_floor: HashMap<usize, f64>,
    /// This buyer's soft ceiling on its bid for each input, by good, as of the
    /// last deal settling, with its reserve lift. A firm takes its owner's
    /// labor only at a market price at or under it.
    pub ceiling: HashMap<usize, f64>,
}

/// One market good's deal record for the day.
///
/// The market writes it after the shops and the price move, see
/// [`crate::game::market::Market::market_day`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DealGood {
    /// Coin value of today's trades: each trade's units times its price.
    /// Over the volume it is the day's effective trade price.
    pub traded_value: f64,
    /// Units of today's trades that carried a trade price. Over this and the
    /// morning price, `traded_value` gives the day's average premium.
    pub traded_units: f64,
    /// The day's average premium: the value the trades cleared at over their
    /// units times the morning price, less 1. 0 with no trade.
    pub premium: f64,
    /// The share the core price moved by recentering on the premium, after
    /// `deal.recenter_rate` and the price grid. 0 when it did not.
    pub recentered: f64,
    /// Mean bid of today's buyers that could pay their bid and went
    /// unmet, priced out or with no seller at all, when there were any.
    /// On a day with no trade the price pulls toward the middle of it and
    /// the highest ask standing, or the market price when none stands.
    pub stand_in_bid: Option<f64>,
    /// Mean bid of today's priced-out buyers, when there were any. It is a
    /// record for firms, not demand.
    pub would_pay: Option<f64>,
    /// Units today's priced-out buyers still wanted.
    pub priced_out: f64,
    /// Today's core price move, as a share of the morning price.
    pub core_move: f64,
    /// Today's pull on the price, as a share of the morning price.
    pub pull_move: f64,
    /// Whether today's pull used [`Self::stand_in_bid`] because nothing traded.
    pub stand_in_used: bool,
    /// Whether the good had buyable supply posted this morning: some seller's
    /// offer, which always holds a whole buy step, see
    /// [`crate::game::market::Market::whole_offers`].
    pub buyable: bool,
    /// Whether today's core move was damped by `market.no_trade_damp`: it
    /// had buyable supply posted and traded nothing.
    pub damped: bool,
}

/// One market's deal counts for the day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DealStats {
    /// Meetings tried, by try: the random draws first, the lowest ask last.
    pub tries: Vec<u64>,
    /// Meetings missed, bid under ask, by try.
    pub misses: Vec<u64>,
    /// Buyer takes that ended priced out.
    pub priced_out: u64,
    /// Goods whose pull used a stand-in bid.
    pub stand_in_goods: u64,
}

/// What one buyer's takes of one good came to over the day.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BuyerOutcome {
    /// A take ended priced out while the purse could pay the bid.
    pub raise: bool,
    /// A take found no seller while the purse could pay the bid. With nothing bought all day it raises the bid
    /// by `deal.step_max`, see [`Self::raises`].
    pub no_seller: bool,
    /// A take bought some units today.
    pub bought: bool,
    /// A take struck a meeting whose ask was under the bid by more than
    /// `deal.overbid_margin`.
    pub overbid: bool,
    /// The smallest gap, as a share of the market price, to a seller that
    /// turned the buyer down on price today.
    pub gap: Option<f64>,
    /// Units the buyer's takes sought today, counted on takes whose purse
    /// could pay its bid or that bought some.
    pub wanted: f64,
    /// Units those takes bought.
    pub got: f64,
}

impl BuyerOutcome {
    /// # Finds No Seller
    ///
    /// Whether the buyer found no seller all day: a take met none, and no
    /// take bought anything. A buyer that
    /// bought some found a seller, and running out of sellers after that is
    /// not a reason to raise its bid. Returns that.
    pub fn finds_no_seller(&self) -> bool {
        self.no_seller && !self.bought
    }

    /// # Raises
    ///
    /// Whether the buyer raises its bid: it was priced out, or found no
    /// seller all day. Returns that.
    pub fn raises(&self) -> bool {
        self.raise || self.finds_no_seller()
    }
}

/// One shop's deal records, folded into the day's book.
#[derive(Debug, Clone, Default)]
pub struct DealDay {
    /// Coin value of the trades, by good.
    pub traded_value: HashMap<usize, f64>,
    /// Units of the trades, by good.
    pub traded_units: HashMap<usize, f64>,
    /// Meetings tried, by try.
    pub tries: Vec<u64>,
    /// Meetings missed, by try.
    pub misses: Vec<u64>,
    /// Priced-out takes, by good: units still wanted, bid sum and count.
    pub priced_out: HashMap<usize, (f64, f64, u64)>,
    /// Unmet bids a buyer could pay, by good: bid sum and count.
    pub stand_in: HashMap<usize, (f64, u64)>,
    /// Each buyer's outcome, by buyer and good.
    pub outcomes: HashMap<(Actor, usize), BuyerOutcome>,
    /// Buyer takes that ended priced out.
    pub priced_out_takes: u64,
    /// Sellers a buyer met and passed over because its bid was under the
    /// ask, by seller and good.
    pub refused: HashSet<(Actor, usize)>,
    /// The smallest gap, as a share of the market price, between a seller's ask
    /// and the bid of a buyer it turned down on price, by seller and good.
    pub seller_gaps: HashMap<(Actor, usize), f64>,
    /// Goods that had buyable supply posted this morning.
    pub buyable: HashSet<usize>,
    /// Units and coin value each buyer took in deals, by buyer and good.
    pub paid: HashMap<(Actor, usize), (f64, f64)>,
    /// Units and coin value each seller gave in deals, by seller and good.
    pub sold: HashMap<(Actor, usize), (f64, f64)>,
    /// Units each buyer took from each seller in deals, by seller, buyer,
    /// and good. Lets a reader see who bought a seller's goods, such as
    /// which firm or government bought a pop's labor.
    pub pairs: HashMap<(Actor, Actor, usize), f64>,
}

/// Keeps the smaller of two optional gaps.
fn smaller(held: Option<f64>, gap: f64) -> Option<f64> {
    Some(held.map_or(gap, |held| held.min(gap)))
}

impl DealDay {
    /// # Note Refusal
    ///
    /// Notes that `seller` turned `buyer` down on `good` with an ask `gap`
    /// over the bid, as a share of the market price.
    ///
    /// A gap that is not a positive finite number, such as a purse miss at a
    /// bid that covers the ask, is left out. The smallest gap holds, for the
    /// seller and for the buyer.
    pub fn note_refusal(&mut self, buyer: Actor, seller: Actor, good: usize, gap: f64) {
        if !(gap.is_finite() && gap > 0.0) {
            return;
        }
        let row = self.seller_gaps.entry((seller, good)).or_insert(gap);
        *row = row.min(gap);
        let outcome = self.outcomes.entry((buyer, good)).or_default();
        outcome.gap = smaller(outcome.gap, gap);
    }

    /// # Note Overbid
    ///
    /// Notes that `buyer` struck a meeting on `good` whose ask was far under
    /// its bid.
    pub fn note_overbid(&mut self, buyer: Actor, good: usize) {
        self.outcomes.entry((buyer, good)).or_default().overbid = true;
    }

    /// # Note Trade
    ///
    /// Adds `units` of `good` traded at `price` to the trade value and the
    /// traded units. A non-positive amount is left out.
    pub fn note_trade(&mut self, good: usize, units: f64, price: f64) {
        if units > 0.0 && price.is_finite() && price > 0.0 {
            *self.traded_value.entry(good).or_insert(0.0) += units * price;
            *self.traded_units.entry(good).or_insert(0.0) += units;
        }
    }

    /// # Note Deal
    ///
    /// Adds `units` of `good` that `buyer` took from `seller` at `price` to
    /// each side's units and value. A non-positive amount or price is left
    /// out.
    pub fn note_deal(&mut self, buyer: Actor, seller: Actor, good: usize, units: f64, price: f64) {
        if !(units > 0.0 && price.is_finite() && price > 0.0) {
            return;
        }
        for row in [self.paid.entry((buyer, good)).or_insert((0.0, 0.0)), self.sold.entry((seller, good)).or_insert((0.0, 0.0))] {
            row.0 += units;
            row.1 += units * price;
        }
        *self.pairs.entry((seller, buyer, good)).or_insert(0.0) += units;
    }

    /// # Note Try
    ///
    /// Counts one meeting at try `at`, and a miss when `missed`.
    pub fn note_try(&mut self, at: usize, missed: bool) {
        if self.tries.len() <= at {
            self.tries.resize(at + 1, 0);
            self.misses.resize(at + 1, 0);
        }
        self.tries[at] += 1;
        if missed {
            self.misses[at] += 1;
        }
    }

    /// # Absorb
    ///
    /// Adds `other`'s records onto this day. Outcomes for the same buyer
    /// and good merge: each flag holds if either had it, and the smaller gap holds.
    pub fn absorb(&mut self, other: DealDay) {
        self.refused.extend(other.refused);
        self.buyable.extend(other.buyable);
        for (key, gap) in other.seller_gaps {
            let row = self.seller_gaps.entry(key).or_insert(gap);
            *row = row.min(gap);
        }
        for (key, (units, value)) in other.paid {
            let row = self.paid.entry(key).or_insert((0.0, 0.0));
            row.0 += units;
            row.1 += value;
        }
        for (key, (units, value)) in other.sold {
            let row = self.sold.entry(key).or_insert((0.0, 0.0));
            row.0 += units;
            row.1 += value;
        }
        for (key, units) in other.pairs {
            *self.pairs.entry(key).or_insert(0.0) += units;
        }
        for (good, value) in other.traded_value {
            *self.traded_value.entry(good).or_insert(0.0) += value;
        }
        for (good, units) in other.traded_units {
            *self.traded_units.entry(good).or_insert(0.0) += units;
        }
        for (at, count) in other.tries.into_iter().enumerate() {
            if self.tries.len() <= at {
                self.tries.resize(at + 1, 0);
                self.misses.resize(at + 1, 0);
            }
            self.tries[at] += count;
        }
        for (at, count) in other.misses.into_iter().enumerate() {
            if self.misses.len() <= at {
                self.tries.resize(at + 1, 0);
                self.misses.resize(at + 1, 0);
            }
            self.misses[at] += count;
        }
        for (good, (units, bids, count)) in other.priced_out {
            let row = self.priced_out.entry(good).or_insert((0.0, 0.0, 0));
            row.0 += units;
            row.1 += bids;
            row.2 += count;
        }
        for (good, (bids, count)) in other.stand_in {
            let row = self.stand_in.entry(good).or_insert((0.0, 0));
            row.0 += bids;
            row.1 += count;
        }
        self.priced_out_takes += other.priced_out_takes;
        for (key, outcome) in other.outcomes {
            let row = self.outcomes.entry(key).or_default();
            row.raise |= outcome.raise;
            row.no_seller |= outcome.no_seller;
            row.bought |= outcome.bought;
            row.overbid |= outcome.overbid;
            row.wanted += outcome.wanted;
            row.got += outcome.got;
            if let Some(gap) = outcome.gap {
                row.gap = smaller(row.gap, gap);
            }
        }
    }
}

/// # Start Draw
///
/// The first differential magnitude for `actor` and `good`, from 0 to `max`.
///
/// `buy` tells the bid draw from the ask draw. The draw comes from a
/// generator seeded by those keys alone, so it is the same in every run and
/// does not depend on which actor shops first. Returns that magnitude: a
/// bid adds it, an ask takes it off.
pub fn start_draw(actor: Actor, good: usize, buy: bool, max: f64) -> f64 {
    debug_assert!(max.is_finite() && max >= 0.0);
    if max <= 0.0 {
        return 0.0;
    }
    let (kind, id) = match actor {
        Actor::Pop(id) => (1u64, id),
        Actor::Firm(id) => (2, id),
        Actor::Institution(id) => (3, id),
        Actor::Nation(id) => (4, id),
    };
    let mut key = kind.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for part in [id as u64, good as u64, u64::from(buy)] {
        key = (key ^ part).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        key ^= key >> 31;
    }
    StdRng::seed_from_u64(key).gen_range(0.0..=max)
}

/// # Wealth Bonus
///
/// Bid share a pop adds for holding more than the day's mean pop coin.
///
/// `coin` is the pop's coin and `mean` the day's mean over the market's
/// pops. The bonus is `rate * (coin / mean - 1)` while that ratio is over
/// 1, at most `max`. A pop at or under the mean, or a mean of 0, adds 0.
/// Returns that share.
pub fn wealth_bonus(coin: f64, mean: f64, rate: f64, max: f64) -> f64 {
    if !(mean.is_finite() && mean > 0.0 && coin.is_finite()) {
        return 0.0;
    }
    let ratio = coin / mean;
    if ratio <= 1.0 {
        return 0.0;
    }
    (rate * (ratio - 1.0)).clamp(0.0, max)
}

/// # On Grid
///
/// `value` rounded to a multiple of `tick`, up when `up` and down otherwise,
/// and at least one tick. A tick of 0 leaves the value, at least a
/// billionth. Returns that price.
pub fn on_grid(value: f64, tick: f64, up: bool) -> f64 {
    if tick <= 0.0 {
        return value.max(1e-9);
    }
    let steps = value / tick;
    // A value already on the grid stays there despite float noise.
    let steps = if (steps - steps.round()).abs() < 1e-9 {
        steps.round()
    } else if up {
        steps.ceil()
    } else {
        steps.floor()
    };
    (steps * tick).max(tick)
}

/// # Bid Price
///
/// What a buyer bids for one unit: `price * (1 + diff + bonus)`, rounded up
/// to `tick`. Returns that bid.
pub fn bid_price(price: f64, diff: f64, bonus: f64, tick: f64) -> f64 {
    on_grid(price * (1.0 + diff + bonus), tick, true)
}

/// # Ask Price
///
/// What a seller asks for one unit: `price * (1 + diff)`, rounded down to
/// `tick`, at least one tick. There is no cost floor. Returns that ask.
pub fn ask_price(price: f64, diff: f64, tick: f64) -> f64 {
    on_grid(price * (1.0 + diff), tick, false)
}

/// # Meet Price
///
/// The price a bid and an ask that meet trade at: their midpoint, rounded
/// to the nearest multiple of `tick`, half a tick up. Returns that price.
pub fn meet_price(bid: f64, ask: f64, tick: f64) -> f64 {
    let mid = (bid + ask) / 2.0;
    if tick <= 0.0 {
        return mid.max(1e-9);
    }
    // Half a tick rounds up despite float noise.
    ((mid / tick + 1e-9).round() * tick).max(tick)
}

/// # Pick Weight
///
/// A seller's weight in a buyer's random draw.
///
/// `ask` is the seller's ask, `price` the market price, and `room` the
/// units it still offers. The price factor `1 - slope * (ask / price - 1)`,
/// at least `floor`, falls in a line as the ask rises. The size factor
/// `ln(1 + room)` grows slowly, so a large seller is drawn more often
/// without drowning out small ones. Returns their product.
pub fn pick_weight(ask: f64, price: f64, room: f64, slope: f64, floor: f64) -> f64 {
    let ratio = if price > 0.0 { ask / price } else { 1.0 };
    let factor = (1.0 - slope * (ratio - 1.0)).max(floor);
    factor * (1.0 + room.max(0.0)).ln()
}

/// # Step Diff
///
/// Moves differential `diff` one step up or down.
///
/// The step is `deal.step`, see [`step_by`]. Returns the new differential.
pub fn step_diff(diff: f64, up: bool, config: &DealConfig) -> f64 {
    step_by(diff, up, config.step, config)
}

/// # Step By
///
/// Moves differential `diff` by `amount` up or down, then holds it within the
/// hard band, see [`clamp_diff`]. Returns the new differential.
pub fn step_by(diff: f64, up: bool, amount: f64, config: &DealConfig) -> f64 {
    let sign = if up { 1.0 } else { -1.0 };
    clamp_diff(diff + sign * amount, config.band)
}

/// # Clamp Diff
///
/// Holds differential `diff` within `-band` to `+band`: the hard cap on every
/// bid and ask differential. It is applied after every move of one, the steps
/// of [`step_by`], the daily [`revert`], and the recentering of
/// `Market::recenter`. There is no soft shrink inside the cap. A value that is
/// not finite is returned as 0. Returns that differential.
pub fn clamp_diff(diff: f64, band: f64) -> f64 {
    if diff.is_finite() { diff.clamp(-band, band) } else { 0.0 }
}

/// # Fail Step
///
/// The size of the move a failed meeting makes, as a share of the market price.
///
/// `gap` is the smallest gap, as a share of the market price, between the ask
/// and the bid that met on the day, when there was one. The move is the gap
/// plus one `deal.step`, so it clears the gap with a step to spare, and at
/// most `deal.step_max`. No gap, or one that is not a positive finite number,
/// moves one `deal.step`. Returns that move.
pub fn fail_step(gap: Option<f64>, config: &DealConfig) -> f64 {
    match gap {
        Some(gap) if gap.is_finite() && gap > 0.0 => (gap + config.step).min(config.step_max),
        _ => config.step,
    }
}

/// # Fold Share
///
/// Moves a recent fill share toward a day's.
///
/// `held` is the recent share, `None` before the first day, and `today` the
/// day's share, held within 0 to 1. The first day sets it; after that it
/// moves `rate` of the way to the day's share. A trader whose lots are whole
/// units fills all or nothing on a day, so the recent share is how often it
/// fills, not one day's luck. Returns the new share.
pub fn fold_share(held: Option<f64>, today: f64, rate: f64) -> f64 {
    let today = if today.is_finite() { today.clamp(0.0, 1.0) } else { 0.0 };
    match held {
        Some(held) => held + rate * (today - held),
        None => today,
    }
}

/// # Fill Push
///
/// How far a quote pushes out, toward a trade, on a short fill.
///
/// `fill` is the recent share of what was wanted or offered that filled,
/// `balance` is `deal.fill_balance` and `most` is `deal.step_max`. Under the
/// balance the push rises in a line from 0 at the balance to `most` at a fill
/// of 0. At or over it there is no push. Returns that share of the price.
pub fn fill_push(fill: f64, balance: f64, most: f64) -> f64 {
    if !(balance > 0.0) || fill >= balance {
        return 0.0;
    }
    most * ((balance - fill.max(0.0)) / balance)
}

/// # Fill Pull
///
/// How far a well filled quote moves away from a trade, to test the market:
/// an ask up and a bid down.
///
/// `fill` is the recent fill share, `balance` is `deal.fill_balance` and
/// `most` is `deal.fill_pull_max`. Over the balance the pull rises in a line
/// from 0 at the balance to `most` at a fill of 1. At or under it there is
/// no pull. Returns that share of the price.
pub fn fill_pull(fill: f64, balance: f64, most: f64) -> f64 {
    if fill <= balance || balance >= 1.0 {
        return 0.0;
    }
    most * ((fill.min(1.0) - balance) / (1.0 - balance))
}

/// # Reserve Boost
///
/// How much harder a firm with coin over its reserve raises a short input
/// bid.
///
/// `purse` is the firm's coin, `reserve` its
/// [`crate::game::firm::Firm::reserve_target`], `rate` is
/// `deal.reserve_bid_rate` and `most` is `deal.reserve_bid_max`. The
/// boost is `1 + min(rate * (purse / reserve - 1), most)`, so it grows with
/// each multiple of the reserve held over it. A purse at or under the
/// reserve, a reserve that is not above 0, or a value that is not finite
/// gives 1. Returns that factor, at least 1.
pub fn reserve_boost(purse: f64, reserve: f64, rate: f64, most: f64) -> f64 {
    if !(purse.is_finite() && reserve.is_finite() && rate.is_finite() && most.is_finite()) {
        return 1.0;
    }
    if reserve <= 0.0 || purse <= reserve {
        return 1.0;
    }
    1.0 + (rate.max(0.0) * (purse / reserve - 1.0)).min(most.max(0.0))
}

/// # Combine Steps
///
/// Sums a quote's outcome term and producer term into the day's move.
///
/// Both are shares of the quote, positive to raise it. Their sum is held
/// within `most`, `deal.step_max`, either way, so the producer pressure can
/// outweigh or cancel the day's outcome but the two never move a quote more
/// than the largest single step. Returns that share.
pub fn combine_steps(outcome: f64, producer: f64, most: f64) -> f64 {
    (outcome + producer).clamp(-most, most)
}

/// # Market Pull
///
/// Pulls a quote toward the market price by a share that grows with its
/// distance from it.
///
/// The distance is `d = ln(quote / market)` and `x = d / scale`. The quote
/// moves `strength * x² / (1 + x²)` of the way to the market price in log
/// terms, so a quote near the market barely moves and one far out moves up
/// to `strength` of its distance. `strength` is at most 1, so the quote never
/// crosses the market price. With the defaults a quote at twice the market
/// price moves a quarter of its log distance, and one at 1.1 times about a
/// hundredth. A steady push of `deal.step_max` a day still holds a quote
/// about 1.6 times off the market price, so selling under cost and bidding
/// over the market stay possible. A quote or market price that is not a
/// positive finite number is left as it is. Returns the new quote.
pub fn market_pull(quote: f64, market: f64, strength: f64, scale: f64) -> f64 {
    if !(quote.is_finite() && quote > 0.0 && market.is_finite() && market > 0.0 && scale > 0.0) {
        return quote;
    }
    let d = (quote / market).ln();
    let x = d / scale;
    let share = strength.clamp(0.0, 1.0) * x * x / (1.0 + x * x);
    market * (d * (1.0 - share)).exp()
}

/// # Sold Out
///
/// Whether a seller's day left it sold out.
///
/// `posted` is the offer it posted, `remaining` what is left of it and `step`
/// the good's buy step. A seller sold out when it sold some and no whole
/// step is left. An offer that sold none is not sold out. Returns that
/// check.
pub fn sold_out(posted: f64, remaining: f64, step: f64) -> bool {
    posted - remaining > 1e-9 && remaining + 1e-9 < step
}

/// # Pull
///
/// The day's pull on a price toward its effective trade price.
///
/// `price` is the morning price and `eff` the effective price. The pull
/// is `clamp(rate * (eff - price) / price, -cap, cap) * price`. Returns
/// that change.
pub fn pull(price: f64, eff: f64, rate: f64, cap: f64) -> f64 {
    if !(price.is_finite() && price > 0.0 && eff.is_finite()) {
        return 0.0;
    }
    (rate * (eff - price) / price).clamp(-cap, cap) * price
}

/// # Fold Price
///
/// Moves a recent realized price toward a day's.
///
/// `held` is the recent price, `None` before the first deal, and `price` the
/// day's average deal price. The first deal sets it; after that it moves
/// `rate` of the way to the day's price. A day's price that is not a positive
/// finite number leaves it. Returns the new recent price, or `None` while
/// there is none.
pub fn fold_price(held: Option<f64>, price: f64, rate: f64) -> Option<f64> {
    if !(price.is_finite() && price > 0.0) {
        return held;
    }
    Some(match held {
        Some(held) => held + rate * (price - held),
        None => price,
    })
}

/// # Wear Rate
///
/// The share of a capital input's value one run wears away: the good's
/// `working_decay`, at least `min_wear`. A good that does not rot still wears
/// `min_wear`, so lasting capital is never free. Returns that share.
pub fn wear_rate(working_decay: f64, min_wear: f64) -> f64 {
    if working_decay.is_finite() { working_decay.max(min_wear) } else { min_wear }
}

/// # Quote Margin
///
/// The margin over break-even a producer aims its ask at.
///
/// `base` is `deal.quote_margin` and `aggression` the producer's, from -1 to
/// 1. An aggressive producer takes a thinner margin to win sales and a
/// passive one a fatter one: `base * (1 - aggression / 2)`, so the default
/// 7.5% runs from 3.75% to 11.25%. Returns that margin, at least 0.
pub fn quote_margin(base: f64, aggression: f64) -> f64 {
    (base * (1.0 - aggression.clamp(-1.0, 1.0) / 2.0)).max(0.0)
}

/// # Ask Taper
///
/// The share of a whole cut an unsold ask takes.
///
/// `ask` is the ask and `break_even` the seller's. An ask `span` or more over
/// break-even, as a share of it, takes a whole cut. Closer, the share falls
/// in a line to `floor` at break-even, and an ask under break-even takes
/// `floor`, so a sale under cost stays possible. A break-even that is not a
/// positive finite number takes a whole cut. Returns that share.
pub fn ask_taper(ask: f64, break_even: f64, span: f64, floor: f64) -> f64 {
    if !(break_even.is_finite() && break_even > 0.0 && span > 0.0) {
        return 1.0;
    }
    let over = (ask / break_even - 1.0) / span;
    (floor + (1.0 - floor) * over).clamp(floor, 1.0)
}

/// # Bid Taper
///
/// The share of a whole raise an input bid takes under its soft ceiling.
///
/// `bid` is the bid and `ceiling` the most the output leaves for the input.
/// A bid `span` or more under the ceiling, as a share of it, takes a whole
/// raise, and the share falls in a line to 0 at the ceiling. A ceiling that
/// is not finite takes a whole raise, and a bid at or over a ceiling of 0 or
/// less takes none. Returns that share.
pub fn bid_taper(bid: f64, ceiling: f64, span: f64) -> f64 {
    if !ceiling.is_finite() {
        return 1.0;
    }
    if ceiling <= 0.0 || span <= 0.0 {
        return if bid < ceiling { 1.0 } else { 0.0 };
    }
    ((1.0 - bid / ceiling) / span).clamp(0.0, 1.0)
}

/// # Pressure Step
///
/// The size of a producer's move from `price` toward its own `aim`.
///
/// It is `pull` of the gap, as a share of `price`, held from `deal.step` to
/// `deal.step_max`, so it is never smaller than a normal step or larger than
/// a failed meeting's. Returns that move.
pub fn pressure_step(price: f64, aim: f64, pull: f64, config: &DealConfig) -> f64 {
    let gap = if price > 0.0 { ((aim - price) / price).abs() } else { 0.0 };
    (gap * pull).clamp(config.step, config.step_max)
}

/// # Keeps Short Durable Bid
///
/// Whether a bid for a durable input is spared the day's market pull.
///
/// `bid` is the buyer's bid, `market` the good's market price, `ceiling`
/// the soft ceiling the input's use leaves, `fill` the buyer's recent fill
/// and `balance` `deal.fill_balance`. A buyer short of a capital or factor
/// input, its fill under the balance, may hold its bid over the market
/// price while the bid is under a finite ceiling above 0, so the raise
/// works its way up toward what the input is worth to the buyer instead of
/// being pulled back each night. The ceiling stays soft: the producer term
/// still presses a bid over it down. Returns whether the bid is spared.
pub fn keeps_short_durable_bid(bid: f64, market: f64, ceiling: f64, fill: f64, balance: f64) -> bool {
    fill < balance && ceiling.is_finite() && ceiling > 0.0 && bid < ceiling && bid > market
}

#[cfg(test)]
mod deal_should {
    use super::*;

    #[test]
    fn spare_a_short_durable_bid_over_the_market_and_under_its_ceiling() {
        assert!(keeps_short_durable_bid(1.5, 1.0, 10.0, 0.5, 0.85));
        // A full fill, a bid under the market, a bid at the ceiling, or no
        // useful ceiling is pulled as usual.
        assert!(!keeps_short_durable_bid(1.5, 1.0, 10.0, 0.9, 0.85));
        assert!(!keeps_short_durable_bid(0.8, 1.0, 10.0, 0.5, 0.85));
        assert!(!keeps_short_durable_bid(10.0, 1.0, 10.0, 0.5, 0.85));
        assert!(!keeps_short_durable_bid(1.5, 1.0, 0.0, 0.5, 0.85));
        assert!(!keeps_short_durable_bid(1.5, 1.0, f64::INFINITY, 0.5, 0.85));
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn draw_the_same_start_for_the_same_keys_inside_the_range() {
        let a = start_draw(Actor::Pop(3), 7, true, 0.10);
        assert_eq!(a, start_draw(Actor::Pop(3), 7, true, 0.10));
        assert!((0.0..=0.10).contains(&a));
        let draws: Vec<f64> = (0..50).map(|good| start_draw(Actor::Firm(1), good, false, 0.10)).collect();
        assert!(draws.iter().all(|draw| (0.0..=0.10).contains(draw)));
        // The keys spread the draws.
        assert!(draws.iter().any(|&draw| draw < 0.03) && draws.iter().any(|&draw| draw > 0.07));
        assert_eq!(start_draw(Actor::Pop(3), 7, true, 0.0), 0.0);
    }

    #[test]
    fn give_a_wealth_bonus_only_over_the_mean_and_cap_it() {
        near(wealth_bonus(100.0, 100.0, 0.01, 0.25), 0.0);
        near(wealth_bonus(50.0, 100.0, 0.01, 0.25), 0.0);
        near(wealth_bonus(300.0, 100.0, 0.01, 0.25), 0.02);
        near(wealth_bonus(1e6, 100.0, 0.01, 0.25), 0.25);
        near(wealth_bonus(10.0, 0.0, 0.01, 0.25), 0.0);
    }

    #[test]
    fn round_a_bid_up_and_an_ask_down_to_the_tick_and_meet_at_the_midpoint() {
        near(bid_price(1.0, 0.05, 0.0, 0.01), 1.05);
        near(bid_price(1.0, 0.051, 0.0, 0.01), 1.06);
        near(ask_price(1.0, -0.051, 0.01), 0.94);
        // An ask never rounds to nothing, and there is no cost floor.
        near(ask_price(0.001, -0.9, 0.0001), 0.0001);
        near(meet_price(1.06, 0.94, 0.01), 1.0);
        near(meet_price(1.05, 1.0, 0.01), 1.03);
    }

    #[test]
    fn weigh_a_cheap_seller_over_a_dear_one_and_size_by_its_log() {
        let cheap = pick_weight(0.9, 1.0, 10.0, 1.0, 0.05);
        let dear = pick_weight(1.5, 1.0, 10.0, 1.0, 0.05);
        near(cheap, 1.1 * 11f64.ln());
        near(dear, 0.5 * 11f64.ln());
        near(pick_weight(3.0, 1.0, 10.0, 1.0, 0.05), 0.05 * 11f64.ln());
        // Ten times the room is not ten times the weight.
        let big = pick_weight(1.0, 1.0, 100.0, 1.0, 0.05);
        let small = pick_weight(1.0, 1.0, 10.0, 1.0, 0.05);
        assert!(big / small < 2.0);
    }

    #[test]
    fn stop_a_step_at_the_hard_band() {
        let config = DealConfig::default();
        near(step_diff(0.0, true, &config), 0.01);
        near(step_diff(-0.2, false, &config), -0.21);
        // The edge holds: a step past it lands on it, and one at it stays.
        near(step_diff(0.495, true, &config), 0.5);
        near(step_diff(0.5, true, &config), 0.5);
        near(step_diff(-0.5, false, &config), -0.5);
        near(step_by(0.4, true, 0.075 * 1.5, &config), 0.5);
        // A step back toward 0 is whole, and one from past the band lands on it.
        near(step_diff(0.5, false, &config), 0.49);
        near(step_diff(-0.7, true, &config), -0.5);
        let mut diff = 0.0;
        for _ in 0..5000 {
            diff = step_diff(diff, true, &config);
        }
        near(diff, 0.5);
        // A wider band is config.
        let wide = DealConfig { band: 0.8, ..DealConfig::default() };
        near(step_by(0.78, true, 0.075, &wide), 0.8);
        near(clamp_diff(f64::NAN, 0.5), 0.0);
    }

    #[test]
    fn move_a_sold_out_ask_one_step_toward_the_clearing_price() {
        let config = DealConfig::default();
        near(step_diff(-0.05, true, &config), -0.04);
        near(step_by(0.05, true, 0.025, &config), 0.075);
    }

    #[test]
    fn size_a_failed_meeting_by_the_gap_and_a_step_up_to_the_most() {
        let config = DealConfig::default();
        near(config.step_max, 0.075);
        // The gap and a step: a 2% gap moves 3%.
        near(fail_step(Some(0.02), &config), 0.03);
        near(fail_step(Some(0.005), &config), 0.015);
        // A wide gap moves the most and no more.
        near(fail_step(Some(0.065), &config), 0.075);
        near(fail_step(Some(0.20), &config), 0.075);
        // No gap, or a gap that is not a number to size by, is a step.
        near(fail_step(None, &config), 0.01);
        near(fail_step(Some(0.0), &config), 0.01);
        near(fail_step(Some(f64::NAN), &config), 0.01);
        // The step and the most come from the config, and a most of a step
        // leaves a step.
        let mut wide = config.clone();
        wide.step = 0.02;
        wide.step_max = 0.10;
        near(fail_step(Some(0.05), &wide), 0.07);
        near(fail_step(Some(0.30), &wide), 0.10);
        let mut flat = config.clone();
        flat.step_max = flat.step;
        near(fail_step(Some(0.04), &flat), 0.01);
        // Moving by it past the band is held at the band.
        near(step_by(0.49, true, 0.02, &config), 0.5);
    }

    #[test]
    fn raise_only_a_bid_that_was_priced_out_or_found_no_seller_all_day() {
        let refused = BuyerOutcome { raise: true, gap: Some(0.02), ..Default::default() };
        let none = BuyerOutcome { raise: true, no_seller: true, ..Default::default() };
        // A buyer that bought some found a seller, so it does not raise.
        let ran_out = BuyerOutcome { no_seller: true, bought: true, ..Default::default() };
        assert!(!ran_out.raises());
        assert!(!ran_out.finds_no_seller());
        assert!(none.raises() && refused.raises());
    }

    #[test]
    fn pull_a_quote_weakly_near_the_market_and_strongly_far_out_never_past_it() {
        let (strength, scale) = (0.5, std::f64::consts::LN_2);
        // Near the market the move is a tiny share of the gap.
        let near_move = (1.1 - market_pull(1.1, 1.0, strength, scale)) / 0.1;
        assert!(near_move > 0.0 && near_move < 0.02, "{near_move}");
        // At twice the market it moves a quarter of its log distance.
        near(market_pull(2.0, 1.0, strength, scale), 2f64.powf(0.75));
        // Far out it moves close to half of its log distance, and never past
        // the market price, from above or below.
        let far = market_pull(100.0, 1.0, strength, scale);
        assert!(far > 1.0 && far < 100f64.powf(0.55), "{far}");
        let low = market_pull(0.01, 1.0, strength, scale);
        assert!(low < 1.0 && low > 0.01f64.powf(0.55), "{low}");
        // Even the full strength stops at the market price.
        assert!(market_pull(50.0, 1.0, 1.0, scale) >= 1.0);
        assert!(market_pull(0.02, 1.0, 1.0, scale) <= 1.0);
        // A share far out is larger than one near.
        let share = |q: f64| (q.ln() - market_pull(q, 1.0, strength, scale).ln()) / q.ln();
        assert!(share(10.0) > share(2.0) && share(2.0) > share(1.1));
        // Nothing to pull against leaves the quote.
        near(market_pull(2.0, 0.0, strength, scale), 2.0);
        near(market_pull(1.0, 1.0, strength, scale), 1.0);
    }

    #[test]
    fn push_out_under_the_fill_balance_and_pull_in_over_it() {
        // At 0 fill the most; at the balance nothing; between, in a line.
        near(fill_push(0.0, 0.85, 0.075), 0.075);
        near(fill_push(0.425, 0.85, 0.075), 0.0375);
        near(fill_push(0.85, 0.85, 0.075), 0.0);
        near(fill_push(1.0, 0.85, 0.075), 0.0);
        near(fill_pull(0.85, 0.85, 0.075), 0.0);
        near(fill_pull(0.925, 0.85, 0.075), 0.0375);
        near(fill_pull(1.0, 0.85, 0.075), 0.075);
        near(fill_pull(0.5, 0.85, 0.075), 0.0);
    }

    #[test]
    fn boost_a_short_bid_with_each_reserve_held_over_and_cap_it() {
        // Twice the reserve is one reserve over: half again at rate 0.5.
        near(reserve_boost(200.0, 100.0, 0.5, 1.0), 1.5);
        near(reserve_boost(1000.0, 100.0, 0.5, 1.0), 2.0);
        near(reserve_boost(100.0, 100.0, 0.5, 1.0), 1.0);
        near(reserve_boost(50.0, 100.0, 0.5, 1.0), 1.0);
        near(reserve_boost(500.0, 0.0, 0.5, 1.0), 1.0);
        near(reserve_boost(f64::NAN, 100.0, 0.5, 1.0), 1.0);
        near(reserve_boost(1000.0, 100.0, 0.5, 0.0), 1.0);
    }

    #[test]
    fn smooth_an_all_or_nothing_fill_into_how_often_it_fills() {
        near(fold_share(None, 1.0, 0.3), 1.0);
        near(fold_share(Some(1.0), 0.0, 0.3), 0.7);
        near(fold_share(Some(0.5), 3.0, 0.3), 0.65);
        // A whole-lot seller that fills one day in three settles near a third.
        let mut held = None;
        for day in 0..300 {
            held = Some(fold_share(held, if day % 3 == 0 { 1.0 } else { 0.0 }, 0.3));
        }
        let held = held.unwrap();
        assert!(held > 0.15 && held < 0.6, "{held}");
    }

    #[test]
    fn count_a_seller_sold_out_only_after_a_sale_that_leaves_no_step() {
        // Five posted and all sold: sold out.
        assert!(sold_out(5.0, 0.0, 1.0));
        // A step or more left is not sold out.
        assert!(!sold_out(5.0, 1.0, 1.0));
        assert!(!sold_out(5.0, 3.0, 1.0));
        // An offer that sold nothing is not sold out.
        assert!(!sold_out(5.0, 5.0, 1.0));
    }

    #[test]
    fn note_the_smallest_gap_of_a_refusal_for_both_sides() {
        let mut day = DealDay::default();
        let (buyer, seller) = (Actor::Pop(1), Actor::Firm(2));
        day.note_refusal(buyer, seller, 7, 0.04);
        day.note_refusal(buyer, seller, 7, 0.02);
        day.note_refusal(Actor::Pop(3), seller, 7, 0.03);
        // A gap that is not positive, such as a purse miss, is left out.
        day.note_refusal(buyer, Actor::Firm(9), 7, 0.0);
        day.note_refusal(buyer, Actor::Firm(9), 7, f64::NAN);
        near(day.seller_gaps[&(seller, 7)], 0.02);
        near(day.outcomes[&(buyer, 7)].gap.unwrap(), 0.02);
        near(day.outcomes[&(Actor::Pop(3), 7)].gap.unwrap(), 0.03);
        assert!(!day.seller_gaps.contains_key(&(Actor::Firm(9), 7)));
        // Merging two shops keeps the smaller gap.
        let mut other = DealDay::default();
        other.note_refusal(buyer, seller, 7, 0.01);
        other.note_refusal(buyer, Actor::Firm(5), 7, 0.06);
        day.absorb(other);
        near(day.seller_gaps[&(seller, 7)], 0.01);
        near(day.seller_gaps[&(Actor::Firm(5), 7)], 0.06);
        near(day.outcomes[&(buyer, 7)].gap.unwrap(), 0.01);
    }

    #[test]
    fn pull_toward_the_effective_price_within_the_cap() {
        near(pull(1.0, 1.1, 0.4, 0.10), 0.04);
        near(pull(1.0, 2.0, 0.4, 0.10), 0.10);
        near(pull(2.0, 1.0, 0.4, 0.10), -0.2);
        near(pull(1.0, f64::NAN, 0.4, 0.10), 0.0);
    }

    #[test]
    fn merge_two_days_of_records() {
        let mut day = DealDay::default();
        day.note_trade(1, 2.0, 0.5);
        day.note_try(0, true);
        let mut other = DealDay::default();
        other.note_trade(1, 1.0, 1.0);
        other.note_try(2, false);
        other.outcomes.insert((Actor::Pop(1), 1), BuyerOutcome { raise: true, no_seller: true, ..Default::default() });
        other.buyable.insert(7);
        day.outcomes.insert((Actor::Pop(1), 1), BuyerOutcome { overbid: true, ..Default::default() });
        day.buyable.insert(8);
        day.absorb(other);
        near(day.traded_value[&1], 2.0);
        near(day.traded_units[&1], 3.0);
        assert_eq!(day.tries, vec![1, 0, 1]);
        assert_eq!(day.misses, vec![1, 0, 0]);
        assert_eq!(
            day.outcomes[&(Actor::Pop(1), 1)],
            BuyerOutcome { raise: true, no_seller: true, overbid: true, bought: false, gap: None, wanted: 0.0, got: 0.0 }
        );
        assert_eq!(day.buyable.len(), 2);
    }

    #[test]
    fn fold_a_realized_price_from_its_first_deal_by_the_rate() {
        assert_eq!(fold_price(None, 2.0, 0.2), Some(2.0));
        near(fold_price(Some(1.5), 2.0, 0.2).unwrap(), 1.6);
        assert_eq!(fold_price(Some(1.5), 0.0, 0.2), Some(1.5));
        assert_eq!(fold_price(None, f64::NAN, 0.2), None);
    }

    #[test]
    fn wear_capital_at_least_the_floor_and_its_decay_past_it() {
        near(wear_rate(0.0, 0.01), 0.01);
        near(wear_rate(0.05, 0.01), 0.05);
        near(wear_rate(f64::NAN, 0.01), 0.01);
    }

    #[test]
    fn lean_the_margin_thinner_for_an_aggressive_producer() {
        near(quote_margin(0.075, 0.0), 0.075);
        near(quote_margin(0.075, 1.0), 0.0375);
        near(quote_margin(0.075, -1.0), 0.1125);
        near(quote_margin(0.075, 5.0), 0.0375);
    }

    #[test]
    fn taper_an_ask_cut_to_the_floor_at_and_under_break_even() {
        // A span or more over break-even cuts whole.
        near(ask_taper(1.25, 1.0, 0.25, 0.2), 1.0);
        near(ask_taper(3.0, 1.0, 0.25, 0.2), 1.0);
        // Half the span over cuts at the middle of the floor and a whole cut.
        near(ask_taper(1.125, 1.0, 0.25, 0.2), 0.6);
        near(ask_taper(1.0, 1.0, 0.25, 0.2), 0.2);
        near(ask_taper(0.5, 1.0, 0.25, 0.2), 0.2);
        // No break-even cuts whole.
        near(ask_taper(0.5, 0.0, 0.25, 0.2), 1.0);
    }

    #[test]
    fn taper_a_bid_raise_to_nothing_at_its_ceiling() {
        near(bid_taper(0.5, 1.0, 0.25), 1.0);
        near(bid_taper(0.875, 1.0, 0.25), 0.5);
        near(bid_taper(1.0, 1.0, 0.25), 0.0);
        near(bid_taper(1.2, 1.0, 0.25), 0.0);
        near(bid_taper(0.5, -1.0, 0.25), 0.0);
        near(bid_taper(0.5, f64::INFINITY, 0.25), 1.0);
    }

    #[test]
    fn size_a_pressure_step_by_the_gap_within_a_step_and_the_most() {
        let config = DealConfig::default();
        // A 20% gap at a quarter is 5%.
        near(pressure_step(1.0, 1.2, 0.25, &config), 0.05);
        near(pressure_step(1.0, 0.8, 0.25, &config), 0.05);
        near(pressure_step(1.0, 1.01, 0.25, &config), config.step);
        near(pressure_step(1.0, 3.0, 0.25, &config), config.step_max);
    }

    #[test]
    fn note_a_deal_for_the_buyer_and_the_seller_and_merge_two_days() {
        let (buyer, seller) = (Actor::Firm(1), Actor::Pop(2));
        let mut day = DealDay::default();
        day.note_deal(buyer, seller, 7, 2.0, 1.5);
        day.note_deal(buyer, seller, 7, 0.0, 1.5);
        let mut other = DealDay::default();
        other.note_deal(buyer, seller, 7, 1.0, 3.0);
        day.absorb(other);
        assert_eq!(day.paid[&(buyer, 7)], (3.0, 6.0));
        assert_eq!(day.sold[&(seller, 7)], (3.0, 6.0));
    }
}
