//! # Subsistence
//!
//! Options a pop runs with the time its job lines leave.
//!
//! Each option is a [`ProcessTag::Subsistence`] process in world data. Its
//! time input is in household-days, see [`Pop::household_day`], and its
//! outputs are per household run. Multipliers and unlocks are optional
//! inputs, capital wears through [`Pop::decay_goods`], and land use is an
//! ordinary input bought like any other.
//!
//! A pop runs each option up to once per household a day with no optional
//! input. Each further run of the same option needs a second unit of every
//! non-skill optional input the option draws, see [`Pop::plan_subsistence`].
//!
//! A good is valued at [`good_value`]: its market price once it has traded
//! `pop.subsistence_trade_days` days in a row, and otherwise the lower of
//! its market price and its cost to make by subsistence. A pop's time is
//! worth at least its next hour in the best option it can start,
//! [`Pop::best_option_next_hour`].
//!
//! [`ProcessTag::Subsistence`]: crate::game::process::ProcessTag::Subsistence

use std::collections::{BTreeMap};
use crate::game::util::HashMap;

use crate::game::deal;
use crate::game::desire::{Desire, DesireTargetType};
use crate::game::factuals::Factuals;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::personality::pop_savings_days;
use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessResult};

use super::plan::market_price;
use super::Pop;

/// # Input Source
///
/// Where a subsistence plan finds an option's required inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputSource {
    /// Only the units the pop holds.
    Held,
    /// The units the pop holds, and any good on sale at the market, at its
    /// price.
    Market,
}

/// # Subsistence Run
///
/// One option's part of a day's subsistence plan.
#[derive(Debug, Clone, PartialEq)]
pub struct SubsistenceRun {
    /// The subsistence process.
    pub process: usize,
    /// Iterations planned. One iteration is one household run.
    pub iterations: f64,
    /// Optional input goods the runs draw, the ones worth their cost.
    pub optionals: Vec<usize>,
}

/// # Subsistence Options
///
/// Every [`Process::is_subsistence`] process in `factuals`, lowest id first.
pub fn subsistence_options(factuals: &Factuals) -> Vec<&Process> {
    let mut options: Vec<&Process> = factuals.each_process().filter(|process| process.is_subsistence()).collect();
    options.sort_unstable_by_key(|process| process.id);
    options
}

/// # Is Skill
///
/// Whether `good` is a skill. Skills never count toward the repeat rule.
fn is_skill(factuals: &Factuals, good: usize) -> bool {
    factuals.get_good(good).is_some_and(|good| good.is_skill())
}

/// # Trades
///
/// Whether `good` traded on `market` for at least
/// `pop.subsistence_trade_days` days in a row, see
/// [`crate::game::market::MarketGood::trade_days`].
fn trades(factuals: &Factuals, market: &Market, good: usize) -> bool {
    let days = factuals.config.pop.subsistence_trade_days;
    market.goods.get(&good).is_some_and(|row| row.trade_days >= days)
}

/// # Good Value
///
/// What one unit of `good` is worth to a pop's own use.
///
/// A good that [`trades`] is worth its [`Market::price`]. Any other good is
/// worth the lower of that price and [`subsistence_cost_price`], so a
/// quote nobody trades never makes a good worth more than it costs to make.
/// A good no option makes is worth its price. No market values every good
/// at 1. Returns that value.
pub fn good_value(factuals: &Factuals, market: Option<&Market>, good: usize) -> f64 {
    let Some(market) = market else {
        return 1.0;
    };
    let price = market.price(good);
    if trades(factuals, market, good) {
        return price;
    }
    match subsistence_cost_price(factuals, market, good) {
        Some(cost) => price.min(cost),
        None => price,
    }
}

/// # Sell Value
///
/// What one unit of `good` past the pop's own need is worth: its
/// [`Market::price`] when it [`trades`], and 0 otherwise, since a good
/// nobody trades cannot be sold. No market is 0.
fn sell_value(factuals: &Factuals, market: Option<&Market>, good: usize) -> f64 {
    market.filter(|market| trades(factuals, market, good)).map_or(0.0, |market| market.price(good))
}

/// # Subsistence Cost Price
///
/// The cheapest cost of one unit of `good` made by a subsistence option.
///
/// An option's cost is its required time, in household-days, times
/// [`Factuals::household_day`] times [`Market::time_price`], plus its other
/// required inputs at [`input_charge`], over the units of `good` one run
/// makes. [`Market::time_price`] is set once and never moves, so this is a
/// stable number. Returns the lowest, or `None` when no option makes the
/// good.
pub fn subsistence_cost_price(factuals: &Factuals, market: &Market, good: usize) -> Option<f64> {
    cost_price_among(&subsistence_options(factuals), factuals, market, good)
}

