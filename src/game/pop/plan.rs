//! Extra Pop methods and line-value helpers.
//!
//! The second impl Pop and related free functions.
//! Split from pop.rs.

use super::Pop;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::process::Process;
use crate::game::job::JobLine;
use crate::game::good::TIME;
use crate::game::process::{InputEffect, InputType, ProcessInput};

impl Pop {
    /// # Idle Shares
    ///
    /// Whether this pop's craft time and labor time are 0.
    ///
    /// `line` and `process` are the line being judged, counted once. A job
    /// line whose process is not loaded adds no time. Returns whether craft
    /// time is 0, then whether labor time is 0.
    pub(crate) fn idle_shares(&self, factuals: &Factuals, line: &JobLine, process: &Process) -> (bool, bool) {
        let mut craft = 0.0;
        let mut labor = 0.0;
        for existing in &self.job.lines {
            if std::ptr::eq(existing, line) {
                continue;
            }
            let Some(found) = factuals.get_process(existing.process) else {
                continue;
            };
            let time = line_time(existing.target, found.work_time(factuals));
            if found.is_labor() {
                labor += time;
            } else {
                craft += time;
            }
        }
        let mine = line_time(line.target, process.work_time(factuals));
        if process.is_labor() {
            labor += mine;
        } else {
            craft += mine;
        }
        (craft <= 0.0, labor <= 0.0)
    }
}

/// # Rise Or Step Down
///
/// Moves `held` toward `goal`.
///
/// A hold below `goal` becomes `goal`. A hold above `goal` falls by
/// `step` and not past `goal`. Returns the new hold.
pub(crate) fn rise_or_step_down(held: f64, goal: f64, step: f64) -> f64 {
    debug_assert!(held.is_finite() && held >= 0.0);
    debug_assert!(goal.is_finite() && goal >= 0.0);
    debug_assert!(step.is_finite() && step >= 0.0);
    if held < goal { goal } else { (held - step).max(goal) }
}

/// Output value, input cost, and profit per time of one job process.
///
/// [`line_value`] decides these. Good [`TIME`] is in none of them. `output`
/// is one iteration's non-time outputs. `cost` is [`spent_input_value`] of
/// one iteration, and a labor process counts none. `per_time` is output
/// minus cost, divided by required time. No required time is 0. The profit
/// vote reads `per_time`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineValue {
    pub output: f64,
    pub cost: f64,
    pub per_time: f64,
}

impl LineValue {
    /// # Margin Percent
    ///
    /// Percentage gain or loss of output on cost.
    ///
    /// The gain is `output` minus `cost`, over `cost`. No cost has no
    /// percentage. Returns that percent, or none.
    pub fn margin_percent(&self) -> Option<f64> {
        if self.cost > 0.0 {
            Some((self.output - self.cost) / self.cost * 100.0)
        } else {
            None
        }
    }
}

/// # Line Value
///
/// The numbers in [`LineValue`] for one job process.
///
/// `process` is the recipe. `market` prices the goods. An output
/// `factuals` lists as not for sale, such as a skill, is left out: it has
/// no buyer, so a price it carries is not income. Returns that value.
pub fn line_value(process: &Process, market: Option<&Market>, factuals: &Factuals) -> LineValue {
    let mut output = 0.0;
    for row in &process.outputs {
        if row.good == TIME || factuals.get_good(row.good).is_some_and(|good| !good.is_buyable()) {
            continue;
        }
        output += row.amount * market_price(market, row.good);
    }
    debug_assert!(output.is_finite() && output >= 0.0);
    let cost = if process.is_labor() { 0.0 } else { spent_input_value(process, market, factuals, 1.0) };
    debug_assert!(cost.is_finite() && cost >= 0.0);
    let time = process.work_time(factuals);
    let per_time = if time == 0.0 { 0.0 } else { (output - cost) / time };
    debug_assert!(per_time.is_finite());
    LineValue { output, cost, per_time }
}

