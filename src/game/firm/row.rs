//! Firm property row.
//!
//! Split from firm.rs.

use super::FirmPRow;
use crate::game::factuals::Factuals;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::pop::line_value;
use crate::game::process::{InputType, Process};
use crate::game::util::{HashMap, HashSet};
use super::run_step;

impl FirmPRow {
    /// # New
    ///
    /// A zero ledger. Same value as [`Self::default`].
    pub fn new() -> Self {
        Self::default()
    }

    /// # Holding
    ///
    /// Units held in this row: `quantity` plus capital tied up in `used`.
    /// Returns that sum.
    pub fn holding(&self) -> f64 {
        self.quantity + self.used
    }

    /// # Available
    ///
    /// On-hand units not earmarked.
    ///
    /// `quantity` and `reserve` are finite, and `quantity` is at least
    /// `reserve`. A deficit under `1e-6` is treated as nothing left.
    pub fn available(&self) -> f64 {
        debug_assert!(self.quantity.is_finite() && self.reserve.is_finite());
        let left = self.quantity - self.reserve;
        if left < 0.0 {
            debug_assert!(
                left > -1e-6,
                "quantity {} reserve {}",
                self.quantity,
                self.reserve
            );
            return 0.0;
        }
        left
    }

    /// # Spend Aged First
    ///
    /// Removes `units` from the pile, spending old stock before fresh.
    ///
    /// A zero amount changes nothing. `fresh` is a portion of `quantity`,
    /// and `units` is no greater than `quantity`.
    pub fn spend_aged_first(&mut self, units: f64) {
        debug_assert!(units.is_finite() && units >= 0.0);
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite());
        self.keep_fresh_inside();
        debug_assert!(self.fresh >= 0.0);
        debug_assert!(self.fresh <= self.quantity);
        debug_assert!(
            units <= self.quantity + 1e-9 * self.quantity.max(1.0),
            "units {} quantity {}",
            units,
            self.quantity
        );
        let units = units.min(self.quantity);
        if units == 0.0 {
            return;
        }
        let aged = self.quantity - self.fresh;
        let from_fresh = (units - aged).max(0.0);
        self.fresh -= from_fresh;
        self.keep_fresh_inside();
    }

    /// # Keep Fresh Inside
    ///
    /// Pulls `fresh` back into `0..=quantity` when it sits a scrap outside.
    ///
    /// A spend can leave `fresh` just under 0, or just over `quantity` once
    /// the units have left the pile. A gap of `1e-6` or more is left in
    /// place. A smaller gap is stored on the bound it crossed.
    pub fn keep_fresh_inside(&mut self) {
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite());
        if self.fresh < 0.0 {
            debug_assert!(
                self.fresh > -1e-6,
                "fresh {} quantity {}",
                self.fresh,
                self.quantity
            );
            self.fresh = 0.0;
        } else if self.fresh > self.quantity {
            debug_assert!(
                self.fresh - self.quantity < 1e-6,
                "fresh {} quantity {}",
                self.fresh,
                self.quantity
            );
            self.fresh = self.quantity;
        }
    }

    /// # With Quantity
    ///
    /// Sets quantity. Must be `>= 0.0`.
    pub fn with_quantity(mut self, quantity: f64) -> Self {
        debug_assert!(quantity >= 0.0, "quantity must be >= 0.0");
        self.quantity = quantity;
        self
    }

    /// # With Reserve
    ///
    /// Sets the reserve. Must be `>= 0.0`.
    pub fn with_reserve(mut self, reserve: f64) -> Self {
        debug_assert!(reserve >= 0.0, "reserve must be >= 0.0");
        self.reserve = reserve;
        self
    }

    /// # Fresh Share
    ///
    /// Fraction of `quantity` that is fresh.
    ///
    /// `fresh` is a portion of `quantity`. Returns `0` when `quantity` is `0`.
    pub fn fresh_share(&self) -> f64 {
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite() && self.fresh >= 0.0);
        debug_assert!(self.fresh <= self.quantity);
        if self.quantity == 0.0 {
            return 0.0;
        }
        self.fresh / self.quantity
    }
}


/// # Held Line
///
/// A later line kept at the least target as the last supplier of its good.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HeldLine {
    /// Days in a row the line has been held.
    pub days: u32,
    /// Coin the line has lost while held: each day's cost past its revenue.
    pub burned: f64,
    /// Days in a row the held line completed no run.
    pub quiet_days: u32,
}