/// [`subsistence_cost_price`] over `options`, which are
/// [`subsistence_options`] of `factuals`.
fn cost_price_among(options: &[&Process], factuals: &Factuals, market: &Market, good: usize) -> Option<f64> {
    let mut cheapest: Option<f64> = None;
    for &process in options {
        let made: f64 = process.outputs.iter().filter(|row| row.good == good).map(|row| row.amount).sum();
        if made <= 0.0 {
            continue;
        }
        let mut cost = process.required_time() * factuals.household_day() * market.time_price;
        for input in &process.inputs {
            if input.good == TIME || input.is_optional() {
                continue;
            }
            cost += input_charge(factuals, Some(market), input);
        }
        let unit = cost / made;
        if unit.is_finite() && unit >= 0.0 {
            cheapest = Some(cheapest.map_or(unit, |best: f64| best.min(unit)));
        }
    }
    cheapest
}

/// # Subsistence Cache
///
/// The [`subsistence_options`] of a world and the
/// [`subsistence_cost_price`] of each good they make on one market, worked
/// out once and read by every valuation that follows.
///
/// The cost prices read the market's prices, so a cache holds only while
/// that market's prices stand still: it is built for one pass, such as the
/// day's subsistence runs or the pop shop, during which the market is not
/// changed, and dropped after. Every value it gives is the one the uncached
/// call gives on that market.
pub struct SubsistenceCache<'f> {
    /// Every subsistence option, lowest id first.
    options: Vec<&'f Process>,
    /// The cost price of each good an option makes, when built with a market.
    cost: Option<crate::game::util::FixedHashMap<usize, Option<f64>>>,
}

impl<'f> SubsistenceCache<'f> {
    /// The options of `factuals` and, with a `market`, the cost price of
    /// every good they make on it.
    pub fn new(factuals: &'f Factuals, market: Option<&Market>) -> Self {
        let options = subsistence_options(factuals);
        let cost = market.map(|market| {
            let mut cost = crate::game::util::FixedHashMap::default();
            for process in &options {
                for row in &process.outputs {
                    cost.entry(row.good).or_insert_with(|| cost_price_among(&options, factuals, market, row.good));
                }
            }
            cost
        });
        SubsistenceCache { options, cost }
    }

    /// Every subsistence option, lowest id first.
    pub fn options(&self) -> &[&'f Process] {
        &self.options
    }

    /// [`subsistence_cost_price`] of `good` on `market`, the market the
    /// cache was built with.
    fn cost_price(&self, factuals: &Factuals, market: &Market, good: usize) -> Option<f64> {
        match &self.cost {
            // A good no option makes has no cost price.
            Some(cost) => cost.get(&good).copied().flatten(),
            None => cost_price_among(&self.options, factuals, market, good),
        }
    }
}

/// # Plan Memo
///
/// What one pop's subsistence valuations reuse while its stock, the
/// market, and the units a plan has made stand still.
///
/// `keep` is [`Pop::own_use_keep`], which reads only the pop and the
/// market. `needs` holds each good's [`Pop::need_weights`] for the
/// current made units. Whoever changes those units clears it with
/// [`PlanMemo::clear`], so every value is the one a fresh call gives.
pub(crate) struct PlanMemo {
    /// [`Pop::own_use_keep`] of the pop on the market.
    keep: f64,
    /// Each good's need weights read so far.
    needs: std::cell::RefCell<Vec<(usize, (f64, f64))>>,
}

impl PlanMemo {
    /// A memo for `pop` on `market`, with no need weights read.
    fn new(pop: &Pop, factuals: &Factuals, market: Option<&Market>) -> Self {
        PlanMemo { keep: pop.own_use_keep(factuals, market), needs: std::cell::RefCell::new(Vec::new()) }
    }

    /// Drops the need weights read, after the made units change.
    fn clear(&self) {
        self.needs.borrow_mut().clear();
    }

    /// [`Pop::need_weights`] of `good` with `extra` made, read once.
    fn need_weights(&self, pop: &Pop, factuals: &Factuals, good: usize, extra: &HashMap<usize, f64>) -> (f64, f64) {
        if let Some(&(_, weights)) = self.needs.borrow().iter().find(|(seen, _)| *seen == good) {
            return weights;
        }
        let weights = pop.need_weights(factuals, good, extra);
        self.needs.borrow_mut().push((good, weights));
        weights
    }
}

/// [`good_value`] with the cost prices read from `cache`, built on `market`.
pub(crate) fn good_value_in(cache: &SubsistenceCache<'_>, factuals: &Factuals, market: Option<&Market>, good: usize) -> f64 {
    let Some(market) = market else {
        return 1.0;
    };
    let price = market.price(good);
    if trades(factuals, market, good) {
        return price;
    }
    match cache.cost_price(factuals, market, good) {
        Some(cost) => price.min(cost),
        None => price,
    }
}

/// # Input Charge
///
/// What one iteration's use of `input` costs.
///
/// A destroyed or consumed input costs its amount at [`market_price`]. A
/// capital input costs its amount at that price times
/// [`deal::wear_rate`] of its working decay, at least `deal.min_wear`, as
/// a firm's capital is costed. A factor costs nothing.
fn input_charge(factuals: &Factuals, market: Option<&Market>, input: &ProcessInput) -> f64 {
    let price = market_price(market, input.good);
    match input.input_type {
        InputType::Destroyed | InputType::Consumed => input.amount * price,
        InputType::Capital => {
            let decay = factuals.get_good(input.good).map_or(0.0, |good| good.working_decay());
            input.amount * price * deal::wear_rate(decay, factuals.config.deal.min_wear)
        }
        InputType::Factor => 0.0,
    }
}