/// # Materials On Offer
///
/// Whether every material `process` spends is offered on `market` today.
///
/// The materials are the rows [`spent_input_value`] counts: the required
/// [`InputType::Destroyed`] and [`InputType::Consumed`] inputs other than
/// [`TIME`]. A good `market` has no row for is not on offer. Returns false
/// when any is not offered, and true for a process that spends none.

pub(crate) fn weighted_process(items: &[(f64, usize)], rng: &mut impl rand::Rng) -> Option<usize> {
    let total: f64 = items.iter().map(|(weight, _)| weight.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let mut roll = rng.r#gen::<f64>() * total;
    for &(weight, id) in items {
        roll -= weight.max(0.0);
        if roll <= 0.0 {
            return Some(id);
        }
    }
    items.last().map(|(_, id)| *id)
}

pub(crate) fn materials_on_offer(process: &Process, market: &Market, factuals: &Factuals) -> bool {
    process
        .inputs
        .iter()
        .filter(|input| {
            input.good != TIME
                && !input.is_optional()
                && (input.is_bucket() || process.self_supplies_labor(input.good, factuals).is_none())
        })
        .filter(|input| matches!(input.input_type, InputType::Destroyed | InputType::Consumed))
        .all(|input| market.goods.get(&input.good).is_some_and(|row| row.offered > 0.0))
}

/// # Spent Input Value
///
/// Market value of the required inputs `iterations` runs of `process` spend.
///
/// `market` prices the goods. A missing market prices every good at 1. The
/// inputs counted are the required [`InputType::Destroyed`] and
/// [`InputType::Consumed`] rows. Good [`TIME`], optional inputs,
/// [`InputType::Factor`], and [`InputType::Capital`] are left out. Each row
/// is its amount times `iterations` times its price. Returns the sum.
pub(crate) fn spent_input_value(
    process: &Process, market: Option<&Market>, factuals: &Factuals, iterations: f64,
) -> f64 {
    let mut value = 0.0;
    for input in &process.inputs {
        if input.good == TIME
            || input.is_optional()
            || (!input.is_bucket() && process.self_supplies_labor(input.good, factuals).is_some())
        {
            continue;
        }
        if !matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
            continue;
        }
        value += input.amount * iterations * market_price(market, input.good);
    }
    value
}

/// # Time Steps
///
/// Whole planning steps in `time`.
///
/// `step` is one step of the morning grant. The count is `time / step`,
/// rounded to the nearest whole step, and not below 0. A step of 0 is 0.
/// Returns that count.
pub(crate) fn time_steps(time: f64, step: f64) -> i32 {
    debug_assert!(time.is_finite() && time >= 0.0);
    debug_assert!(step.is_finite() && step >= 0.0);
    if step == 0.0 {
        return 0;
    }
    let steps = (time / step).round();
    if steps <= 0.0 {
        0
    } else if steps >= i32::MAX as f64 {
        i32::MAX
    } else {
        steps as i32
    }
}

/// # Line Time
///
/// Time a job target already claims.
///
/// `target` is the line's iterations. `None` is no time. `time_per` is
/// the required time of one iteration. No required time treats the target
/// as time already. Returns that time.
pub(crate) fn line_time(target: Option<f64>, time_per: f64) -> f64 {
    let iterations = target.unwrap_or(0.0);
    debug_assert!(iterations.is_finite() && iterations >= 0.0);
    debug_assert!(time_per.is_finite() && time_per >= 0.0);
    if time_per > 0.0 {
        iterations * time_per
    } else {
        iterations
    }
}

/// # Market Price
///
/// Abstract value of one unit of `good` on `market`.
///
/// The value is [`Market::price`]. No market prices every good at 1.
/// Returns that value.
pub fn market_price(market: Option<&Market>, good: usize) -> f64 {
    market.map_or(1.0, |market| market.price(good))
}

/// # Optional Keeps Value
///
/// Whether one use of `input` keeps [`iteration_margin`], served by its
/// current good, see [`optional_keeps_value_by`].
pub(crate) fn optional_keeps_value(
    process: &Process, input: &ProcessInput, market: Option<&Market>,
) -> bool {
    optional_keeps_value_by(process, input, input.good, market)
}