/// # Bump
///
/// Counts one more day in `days` for `key` when `holds`, else clears it.
/// Returns the count after.
pub(crate) fn bump(days: &mut HashMap<usize, u32>, key: usize, holds: bool) -> u32 {
    if !holds {
        days.remove(&key);
        return 0;
    }
    let count = days.entry(key).or_insert(0);
    *count += 1;
    *count
}

/// # Splits By Runs
///
/// Whether `input` is a required good a line uses up in proportion to its
/// runs: destroyed or consumed, not optional, and not time. Returns that.
pub(crate) fn splits_by_runs(input: &crate::game::process::ProcessInput) -> bool {
    !input.is_optional()
        && input.good != TIME
        && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
}

/// # Shared Needs
///
/// Units each shared good is needed today by the lines with a set run.
///
/// `lines` holds each line's process, the day's run target and its listed
/// optionals. `factuals` supplies the processes. A line with a target
/// above 0 needs its target times the amount of each input that
/// [`splits_by_runs`]. Only goods two or more such lines need are kept.
/// Returns the summed need of each kept good.
pub(crate) fn shared_needs(lines: &[(usize, Option<f64>, Vec<usize>)], factuals: &Factuals) -> HashMap<usize, f64> {
    let mut need: HashMap<usize, (f64, u32)> = HashMap::default();
    for (process_id, target, _) in lines {
        let (Some(process), Some(n)) = (factuals.get_process(*process_id), *target) else {
            continue;
        };
        if n <= 0.0 {
            continue;
        }
        for input in process.inputs.iter().filter(|input| splits_by_runs(input)) {
            let entry = need.entry(input.good).or_insert((0.0, 0));
            entry.0 += n * input.amount;
            entry.1 += 1;
        }
    }
    need.into_iter().filter(|(_, (_, users))| *users >= 2).map(|(good, (units, _))| (good, units)).collect()
}

/// # Gap Toward
///
/// Moves `fraction` of the way from `current` to `aim`, at least one
/// [`run_step`] in that direction, and never past `aim`. Returns the new
/// value.
/// # Output Short
///
/// Whether `process`'s first output is short on `market`.
///
/// Short is [`crate::game::market::MarketGood::short_days`] above 0: buyers
/// sought more than was offered on the last market day. It clears the
/// first day offers cover the bids. No market, no output, or no row for
/// the good is not short. Returns that.
pub(crate) fn output_short(process: &Process, market: Option<&Market>) -> bool {
    process
        .outputs
        .first()
        .and_then(|output| market?.goods.get(&output.good))
        .is_some_and(|row| row.short_days > 0)
}

/// # Recipe Pays
///
/// Whether one run of `process` is worth more than the inputs it spends,
/// at `market` prices.
///
/// The worth and the spend are [`line_value`]'s output and cost. No
/// market prices every good at 1. Returns that.
pub(crate) fn recipe_pays(process: &Process, market: Option<&Market>, factuals: &Factuals) -> bool {
    let value = line_value(process, market, factuals);
    value.output > value.cost + 1e-12
}

pub(crate) fn gap_toward(current: f64, aim: f64, fraction: f64) -> f64 {
    let gap = aim - current;
    if gap.abs() < 1e-9 {
        return current;
    }
    let raw = (gap.abs() * fraction).max(run_step(current, gap > 0.0)).min(gap.abs());
    if gap > 0.0 { current + raw } else { current - raw }
}

/// # Made Goods
///
/// The goods `process` puts out, time aside. Returns them.
pub(crate) fn made_goods(process: &Process) -> HashSet<usize> {
    process
        .outputs
        .iter()
        .filter(|output| output.good != TIME)
        .map(|output| output.good)
        .collect()
}

/// # Spent Goods
///
/// The goods `process` spends as required destroyed or consumed inputs,
/// time aside. Returns them.
pub(crate) fn spent_goods(process: &Process) -> HashSet<usize> {
    process
        .inputs
        .iter()
        .filter(|input| {
            input.good != TIME
                && !input.is_optional()
                && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
        })
        .map(|input| input.good)
        .collect()
}

/// # Output Price Trend
///
/// The smoothed daily price change of `process`'s first output on `market`.
///
/// No market, or a good the market does not list, is 0. Positive is rising.
pub(crate) fn output_price_trend(process: &Process, market: Option<&Market>) -> f64 {
    let Some(market) = market else { return 0.0 };
    let Some(output) = process.outputs.first() else { return 0.0 };
    market.goods.get(&output.good).map(|row| row.price_trend).unwrap_or(0.0)
}


