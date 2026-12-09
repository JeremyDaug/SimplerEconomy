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

use std::collections::{HashMap, HashSet};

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
    /// Bid differential, by good.
    pub bid: HashMap<usize, f64>,
    /// Ask differential, by good.
    pub ask: HashMap<usize, f64>,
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
    /// the lowest ask standing, or the market price when none stands.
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
    /// Whether the good had buyable supply posted this morning: an offer of
    /// at least one buy step.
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
    /// How the day's firm bid raises used the line margin.
    pub margin: MarginStats,
}

/// What one buyer's takes of one good came to over the day.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BuyerOutcome {
    /// A take ended priced out while the purse could pay the bid.
    pub raise: bool,
    /// A take found no seller, or only offers under one buy step, while the
    /// purse could pay the bid. With nothing bought all day it raises the bid
    /// by `deal.step_max`, see [`Self::raises`].
    pub no_seller: bool,
    /// A take bought some units today.
    pub bought: bool,
    /// The smallest gap, as a share of the market price, by which the ask of a
    /// meeting a take struck was under the bid, when that was more than
    /// `deal.overbid_margin`. It sizes the cut, see [`cut_step`].
    pub overbid: Option<f64>,
    /// The smallest gap, as a share of the market price, to a seller with a
    /// buy step in stock that turned the buyer down on price today.
    pub gap: Option<f64>,
}

impl BuyerOutcome {
    /// # Finds No Seller
    ///
    /// Whether the buyer found no seller all day: a take met none, or only
    /// offers under one buy step, and no take bought anything. A buyer that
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
    /// and the bid of a buyer it turned down on price, by seller and good. Only
    /// sellers with a buy step in stock are noted.
    pub seller_gaps: HashMap<(Actor, usize), f64>,
    /// Goods that had buyable supply posted this morning.
    pub buyable: HashSet<usize>,
    /// What the day's firm raises made of the line margins, written by
    /// `Market::settle_deals`.
    pub margin: MarginStats,
}