/// # Served Optional
///
/// An optional slot of a process and the member good that serves it, whose
/// efficiency scales the slot's effects, see [`ProcessInput::effect_scale`].
type Served<'a> = (&'a ProcessInput, usize);

/// # Run Outputs
///
/// The goods one iteration of `process` puts out with `optionals` held.
///
/// [`InputEffect::Output`] and [`InputEffect::Throughput`] scale outputs
/// that are not fixed, and [`InputEffect::ExtraOutput`] adds its good. Each
/// effect is scaled by the efficiency of the member serving its slot, as a
/// run scales it. Time is left out. Returns each good and its units.
fn run_outputs(process: &Process, optionals: &[Served]) -> Vec<(usize, f64)> {
    let mut output_mult = 1.0;
    let mut throughput = 1.0;
    let mut made = Vec::new();
    for (input, member) in optionals {
        let scale = input.effect_scale(*member);
        for effect in input.optional_effects().into_iter().flatten().map(|effect| effect.scaled(scale)) {
            match effect {
                InputEffect::Output(v) => output_mult += v,
                InputEffect::Throughput(v) => throughput += v,
                InputEffect::ExtraOutput(good, amount) => made.push((good, amount)),
                InputEffect::Input(_) | InputEffect::BirthRate(_) | InputEffect::MortalityRate(_, _) => {}
            }
        }
    }
    for row in &process.outputs {
        if row.good == TIME {
            continue;
        }
        let amount = if row.fixed { row.amount } else { row.amount * output_mult * throughput };
        made.push((row.good, amount));
    }
    made
}

/// # Desire Share
///
/// Share of `desire` a pop still wants made, given its stock and the
/// units in `extra` a plan has already made.
///
/// For a consumed good, the stock is every consumed target that is not
/// industrial, held units times efficiency, over the desire's amount, in
/// days. The share falls from 1 with no stock to 0 at
/// `pop.subsistence_stock_days` days. A setting of 0 returns 1. For a used
/// good, such as a hut, the stock is every used target the same way, and
/// the share falls from 1 to 0 as that stock reaches the desire's amount.
fn desire_share(
    pop: &Pop, factuals: &Factuals, desire: &Desire, kind: DesireTargetType, extra: &HashMap<usize, f64>,
) -> f64 {
    let full = match kind {
        DesireTargetType::Consume => factuals.config.pop.subsistence_stock_days,
        DesireTargetType::Use => 1.0,
    };
    debug_assert!(full.is_finite() && full >= 0.0);
    if full == 0.0 {
        return 1.0;
    }
    let mut held = 0.0;
    let mut seen = Vec::new();
    for target in &desire.target {
        let same = matches!(
            (target.desire_type, kind),
            (DesireTargetType::Consume, DesireTargetType::Consume) | (DesireTargetType::Use, DesireTargetType::Use)
        );
        if !same || seen.contains(&target.good) {
            continue;
        }
        seen.push(target.good);
        if factuals.get_good(target.good).is_none_or(|good| good.is_industrial()) {
            continue;
        }
        let units = pop.holding(target.good) + extra.get(&target.good).copied().unwrap_or(0.0);
        held += units * target.efficiency;
    }
    let days = held / desire.amount;
    (1.0 - days / full).clamp(0.0, 1.0)
}

/// # Plan Lane
///
/// One option's state while [`Pop::plan_subsistence`] runs.
struct Lane<'a> {
    process: &'a Process,
    optionals: Vec<&'a ProcessInput>,
    done: f64,
}

impl Pop {
    /// # Household Day
    ///
    /// Time units in one of this pop's household-days: its
    /// [`Self::time_grant`] over its households. Returns 0 with no
    /// households.
    pub fn household_day(&self, factuals: &Factuals) -> f64 {
        let households = self.demographics.household.count;
        if !(households.is_finite() && households > 0.0) {
            return 0.0;
        }
        self.time_grant(factuals) / households
    }

    /// # Subsistence Days
    ///
    /// The household-days this pop's [`Self::subsistence_rate`] gives
    /// subsistence: the rate times its households. Returns that.
    pub fn subsistence_days(&self) -> f64 {
        let households = self.demographics.household.count.max(0.0);
        let days = self.subsistence_rate * households;
        if days.is_finite() { days.max(0.0) } else { 0.0 }
    }

    /// # Need Weight
    ///
    /// Share of a unit of `good` that goes to this pop's own need.
    ///
    /// The larger of the two shares [`Self::need_weights`] gives. Returns
    /// that share, from 0 to 1.
    pub fn need_weight(&self, factuals: &Factuals, good: usize, extra: &HashMap<usize, f64>) -> f64 {
        let (basic, above) = self.need_weights(factuals, good, extra);
        basic.max(above)
    }