/// # Optional Keeps Value By
///
/// Whether one use of `input`, served by `member`, keeps
/// [`iteration_margin`].
///
/// `process` is the recipe. `member` is the good of the slot that serves
/// the run, and its efficiency scales the slot's effects, see
/// [`ProcessInput::effect_scale`]. `market` prices the goods. No market
/// prices every good at 1. The optional is judged alone, against the recipe
/// without it. Returns whether its margin is at least that base.
pub(crate) fn optional_keeps_value_by(
    process: &Process, input: &ProcessInput, member: usize, market: Option<&Market>,
) -> bool {
    let without = iteration_margin(process, market, None);
    let with = iteration_margin(process, market, Some((input, member)));
    with + 1e-9 >= without
}

/// # Optional Gain
///
/// What one use of `input`, served by `member`, adds to one iteration of
/// `process`: its [`iteration_margin`] with the optional less the margin
/// without it.
///
/// `member` is the good of the slot that serves the run, and its efficiency
/// scales the slot's effects, see [`ProcessInput::effect_scale`]. `market`
/// prices the goods. No market prices every good at 1. The gain of an
/// optional capital input is the value its effects add to a run, before its
/// own wear. Returns that gain, which can be 0 or less.
pub(crate) fn optional_gain(
    process: &Process, input: &ProcessInput, member: usize, market: Option<&Market>,
) -> f64 {
    iteration_margin(process, market, Some((input, member))) - iteration_margin(process, market, None)
}

/// # Iteration Margin
///
/// Output value of one iteration, minus the input value.
///
/// `optional` is the slot included and the member that serves it, when it
/// is `Some`. Each effect of the slot is scaled by that member's
/// [`ProcessInput::effect_scale`], as a run scales it. No market prices
/// every good at 1. Good [`TIME`] is left out. Required destroyed or consumed inputs
/// are the base cost. Capital and factors are not. A destroyed or consumed
/// optional adds its listed cost. Its [`InputEffect::Output`] multiplies
/// non-fixed output, starting from 1. [`InputEffect::Throughput`] scales
/// non-fixed output and non-fixed required cost. [`InputEffect::Input`]
/// reduces that required cost and is clamped to 0..=1.
/// [`InputEffect::ExtraOutput`] adds its amount at the good's price. Birth
/// and mortality are ignored. Fixed outputs are not multiplied. Returns
/// that margin.
fn iteration_margin(
    process: &Process, market: Option<&Market>, optional: Option<(&ProcessInput, usize)>,
) -> f64 {
    let mut output_mult = 1.0;
    let mut throughput = 1.0;
    let mut input_mult = 1.0;
    let mut extra = 0.0;
    if let Some((input, member)) = optional {
        if let Some(effects) = input.optional_effects() {
            let scale = input.effect_scale(member);
            for effect in effects.iter().map(|effect| effect.scaled(scale)) {
                match effect {
                    InputEffect::Throughput(v) => throughput += v,
                    InputEffect::Input(v) => input_mult -= v,
                    InputEffect::Output(v) => output_mult += v,
                    InputEffect::ExtraOutput(good, amount) => {
                        extra += amount * market_price(market, good);
                    }
                    InputEffect::BirthRate(_) | InputEffect::MortalityRate(_, _) => {}
                }
            }
        }
    }
    input_mult = input_mult.clamp(0.0, 1.0);
    let output_mod = output_mult * throughput;
    let input_mod = input_mult * throughput;
    let mut value = extra;
    for row in &process.outputs {
        if row.good == TIME {
            continue;
        }
        let amount = if row.fixed { row.amount } else { row.amount * output_mod };
        value += amount * market_price(market, row.good);
    }
    for input in &process.inputs {
        if input.good == TIME || input.is_optional() {
            continue;
        }
        if !matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
            continue;
        }
        let amount = if input.fixed { input.amount } else { input.amount * input_mod };
        value -= amount * market_price(market, input.good);
    }
    if let Some((input, _)) = optional {
        if matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
            value -= input.amount * market_price(market, input.good);
        }
    }
    value
}