/// How the day's firm bid raises used the line margin.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MarginStats {
    /// Firm bids that rose or would have.
    pub firm_raises: u64,
    /// Of those, ones for an input of a line at or over `deal.margin_min`,
    /// so the step could be boosted.
    pub margined: u64,
    /// Of those, ones whose step was larger than the unboosted step.
    pub boosted: u64,
    /// Of those, ones held back or cut short by the half-margin cap.
    pub capped: u64,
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
    /// Notes that `buyer` struck a meeting on `good` whose ask was `gap`
    /// under its bid, as a share of the market price.
    ///
    /// A gap that is not a positive finite number is left out. The smallest
    /// gap holds.
    pub fn note_overbid(&mut self, buyer: Actor, good: usize, gap: f64) {
        if !(gap.is_finite() && gap > 0.0) {
            return;
        }
        let outcome = self.outcomes.entry((buyer, good)).or_default();
        outcome.overbid = smaller(outcome.overbid, gap);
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
            if let Some(gap) = outcome.overbid {
                row.overbid = smaller(row.overbid, gap);
            }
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
fn on_grid(value: f64, tick: f64, up: bool) -> f64 {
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

/// # Raise Step
///
/// The size of the raise a buyer's bid takes, as a share of the market price.
///
/// A buyer that found no seller all day, or only offers under one buy step,
/// has no gap to size the raise by, so it raises `deal.step_max`. Otherwise it is
/// [`fail_step`] of its smallest gap. Returns that raise.
pub fn raise_step(outcome: &BuyerOutcome, config: &DealConfig) -> f64 {
    if outcome.finds_no_seller() {
        config.step_max
    } else {
        fail_step(outcome.gap, config)
    }
}

/// # Cut Step
///
/// The size of the cut a buyer's bid takes after it struck a meeting far under
/// it, as a share of the market price.
///
/// `gap` is the bid less the ask, over the market price. The cut is the gap, at
/// most `deal.step_max`, the mirror of a raise. A gap that is not a positive
/// finite number cuts nothing. Returns that cut.
pub fn cut_step(gap: f64, config: &DealConfig) -> f64 {
    if gap.is_finite() && gap > 0.0 {
        gap.min(config.step_max)
    } else {
        0.0
    }
}

/// A line's room to pay more for its inputs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineMargin {
    /// Expected revenue less expected cost over expected revenue, from 0 to 1.
    pub share: f64,
    /// The differential, over the market price, at which a bid for one of
    /// the line's inputs stops rising.
    pub cap: f64,
}

/// # Line Margin
///
/// What a line leaves its firm to pay more for an input.
///
/// `revenue` and `cost` are one run's expected revenue and expected cost at
/// the current market prices. The margin share is `(revenue - cost) / revenue`
/// clamped to 0 to 1. A line with no revenue, no cost, a non-finite value,
/// or a share under `deal.margin_min` has no room, and returns nothing, so
/// its firm raises as it did without a margin. Otherwise every input of the
/// line is allowed to cost more by the same factor, so each keeps its cost
/// share, up to the factor at which the line keeps `deal.margin_keep` of its
/// margin. A bid for any one input stops rising at `(1 - margin_keep) *
/// (revenue - cost) / cost` over its market price. Returns that room.
pub fn line_margin(revenue: f64, cost: f64, config: &DealConfig) -> Option<LineMargin> {
    if !(revenue.is_finite() && cost.is_finite() && revenue > 0.0 && cost > 0.0) {
        return None;
    }
    let share = ((revenue - cost) / revenue).clamp(0.0, 1.0);
    if share <= 0.0 || share < config.margin_min {
        return None;
    }
    let cap = (1.0 - config.margin_keep) * (revenue - cost) / cost;
    Some(LineMargin { share, cap })
}

/// # Margin Raise Step
///
/// The size of the raise a firm's bid takes for an input of a line with
/// `margin`, as a share of the market price.
///
/// It is [`raise_step`] with the top lifted from `deal.step_max` to
/// `step_max * (1 + margin_boost * share)`. A buyer that found no seller takes
/// that top, and one sized by a gap takes the gap and a step under it. Returns
/// that raise.
pub fn margin_raise_step(outcome: &BuyerOutcome, margin: &LineMargin, config: &DealConfig) -> f64 {
    let top = config.step_max * (1.0 + config.margin_boost * margin.share);
    if outcome.finds_no_seller() {
        top
    } else {
        match outcome.gap {
            Some(gap) if gap.is_finite() && gap > 0.0 => (gap + config.step).min(top),
            _ => config.step,
        }
    }
}

/// # Sold Out
///
/// Whether a seller's day left it sold out.
///
/// `posted` is the offer it posted, `remaining` what is left of it and `step`
/// the good's buy step. A seller sold out when it sold some and what is left
/// is under one step, since no buyer can take a crumb under a step. An
/// offer posted under one step that sold none is not sold out: it never
/// had a step to sell, and counting it sent asks up without end. Returns that
/// check.
pub fn sold_out(posted: f64, remaining: f64, step: f64) -> bool {
    posted - remaining > 1e-9 && remaining + 1e-9 < step
}

/// # Revert
///
/// Pulls differential `diff` a `rate` share of the way back to 0, then holds it
/// within `band` of 0. Returns the new differential.
pub fn revert(diff: f64, rate: f64, band: f64) -> f64 {
    (diff * (1.0 - rate)).clamp(-band, band)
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

#[cfg(test)]
mod deal_should {
    use super::*;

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
    fn raise_a_bid_that_found_no_seller_by_the_most() {
        let config = DealConfig::default();
        let refused = BuyerOutcome { raise: true, gap: Some(0.02), ..Default::default() };
        near(raise_step(&refused, &config), 0.03);
        let none = BuyerOutcome { raise: true, no_seller: true, ..Default::default() };
        near(raise_step(&none, &config), 0.075);
        // Both on one day: the most.
        let both = BuyerOutcome { raise: true, no_seller: true, gap: Some(0.01), ..Default::default() };
        near(raise_step(&both, &config), 0.075);
        // A buyer that bought some found a seller, so it does not raise.
        let ran_out = BuyerOutcome { no_seller: true, bought: true, ..Default::default() };
        assert!(!ran_out.raises());
        assert!(!ran_out.finds_no_seller());
        assert!(none.raises() && refused.raises());
        // Priced out with no gap, a purse miss at a covering bid, is a step.
        let purse = BuyerOutcome { raise: true, ..Default::default() };
        near(raise_step(&purse, &config), 0.01);
    }

    #[test]
    fn a_raise_stays_without_a_fall_back() {
        let config = DealConfig::default();
        assert_eq!(config.reversion_rate, 0.0);
        let mut diff = 0.0;
        for _ in 0..4 {
            diff = revert(step_by(diff, true, config.step_max, &config), config.reversion_rate, config.band);
        }
        // Four most raises hold: nothing takes any of it back.
        near(diff, 0.30);
    }

    #[test]
    fn revert_toward_zero_and_hold_within_the_band() {
        near(revert(0.10, 0.02, 0.5), 0.098);
        near(revert(-0.10, 0.02, 0.5), -0.098);
        near(revert(0.0, 0.02, 0.5), 0.0);
        // A differential past the band is held at its edge.
        near(revert(0.9, 0.02, 0.5), 0.5);
        near(revert(-3.0, 0.02, 0.5), -0.5);
        near(revert(0.5, 0.02, 0.5), 0.49);
        // A rate of 0 only clamps.
        near(revert(0.3, 0.0, 0.5), 0.3);
        near(revert(0.7, 0.0, 0.5), 0.5);
        // Under steady one-way pressure of a step a day and a 2% fall-back it
        // settles near the band: the step in equals the share out.
        let mut config = DealConfig::default();
        config.reversion_rate = 0.02;
        let mut diff = 0.0;
        for _ in 0..2000 {
            diff = revert(step_diff(diff, true, &config), config.reversion_rate, config.band);
        }
        assert!(diff > 0.45 && diff <= config.band, "{diff}");
    }

    #[test]
    fn count_a_seller_sold_out_only_after_a_sale_that_leaves_a_crumb() {
        // Five posted, all sold, and three posted with half a step left of a
        // step of one: both sold out.
        assert!(sold_out(5.0, 0.0, 1.0));
        assert!(sold_out(3.0, 0.5, 1.0));
        // A step or more left is not a crumb.
        assert!(!sold_out(5.0, 1.0, 1.0));
        assert!(!sold_out(5.0, 3.0, 1.0));
        // An offer posted under a step that sold nothing was never on sale.
        assert!(!sold_out(0.5, 0.5, 1.0));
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
    fn cut_a_bid_by_the_gap_up_to_the_most() {
        let config = DealConfig::default();
        near(cut_step(0.03, &config), 0.03);
        near(cut_step(0.075, &config), 0.075);
        near(cut_step(0.40, &config), 0.075);
        near(cut_step(0.0, &config), 0.0);
        near(cut_step(-0.1, &config), 0.0);
        near(cut_step(f64::NAN, &config), 0.0);
        let wide = DealConfig { step_max: 0.2, ..DealConfig::default() };
        near(cut_step(0.15, &wide), 0.15);
        near(cut_step(0.40, &wide), 0.20);
    }

    #[test]
    fn note_the_smallest_overbid_gap_and_leave_out_a_bad_one() {
        let mut day = DealDay::default();
        day.note_overbid(Actor::Pop(1), 3, 0.30);
        day.note_overbid(Actor::Pop(1), 3, 0.12);
        day.note_overbid(Actor::Pop(1), 3, 0.50);
        day.note_overbid(Actor::Pop(2), 3, 0.0);
        day.note_overbid(Actor::Pop(2), 3, f64::NAN);
        near(day.outcomes[&(Actor::Pop(1), 3)].overbid.unwrap(), 0.12);
        assert!(!day.outcomes.contains_key(&(Actor::Pop(2), 3)));
    }

    #[test]
    fn find_a_lines_room_to_pay_more_for_an_input() {
        let config = DealConfig::default();
        // Revenue 2, cost 1: half the revenue is margin. Inputs may cost
        // 1.5 times as much and the line keeps half of its margin: cap 0.5.
        let line = line_margin(2.0, 1.0, &config).unwrap();
        near(line.share, 0.5);
        near(line.cap, 0.5);
        // Revenue 1.2, cost 1.0: share 1/6, cap 0.1. Raising every input
        // 10% leaves 0.1 of the 0.2 margin.
        let line = line_margin(1.2, 1.0, &config).unwrap();
        near(line.share, 1.0 / 6.0);
        near(line.cap, 0.1);
        near(1.2 - 1.0 * (1.0 + line.cap), 0.5 * (1.2 - 1.0));
        // A share is at most 1, and a free line has a cost of 0: no room.
        assert!(line_margin(5.0, 0.0, &config).is_none());
        // Thin, none and losing lines get nothing.
        assert!(line_margin(1.04, 1.0, &config).is_none());
        assert!(line_margin(1.0, 1.0, &config).is_none());
        assert!(line_margin(0.8, 1.0, &config).is_none());
        assert!(line_margin(f64::NAN, 1.0, &config).is_none());
        assert!(line_margin(0.0, 1.0, &config).is_none());
        // The keep share and the thin line mark are config.
        let keep_all = DealConfig { margin_keep: 1.0, ..DealConfig::default() };
        near(line_margin(2.0, 1.0, &keep_all).unwrap().cap, 0.0);
        let keep_none = DealConfig { margin_keep: 0.0, margin_min: 0.0, ..DealConfig::default() };
        near(line_margin(2.0, 1.0, &keep_none).unwrap().cap, 1.0);
        assert!(line_margin(1.04, 1.0, &keep_none).is_some());
    }

    #[test]
    fn lift_the_top_of_a_firm_raise_with_the_margin() {
        let config = DealConfig::default();
        let full = LineMargin { share: 1.0, cap: 1.0 };
        let half = LineMargin { share: 0.5, cap: 1.0 };
        let none = BuyerOutcome { no_seller: true, ..Default::default() };
        // No seller: the top, 1.5 times the most at full margin.
        near(margin_raise_step(&none, &full, &config), 0.075 * 1.5);
        near(margin_raise_step(&none, &half, &config), 0.075 * 1.25);
        // A gap is still the gap and a step, under the lifted top.
        let small = BuyerOutcome { raise: true, gap: Some(0.02), ..Default::default() };
        near(margin_raise_step(&small, &full, &config), 0.03);
        let large = BuyerOutcome { raise: true, gap: Some(0.30), ..Default::default() };
        near(margin_raise_step(&large, &full, &config), 0.075 * 1.5);
        near(margin_raise_step(&large, &half, &config), 0.075 * 1.25);
        near(margin_raise_step(&large, &none_margin(), &config), 0.075);
        // No gap: one step.
        let gapless = BuyerOutcome { raise: true, ..Default::default() };
        near(margin_raise_step(&gapless, &full, &config), 0.01);
        // A boost of 0 gives the plain raise.
        let flat = DealConfig { margin_boost: 0.0, ..DealConfig::default() };
        near(margin_raise_step(&none, &full, &flat), raise_step(&none, &flat));
        near(margin_raise_step(&large, &full, &flat), raise_step(&large, &flat));
    }

    fn none_margin() -> LineMargin {
        LineMargin { share: 0.0, cap: 0.0 }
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
        day.outcomes.insert((Actor::Pop(1), 1), BuyerOutcome { overbid: Some(0.2), ..Default::default() });
        other.note_overbid(Actor::Pop(1), 1, 0.12);
        day.buyable.insert(8);
        day.absorb(other);
        near(day.traded_value[&1], 2.0);
        near(day.traded_units[&1], 3.0);
        assert_eq!(day.tries, vec![1, 0, 1]);
        assert_eq!(day.misses, vec![1, 0, 0]);
        assert_eq!(
            day.outcomes[&(Actor::Pop(1), 1)],
            BuyerOutcome { raise: true, no_seller: true, overbid: Some(0.12), bought: false, gap: None }
        );
        assert_eq!(day.buyable.len(), 2);
    }
}