    /// # Need Weights
    ///
    /// Share of a unit of `good` that goes to this pop's basic desires, and
    /// share that goes to its desires above the basic tier.
    ///
    /// Each is the highest [`desire_share`] among the desires of that part
    /// that take `good`, with `extra` counted as held. An industrial good,
    /// or one no desire takes, is 0 for both. Returns the basic share, then
    /// the share above basic, each from 0 to 1.
    pub fn need_weights(&self, factuals: &Factuals, good: usize, extra: &HashMap<usize, f64>) -> (f64, f64) {
        if factuals.get_good(good).is_none_or(|spec| spec.is_industrial()) {
            return (0.0, 0.0);
        }
        let mut basic: f64 = 0.0;
        let mut above: f64 = 0.0;
        for (tier, desires) in self.desires.iter().enumerate() {
            for desire in desires {
                if !(desire.amount > 0.0) {
                    continue;
                }
                let Some(target) = desire.target.iter().find(|target| target.good == good) else {
                    continue;
                };
                let share = desire_share(self, factuals, desire, target.desire_type, extra);
                if tier == 0 {
                    basic = basic.max(share);
                } else {
                    above = above.max(share);
                }
            }
        }
        (basic, above)
    }

    /// # Coin Hunger
    ///
    /// How far this pop is from its savings, from 0 to 1.
    ///
    /// 1 less the coin it holds in `market`'s principal currency over its
    /// savings target, [`pop_savings_days`] of its personality times
    /// [`Self::day_savings`]. A market with no principal, or a target that
    /// is not above 0, is 0. Returns that share, clamped to 0 to 1.
    pub fn coin_hunger(&self, market: &Market) -> f64 {
        let Some(principal) = market.principal() else {
            return 0.0;
        };
        let target = pop_savings_days(&self.personality) * self.day_savings(market);
        if !(target.is_finite() && target > 0.0) {
            return 0.0;
        }
        let hunger = 1.0 - self.holding(principal) / target;
        if hunger.is_finite() { hunger.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// # Own Use Keep
    ///
    /// Share of the own-use value of goods above the basic tier this pop
    /// keeps when it weighs subsistence against work.
    ///
    /// `1 - pop.coin_hunger * hunger`, with hunger from
    /// [`Self::coin_hunger`]. With no market it is 1. Returns that share,
    /// from 0 to 1.
    pub fn own_use_keep(&self, factuals: &Factuals, market: Option<&Market>) -> f64 {
        let Some(market) = market else {
            return 1.0;
        };
        let weight = factuals.config.pop.coin_hunger.clamp(0.0, 1.0);
        if weight == 0.0 {
            return 1.0;
        }
        (1.0 - weight * self.coin_hunger(market)).clamp(0.0, 1.0)
    }

    /// # Output Worth
    ///
    /// What `amount` units of `good` from a subsistence run are worth to
    /// this pop.
    ///
    /// [`Self::need_weights`] splits a unit into its basic share and its
    /// share above basic. The own-use share is the larger of the basic
    /// share and the share above basic times `keep`, see
    /// [`Self::own_use_keep`], at [`good_value`]. The part no desire takes,
    /// 1 less the larger of the two shares, is at [`sell_value`]. Basic
    /// shares are never scaled.
    fn output_worth(
        &self, cache: &SubsistenceCache<'_>, memo: &PlanMemo, factuals: &Factuals, market: Option<&Market>,
        good: usize, amount: f64, extra: &HashMap<usize, f64>, keep: f64,
    ) -> f64 {
        let (basic, above) = memo.need_weights(self, factuals, good, extra);
        let weight = basic.max(above);
        let own = basic.max(above * keep);
        amount * (own * good_value_in(cache, factuals, market, good) + (1.0 - weight) * sell_value(factuals, market, good))
    }

    /// # Run Value
    ///
    /// Net worth of one iteration of `process` with `optionals` held.
    ///
    /// The outputs, see [`run_outputs`], at [`Self::output_worth`] with
    /// [`Self::own_use_keep`], less
    /// every required input other than time and every optional in
    /// `optionals` at [`input_charge`]. Each optional is a slot and the
    /// member serving it, see [`Served`]. Returns that value, which may be 0
    /// or less.
    pub fn run_value(
        &self, process: &Process, factuals: &Factuals, market: Option<&Market>, extra: &HashMap<usize, f64>,
        optionals: &[Served],
    ) -> f64 {
        let memo = PlanMemo::new(self, factuals, market);
        self.run_value_in(&SubsistenceCache::new(factuals, market), &memo, process, factuals, market, extra, optionals)
    }

    /// [`Self::run_value`] with the options and cost prices in `cache`,
    /// and the keep share and need weights in `memo`, read for `extra`.
    fn run_value_in(
        &self, cache: &SubsistenceCache<'_>, memo: &PlanMemo, process: &Process, factuals: &Factuals,
        market: Option<&Market>, extra: &HashMap<usize, f64>, optionals: &[Served],
    ) -> f64 {
        let keep = memo.keep;
        let mut value = 0.0;
        for (good, amount) in run_outputs(process, optionals) {
            value += self.output_worth(cache, memo, factuals, market, good, amount, extra, keep);
        }
        for input in &process.inputs {
            if input.good == TIME || input.is_optional() {
                continue;
            }
            value -= input_charge(factuals, market, input);
        }
        for (input, _) in optionals {
            value -= input_charge(factuals, market, input);
        }
        value
    }

    /// # Option Per Time
    ///
    /// [`Self::run_value`] over the time one iteration takes, in time
    /// units: its household-days times [`Self::household_day`]. Returns 0
    /// when the run takes no time.
    pub fn option_per_time(
        &self, process: &Process, factuals: &Factuals, market: Option<&Market>, extra: &HashMap<usize, f64>,
        optionals: &[Served],
    ) -> f64 {
        let memo = PlanMemo::new(self, factuals, market);
        self.option_per_time_in(&SubsistenceCache::new(factuals, market), &memo, process, factuals, market, extra, optionals)
    }

    /// [`Self::option_per_time`] with the options and cost prices in `cache`,
    /// and the keep share and need weights in `memo`.
    fn option_per_time_in(
        &self, cache: &SubsistenceCache<'_>, memo: &PlanMemo, process: &Process, factuals: &Factuals,
        market: Option<&Market>, extra: &HashMap<usize, f64>, optionals: &[Served],
    ) -> f64 {
        let time = process.required_time() * self.household_day(factuals);
        if !(time.is_finite() && time > 0.0) {
            return 0.0;
        }
        self.run_value_in(cache, memo, process, factuals, market, extra, optionals) / time
    }

    /// # Worth Optional
    ///
    /// Whether one use of `input`, served by `member`, adds at least its own
    /// cost to an iteration of `process`: [`Self::run_value`] with it at
    /// least that without it.
    fn worth_optional(
        &self, cache: &SubsistenceCache<'_>, memo: &PlanMemo, process: &Process, input: &ProcessInput,
        member: usize, factuals: &Factuals, market: Option<&Market>, extra: &HashMap<usize, f64>,
    ) -> bool {
        let with = self.run_value_in(cache, memo, process, factuals, market, extra, &[(input, member)]);
        let without = self.run_value_in(cache, memo, process, factuals, market, extra, &[]);
        with + 1e-12 >= without
    }

    /// # Can Start
    ///
    /// Whether every required input of `process` other than time is in
    /// reach: `held` covers one iteration, every member of a bucket slot
    /// counted, or `source` is
    /// [`InputSource::Market`] and the good is listed on `market` and for
    /// sale.
    fn can_start(
        process: &Process, factuals: &Factuals, market: Option<&Market>, source: InputSource,
        held: &HashMap<usize, f64>,
    ) -> bool {
        process.inputs.iter().filter(|input| input.good != TIME && !input.is_optional()).all(|input| {
            input.slot_units(held) + 1e-9 >= input.amount
                || (source == InputSource::Market
                    && factuals.is_for_sale(input.good)
                    && market.is_some_and(|market| market.goods.contains_key(&input.good)))
        })
    }

    /// # Best Option Next Hour
    ///
    /// Value per unit of time of the next hour in the best subsistence
    /// option this pop can start now.
    ///
    /// Each option whose required inputs it holds or can buy on `market`,
    /// see [`Self::can_start`], is valued at [`Self::option_per_time`] at
    /// the pop's current stock, with the optionals it holds that are worth
    /// their cost. The prices are today's, so a price move reaches this the
    /// same day. A pop with no households or no options is 0. Returns the
    /// highest value, at least 0.
    pub fn best_option_next_hour(&self, factuals: &Factuals, market: Option<&Market>) -> f64 {
        self.best_option_next_hour_in(&SubsistenceCache::new(factuals, market), factuals, market)
    }

    /// [`Self::best_option_next_hour`] with the options and cost prices in
    /// `cache`.
    pub fn best_option_next_hour_in(
        &self, cache: &SubsistenceCache<'_>, factuals: &Factuals, market: Option<&Market>,
    ) -> f64 {
        if self.household_day(factuals) <= 0.0 {
            return 0.0;
        }
        let source = if market.is_some() { InputSource::Market } else { InputSource::Held };
        let extra = HashMap::default();
        // Nothing is made here, so the need weights hold for every option.
        let memo = PlanMemo::new(self, factuals, market);
        let mut best: f64 = 0.0;
        for &process in cache.options() {
            let held = self.option_stock(process);
            if !Self::can_start(process, factuals, market, source, &held) {
                continue;
            }
            // Each held optional is served by the member a run takes first.
            let optionals: Vec<Served> = process
                .inputs
                .iter()
                .filter(|input| input.is_optional() && input.good != TIME)
                .filter(|input| input.slot_units(&held) > 1e-9)
                .map(|input| (input, input.lead_by(|good| held.get(&good).copied().unwrap_or(0.0))))
                .filter(|&(input, member)| self.worth_optional(cache, &memo, process, input, member, factuals, market, &extra))
                .collect();
            best = best.max(self.option_per_time_in(cache, &memo, process, factuals, market, &extra, &optionals));
        }
        if best.is_finite() { best.max(0.0) } else { 0.0 }
    }

    /// # Option Stock
    ///
    /// Units on hand, see [`Self::on_hand`], of each input of `process`
    /// other than time, every member of a bucket slot included.
    fn option_stock(&self, process: &Process) -> HashMap<usize, f64> {
        process
            .inputs
            .iter()
            .filter(|input| input.good != TIME)
            .flat_map(|input| input.members().iter().copied())
            .map(|good| (good, self.on_hand(good)))
            .collect()
    }

    /// # On Hand
    ///
    /// Units of `good` a subsistence run can draw: the row's quantity.
    ///
    /// Capital in use and currency savings are left out, since a run
    /// takes neither. Subsistence runs after the pop's job, before decay
    /// returns its used capital, so a tool the job used that day is not on
    /// hand. A good the pop has never held is 0.
    pub(crate) fn on_hand(&self, good: usize) -> f64 {
        self.property.get(&good).map_or(0.0, |row| row.quantity)
    }

    /// # Plan Subsistence
    ///
    /// The options this pop runs with `days` household-days, and how many
    /// iterations of each.
    ///
    /// Time goes in steps of `pop.plan_step_share` of the grant. Each step
    /// goes to the option with the highest [`Self::option_per_time`] above
    /// 0, at the stock the pop holds plus what earlier steps made, so a
    /// need the plan has filled stops counting and the next option takes
    /// over. Inputs are counted on hand, see [`Self::on_hand`], the units
    /// a run can draw. An option starts only when [`Self::can_start`]
    /// passes for `source`. With [`InputSource::Held`] the units on hand
    /// of each required input also limit its iterations.
    ///
    /// The repeat rule: an option runs up to once per household with no
    /// optional input. Past that, each iteration needs a unit of every
    /// non-skill optional input the option draws still held after the runs
    /// before it, so a second run needs a second unit. An option with no
    /// such input stops at one run per household. Capital is used once a
    /// day, so a tool one option used is not there for the next.
    ///
    /// An optional is drawn when it is worth its cost, see
    /// [`Self::worth_optional`]. The plan stops when time is gone or no
    /// option has value. Returns the runs in the order they were first
    /// picked.
    pub fn plan_subsistence(
        &self, factuals: &Factuals, market: Option<&Market>, days: f64, source: InputSource,
    ) -> Vec<SubsistenceRun> {
        self.plan_subsistence_in(&SubsistenceCache::new(factuals, market), factuals, market, days, source)
    }

    /// [`Self::plan_subsistence`] with the options and cost prices in `cache`.
    pub fn plan_subsistence_in(
        &self, cache: &SubsistenceCache<'_>, factuals: &Factuals, market: Option<&Market>, days: f64,
        source: InputSource,
    ) -> Vec<SubsistenceRun> {
        let households = self.demographics.household.count;
        if !(days.is_finite() && days > 0.0) || !(households.is_finite() && households > 0.0) {
            return Vec::new();
        }
        if self.household_day(factuals) <= 0.0 {
            return Vec::new();
        }
        let step = (factuals.config.pop.plan_step_share * households).max(1e-6);
        let mut extra: HashMap<usize, f64> = HashMap::default();
        let mut held: HashMap<usize, f64> = HashMap::default();
        let mut lanes: Vec<Lane> = Vec::new();
        // Cleared each time a step adds to `extra`.
        let memo = PlanMemo::new(self, factuals, market);
        for &process in cache.options() {
            for input in process.inputs.iter().filter(|input| input.good != TIME) {
                for &good in input.members() {
                    held.entry(good).or_insert_with(|| self.on_hand(good));
                }
            }
            if !Self::can_start(process, factuals, market, source, &held) {
                continue;
            }
            // A lane is judged by the member a run takes first at the start.
            let optionals: Vec<&ProcessInput> = process
                .inputs
                .iter()
                .filter(|input| input.is_optional() && input.good != TIME)
                .filter(|input| {
                    let member = input.lead_by(|good| held.get(&good).copied().unwrap_or(0.0));
                    self.worth_optional(cache, &memo, process, input, member, factuals, market, &extra)
                })
                .collect();
            lanes.push(Lane { process, optionals, done: 0.0 });
        }
        let mut left = days;
        let mut order: Vec<usize> = Vec::new();
        let mut planned: HashMap<usize, f64> = HashMap::default();
        while left > 1e-9 {
            // The last step changed what is made, so the need weights are read again.
            memo.clear();
            let mut best: Option<(usize, f64, f64)> = None;
            for (index, lane) in lanes.iter().enumerate() {
                let room = lane_room(lane, households, &held, source, factuals);
                if room <= 1e-9 {
                    continue;
                }
                let active = active_optionals(lane, &held);
                let value = self.option_per_time_in(cache, &memo, lane.process, factuals, market, &extra, &active);
                if value > 1e-12 && best.is_none_or(|(_, top, _)| value > top) {
                    best = Some((index, value, room));
                }
            }
            let Some((index, _, room)) = best else {
                break;
            };
            let lane = &mut lanes[index];
            let time = lane.process.required_time();
            let iterations = (step / time).min(left / time).min(room);
            if !(iterations > 1e-12) {
                break;
            }
            let active = active_optionals(lane, &held);
            for (good, amount) in run_outputs(lane.process, &active) {
                *extra.entry(good).or_insert(0.0) += amount * iterations;
            }
            for input in lane.process.inputs.iter().filter(|input| input.good != TIME && !input.is_optional()) {
                draw_slot(&mut held, input, input.amount * iterations);
            }
            for (input, _) in &active {
                draw_slot(&mut held, input, input.amount * iterations);
            }
            lane.done += iterations;
            left -= iterations * time;
            let id = lane.process.id;
            if !planned.contains_key(&id) {
                order.push(id);
            }
            *planned.entry(id).or_insert(0.0) += iterations;
        }
        order
            .into_iter()
            .map(|id| {
                let lane = lanes.iter().find(|lane| lane.process.id == id).expect("planned lane");
                SubsistenceRun {
                    process: id,
                    iterations: planned[&id],
                    optionals: lane.optionals.iter().flat_map(|input| input.members().iter().copied()).collect(),
                }
            })
            .collect()
    }

    /// # Run Subsistence
    ///
    /// Runs this pop's subsistence options with the time its
    /// [`Self::subsistence_rate`] leaves.
    ///
    /// The budget is the rate times [`Self::time_grant`], at most the time
    /// held, in household-days. [`Self::plan_subsistence`] picks the runs
    /// from held inputs, priced at `market`, and each goes through
    /// [`Process::do_process`] against the pop's stock, with time counted in
    /// household-days. Inputs are spent, capital is marked used so it wears
    /// at night, and outputs are added as made and counted in
    /// [`crate::game::pop_property::PopPRow::subsisted`]. Only the time the
    /// runs take is spent; the rest is left idle. A rate of 0 does nothing.
    pub fn run_subsistence(&mut self, factuals: &Factuals, market: Option<&Market>) {
        self.run_subsistence_in(&SubsistenceCache::new(factuals, market), factuals, market);
    }

    /// [`Self::run_subsistence`] with the options and cost prices in
    /// `cache`, built on `market` for the day's runs.
    pub fn run_subsistence_in(&mut self, cache: &SubsistenceCache<'_>, factuals: &Factuals, market: Option<&Market>) {
        // Controlled owner pops buy their own needs and do not subsist.
        if self.controlled {
            return;
        }
        let rate = self.subsistence_rate;
        debug_assert!(rate.is_finite() && rate >= 0.0);
        let day = self.household_day(factuals);
        if rate <= 0.0 || day <= 0.0 {
            return;
        }
        let time = (rate * self.time_grant(factuals)).min(self.holding(TIME));
        let mut days = time / day;
        if !(days > 1e-12) {
            return;
        }
        let plan = self.plan_subsistence_in(cache, factuals, market, days, InputSource::Held);
        for run in plan {
            if days <= 1e-12 {
                break;
            }
            let Some(process) = factuals.get_process(run.process) else {
                continue;
            };
            let mut inputs = HashMap::default();
            for input in &process.inputs {
                let listed = input.members().iter().any(|good| run.optionals.contains(good));
                if input.good == TIME || (input.is_optional() && !listed) {
                    continue;
                }
                // A bucket slot runs on every member held.
                for &good in input.members() {
                    let units = self.on_hand(good);
                    if units > 0.0 {
                        inputs.insert(good, units);
                    }
                }
            }
            inputs.insert(TIME, days);
            let result = process.do_process(&inputs, Some(run.iterations), factuals);
            if result.iterations <= 0.0 {
                continue;
            }
            days = (days - result.spent.get(&TIME).copied().unwrap_or(0.0)).max(0.0);
            let result = scale_time(result, day);
            let made: Vec<(usize, f64)> = result
                .changes
                .iter()
                .filter(|(good, _)| **good != TIME)
                .map(|(good, change)| (*good, change + result.spent.get(good).copied().unwrap_or(0.0)))
                .filter(|(_, made)| *made > 0.0)
                .collect();
            self.apply_job_result(&result);
            for (good, units) in made {
                if let Some(row) = self.property.get_mut(&good) {
                    row.subsisted += units;
                }
            }
        }
    }

    /// # Subsistence Buys
    ///
    /// The units this pop shops for its subsistence, beyond what it holds.
    ///
    /// [`Self::plan_subsistence`] plans [`Self::subsistence_days`] with
    /// inputs on sale at `market` in reach. Required inputs are every
    /// planned iteration's amount. An optional input on sale is sought only
    /// while it is worth its cost at today's price, see
    /// [`Self::worth_optional`], so a pop does not ask for it above the
    /// price where its gain no longer covers its use. A capital or factor
    /// optional, such as a tool or a bucket, serves one run per household
    /// at a time, so it is sought for the most any one option asks: up to
    /// one run per household of that option. A destroyed or consumed
    /// optional is spent by each run, so it is sought for every option it
    /// is worth to, added up. Skills are never bought. Units held are
    /// taken off. A bucket slot seeks its current good, and units held of
    /// its other members are taken off that good too. Returns the required and the optional shortfalls, by
    /// good, lowest id first.
    pub(crate) fn subsistence_buys(
        &self, factuals: &Factuals, market: &Market,
    ) -> (Vec<(usize, f64)>, Vec<(usize, f64)>) {
        self.subsistence_buys_in(&SubsistenceCache::new(factuals, Some(market)), factuals, market)
    }

    /// [`Self::subsistence_buys`] with the options and cost prices in
    /// `cache`, built on `market`.
    pub(crate) fn subsistence_buys_in(
        &self, cache: &SubsistenceCache<'_>, factuals: &Factuals, market: &Market,
    ) -> (Vec<(usize, f64)>, Vec<(usize, f64)>) {
        let plan = self.plan_subsistence_in(cache, factuals, Some(market), self.subsistence_days(), InputSource::Market);
        let households = self.demographics.household.count.max(0.0);
        let extra = HashMap::default();
        let memo = PlanMemo::new(self, factuals, Some(market));
        let mut required: BTreeMap<usize, f64> = BTreeMap::new();
        let mut optional: BTreeMap<usize, f64> = BTreeMap::new();
        // Units held of a bucket's other members, which cover its current good.
        let mut cover: BTreeMap<usize, f64> = BTreeMap::new();
        for run in &plan {
            let Some(process) = factuals.get_process(run.process) else {
                continue;
            };
            for input in &process.inputs {
                if input.good == TIME || is_skill(factuals, input.good) {
                    continue;
                }
                if input.is_bucket() {
                    let others = input.units_by(|good| if good == input.good { 0.0 } else { self.holding(good) });
                    let entry = cover.entry(input.good).or_insert(0.0);
                    *entry = entry.max(others);
                }
                if !input.is_optional() {
                    *required.entry(input.good).or_insert(0.0) += run.iterations * input.amount;
                } else if factuals.is_for_sale(input.good)
                    && market.goods.contains_key(&input.good)
                    && self.worth_optional(cache, &memo, process, input, input.good, factuals, Some(market), &extra)
                {
                    let ask = run.iterations.min(households) * input.amount;
                    let entry = optional.entry(input.good).or_insert(0.0);
                    if matches!(input.input_type, InputType::Capital | InputType::Factor) {
                        *entry = entry.max(ask);
                    } else {
                        *entry += ask;
                    }
                }
            }
        }
        let short = |needs: BTreeMap<usize, f64>| -> Vec<(usize, f64)> {
            needs
                .into_iter()
                .map(|(good, need)| (good, need - self.holding(good) - cover.get(&good).copied().unwrap_or(0.0)))
                .filter(|(_, gap)| *gap > 1e-9)
                .collect()
        };
        (short(required), short(optional))
    }
}

/// # Active Optionals
///
/// The optionals of `lane` with units still held, each with the member a
/// run takes first, see [`ProcessInput::lead_by`]. A unit covers the share
/// of a run it holds, as [`Process::do_process_leg`] counts it.
fn active_optionals<'a>(lane: &Lane<'a>, held: &HashMap<usize, f64>) -> Vec<Served<'a>> {
    lane.optionals
        .iter()
        .filter(|input| input.slot_units(held) > 1e-9)
        .map(|&input| (input, input.lead_by(|good| held.get(&good).copied().unwrap_or(0.0))))
        .collect()
}

/// # Draw Slot
///
/// Takes `units` of the slot `input` off `held`, its members in
/// [`ProcessInput::draw_order`], as a run takes them. A pile never goes
/// under 0.
fn draw_slot(held: &mut HashMap<usize, f64>, input: &ProcessInput, units: f64) {
    let mut left = units;
    for good in input.draw_order() {
        if left <= 0.0 {
            break;
        }
        let pile = held.entry(good).or_insert(0.0);
        let take = pile.max(0.0).min(left);
        *pile -= take;
        left -= take;
    }
}

/// # Lane Room
///
/// Iterations `lane` may still add.
///
/// Up to `households` iterations need no optional input. Past that, the
/// room is the fewest units held over amount among the lane's non-skill
/// optionals, and 0 when it draws none. With [`InputSource::Held`], the
/// held units of each required input other than time over its amount
/// also cap the room. A bucket slot counts every member held.
fn lane_room(
    lane: &Lane, households: f64, held: &HashMap<usize, f64>, source: InputSource, factuals: &Factuals,
) -> f64 {
    let mut room = if lane.done + 1e-9 < households {
        households - lane.done
    } else {
        let mut units: Option<f64> = None;
        for input in &lane.optionals {
            if is_skill(factuals, input.good) {
                continue;
            }
            let have = input.slot_units(held) / input.amount;
            units = Some(units.map_or(have, |low: f64| low.min(have)));
        }
        units.unwrap_or(0.0)
    };
    if source == InputSource::Held {
        for input in lane.process.inputs.iter().filter(|input| input.good != TIME && !input.is_optional()) {
            room = room.min(input.slot_units(held) / input.amount);
        }
    }
    room.max(0.0)
}

/// # Scale Time
///
/// `result` with its time counted in time units instead of household-days:
/// the time it spent and changed, times `day`.
fn scale_time(mut result: ProcessResult, day: f64) -> ProcessResult {
    if let Some(spent) = result.spent.get_mut(&TIME) {
        *spent *= day;
    }
    if let Some(change) = result.changes.get_mut(&TIME) {
        *change *= day;
    }
    if let Some(used) = result.used_inputs.get_mut(&TIME) {
        *used *= day;
    }
    result
}
