//! Firm batch planning, gap math, and growth checks.
//!
//! Split from plan.rs.

use super::Firm;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::process::Process;
use crate::game::config::{FIRM_MIN_TARGET, FIRM_GAP_STEP};
use crate::game::good::TIME;
use crate::game::process::InputType;
use crate::game::pop::firm_purse;
use super::{run_step, needs_daily_input, buffer_days, trend_step};

impl Firm {
    pub fn plan_batches(&mut self, factuals: &Factuals, market: Option<&Market>) {
        let config = &factuals.config.firm;
        self.batch_runs.clear();
        for at in 0..self.production_line_count() {
            let rate = self.production_line_at(at).target.unwrap_or(0.0);
            let process = factuals.get_process(self.production_line_at(at).process);
            let fractional = rate > 1e-9 && rate < 1.0 - 1e-9;
            let stockless = process.is_some_and(|process| self.capital_runs(process).is_none());
            let daily = stockless && fractional && process.is_some_and(|process| needs_daily_input(process, factuals));
            if let (true, Some(process)) = (daily, process) {
                self.batch_tally.remove(&at);
                self.plan_daily(at, rate, process, factuals, market);
                continue;
            }
            self.catch_up.remove(&at);
            self.catch_up_order.remove(&at);
            self.chronic.remove(&at);
            let batching = stockless && config.batch_days > 0.0 && fractional;
            let Some(process) = process.filter(|_| batching) else {
                self.batch_tally.remove(&at);
                continue;
            };
            let (span, cover_ok) = self.output_cover(process, factuals, market);
            let tally = (self.batch_tally.get(&at).copied().unwrap_or(0.0) + rate).min(2.0);
            let batch = (rate * span).min(1.0);
            let runs = if tally + 1e-9 >= batch && cover_ok {
                if tally >= 1.0 { tally.floor() } else { tally }
            } else {
                0.0
            };
            self.batch_tally.insert(at, tally - runs);
            self.batch_runs.insert(at, runs);
        }
    }

    /// # Output Cover
    ///
    /// Whether the firm's stock of `process`'s first output leaves room to
    /// run it, and the span of days that stock is judged over.
    ///
    /// The span is [`buffer_days`] of the output's rot at
    /// `firm.stock_keep_share`, at most `firm.batch_days` and at least 1.
    /// The stock covers when it is no more than `span` days of
    /// [`FirmPRow::sold_avg`]; a firm with no sales record has no cover to
    /// judge. An output that is short on `market` always has room. Returns the
    /// span and whether there is room.
    pub(crate) fn output_cover(&self, process: &Process, factuals: &Factuals, market: Option<&Market>) -> (f64, bool) {
        let config = &factuals.config.firm;
        let output = process.outputs.first().map(|output| output.good);
        let rot = output.and_then(|good| factuals.get_good(good)).map_or(0.0, |good| good.decay_rate);
        let span = buffer_days(rot, config.stock_keep_share, config.batch_days).max(1.0);
        let row = output.and_then(|good| self.property.get(&good));
        let stock = row.map_or(0.0, |row| row.quantity);
        let short = output
            .and_then(|good| market.and_then(|market| market.goods.get(&good)))
            .is_some_and(|row| row.short_days > 0);
        let room = short
            || match row.and_then(|row| row.sold_avg) {
                Some(sold) => stock <= sold * span + 1e-9,
                None => true,
            };
        (span, room)
    }

    /// # Plan Daily
    ///
    /// Writes tomorrow's order for line `at`, a daily line planned at `rate`
    /// runs a day, see [`Self::plan_batches`].
    ///
    /// With no room by [`Self::output_cover`] the order is 0 and the backlog
    /// and any chronic flag are dropped, since the firm holds enough of the
    /// output. Otherwise the backlog, [`Self::catch_up`], takes off the runs
    /// it added to today's order, [`Self::catch_up_order`], and adds the
    /// line's `attempted` less its `completed` today, held to
    /// `firm.backlog_days` times `rate`. Tomorrow's catch-up is the backlog
    /// held to `firm.catch_up_days` times `rate`, and an order of `rate` plus
    /// the catch-up goes in [`Self::batch_runs`]. With no backlog the line has
    /// no order and runs its target.
    ///
    /// A backlog at its cap marks the line chronically short, see
    /// [`Self::chronic`]: its required inputs with a shortfall of a tenth or
    /// more, see [`Self::input_shortfall`], or all its required inputs when
    /// none has. The mark clears when the backlog falls under half the cap.
    pub(crate) fn plan_daily(&mut self, at: usize, rate: f64, process: &Process, factuals: &Factuals, market: Option<&Market>) {
        let (_, room) = self.output_cover(process, factuals, market);
        if !room {
            self.catch_up.remove(&at);
            self.catch_up_order.remove(&at);
            self.chronic.remove(&at);
            self.batch_runs.insert(at, 0.0);
            return;
        }
        let config = &factuals.config.firm;
        let line = &self.production_line_at(at);
        let missed = (line.attempted - line.completed).max(0.0);
        let cap = config.backlog_days.max(0.0) * rate.max(0.0);
        let owed = self.catch_up.get(&at).copied().unwrap_or(0.0);
        let served = self.catch_up_order.get(&at).copied().unwrap_or(0.0);
        let backlog = ((owed - served).max(0.0) + missed).min(cap);
        let carry = backlog.min(config.catch_up_days.max(0.0) * rate.max(0.0));
        if backlog > 1e-9 {
            self.catch_up.insert(at, backlog);
        } else {
            self.catch_up.remove(&at);
        }
        if carry > 1e-9 {
            self.catch_up_order.insert(at, carry);
            self.batch_runs.insert(at, rate + carry);
        } else {
            self.catch_up_order.remove(&at);
        }
        if cap > 1e-9 && backlog + 1e-9 >= cap {
            let required: Vec<usize> = process
                .inputs
                .iter()
                .filter(|input| !input.is_optional() && input.good != TIME)
                .map(|input| input.good)
                .collect();
            let short: Vec<usize> = required.iter().copied().filter(|&good| self.input_shortfall(good) >= factuals.config.firm.input_shortfall_threshold).collect();
            self.chronic.insert(at, if short.is_empty() { required } else { short });
        } else if cap <= 1e-9 || backlog < cap / 2.0 {
            self.chronic.remove(&at);
        }
    }

    /// # Chase Gap
    ///
    /// Units a day of unmet market demand line `at`, running `process`,
    /// plans to supply.
    ///
    /// The gap is the good's demand gap on `market`, see
    /// [`Market::demand_gap`]. The line takes `firm.line_chase_share` of it,
    /// split evenly with the other live firms that make the good,
    /// [`crate::game::market::MarketGood::makers`] less this one. That is
    /// held to `firm.line_chase_sales` times what the line sells a day, the
    /// good's [`FirmPRow::sold_avg`], or one run's output when that is
    /// more, so a line grows toward the gap only as it sells. A line whose
    /// gap ratio, see [`Self::gap_ratio`], is over `firm.line_ramp_gap_ratio`
    /// may chase `firm.line_ramp_gap_share` of its part of the gap whatever
    /// it sells, so a big gap is filled faster. `factuals` supplies the keys.
    /// No market or no output chases nothing. Returns that.
    pub(crate) fn chase_gap(&self, at: usize, process: &Process, market: Option<&Market>, factuals: &Factuals) -> f64 {
        let config = &factuals.config.firm;
        let Some(split) = self.gap_split(process, market, factuals) else {
            return 0.0;
        };
        let split = config.line_chase_share * split;
        let Some(good) = process.outputs.first().map(|output| output.good) else {
            return 0.0;
        };
        let sold = self.property.get(&good).and_then(|row| row.sold_avg).unwrap_or(0.0);
        let per_run = self.realized_per_run(at, process, market);
        let mut cap = config.line_chase_sales * sold.max(per_run);
        if self.gap_ratio(at, process, market, factuals) > config.line_ramp_gap_ratio {
            cap = cap.max(config.line_ramp_gap_share.clamp(0.0, 1.0) * split);
        }
        split.min(cap)
    }

    /// # Gap Split
    ///
    /// This firm's part of the demand gap for `process`'s first output: the
    /// good's demand gap on `market`, see [`Market::demand_gap`], split evenly
    /// with the other live firms that make it. Returns that, or `None` with no
    /// market or no output.
    fn gap_split(&self, process: &Process, market: Option<&Market>, factuals: &Factuals) -> Option<f64> {
        let market = market?;
        let good = process.outputs.first()?.good;
        let gap = market.demand_gap(good, factuals.config.firm.select_want_weight);
        let others = market.goods.get(&good).map_or(0, |row| row.makers.saturating_sub(1)) as f64;
        Some(gap / (1.0 + others))
    }

    /// # Gap Ratio
    ///
    /// How big line `at`'s part of its good's gap is next to what it makes:
    /// [`Self::gap_split`] over the line's target runs, at least
    /// [`FIRM_MIN_TARGET`], times its output a run, see
    /// [`Self::realized_per_run`]. Returns that, or 0 with no gap.
    pub fn gap_ratio(&self, at: usize, process: &Process, market: Option<&Market>, factuals: &Factuals) -> f64 {
        let Some(split) = self.gap_split(process, market, factuals) else {
            return 0.0;
        };
        let Some(line) = self.get_production_line(at) else {
            return 0.0;
        };
        let runs = line.target.unwrap_or(line.attempted).max(FIRM_MIN_TARGET);
        let output = runs * self.realized_per_run(at, process, market);
        if output > 1e-9 { split / output } else if split > 1e-9 { f64::INFINITY } else { 0.0 }
    }

    /// # Ramp Step
    ///
    /// The fraction of the gap to its aim line `at` closes when it steps up:
    /// `firm.gap_step_fast` when its gap ratio, see [`Self::gap_ratio`], is
    /// over `firm.line_ramp_gap_ratio`, or [`FIRM_GAP_STEP`] otherwise, never
    /// less than that. Returns that fraction.
    pub(crate) fn ramp_step(&self, at: usize, process: &Process, market: Option<&Market>, factuals: &Factuals) -> f64 {
        let config = &factuals.config.firm;
        if self.gap_ratio(at, process, market, factuals) > config.line_ramp_gap_ratio {
            config.gap_step_fast.max(FIRM_GAP_STEP)
        } else {
            FIRM_GAP_STEP
        }
    }

    /// # Sells Through
    ///
    /// Whether this firm sells what `process`'s first output makes.
    ///
    /// True when that good's [`FirmPRow::sold_trend`] is at least
    /// `firm.growth_sell_share` of its [`FirmPRow::made_trend`], and when
    /// either trend is missing or nothing was made. `factuals` supplies the
    /// key. Returns that.
    pub(crate) fn sells_through(&self, process: &Process, factuals: &Factuals) -> bool {
        let Some(output) = process.outputs.first() else {
            return true;
        };
        match self.property.get(&output.good).map(|row| (row.sold_trend, row.made_trend)) {
            Some((Some(sold), Some(made))) if made > 1e-9 => {
                sold + 1e-9 >= factuals.config.firm.growth_sell_share * made
            }
            _ => true,
        }
    }

    /// # Note Unmet
    ///
    /// Moves [`Self::unmet_trend`] toward today's unmet demand.
    ///
    /// Unmet demand is the units of `process`'s first output that buyers
    /// sought on `market` past what was offered, at least 0. It moves the
    /// trend one part in `window`. The first day sets it. A process with no
    /// output, or a good the market has no row for, counts as 0.
    pub(crate) fn note_unmet(&mut self, process: &Process, market: &Market, window: f64) {
        let unmet = process
            .outputs
            .first()
            .and_then(|output| market.goods.get(&output.good))
            .map_or(0.0, |row| (row.sought - row.offered).max(0.0));
        self.unmet_trend = Some(trend_step(self.unmet_trend, unmet, window));
    }

    /// # May Grow
    ///
    /// Whether the first line, at `current` runs of `process`, may add one.
    ///
    /// Three checks, each passed when it has nothing to read:
    ///
    /// - **Steady sales.** The first output's [`FirmPRow::sold_trend`] is at
    ///   least `firm.growth_sell_share` of its [`FirmPRow::made_trend`], so
    ///   the firm has been selling what it makes over the growth window. A
    ///   line growing by the margin push, see [`Self::margin_push`], skips it.
    /// - **Lasting shortage.** When that good is short on `market`,
    ///   [`Self::unmet_trend`] is at least one run's output as its runs
    ///   have been making it, see [`Self::realized_per_run`], so a one-day spike in demand doesn't
    ///   add a run. A good that is not short is held to its sales by
    ///   [`Self::demand_target`] instead.
    /// - **Cash runway.** With `market` and a positive
    ///   `firm.growth_runway_days`, the firm's purse covers that many days
    ///   of [`Self::running_cost`] at `current + 1` runs.
    ///
    /// `factuals` supplies the `firm.*` keys. Returns whether all pass.
    pub(crate) fn may_grow(&self, process: &Process, current: f64, market: Option<&Market>, factuals: &Factuals) -> bool {
        self.may_grow_at(0, process, current, market, factuals)
    }

    /// # May Grow At
    ///
    /// Whether line `at`, at `current` runs of `process`, may add a run.
    ///
    /// The checks of [`Self::may_grow`], read for line `at`: its own
    /// realized runs, see [`Self::realized_per_run`], and for a line after
    /// the first, a lasting shortage of its `unmet` demand as what it chases
    /// of the market gap, see [`Self::chase_gap`], plus what the firm's own
    /// lines spend of its output, see [`Self::own_want`]. The margin push
    /// skips the sales check on the first line only. Returns whether all
    /// pass.
    pub(crate) fn may_grow_at(&self, at: usize, process: &Process, current: f64, market: Option<&Market>, factuals: &Factuals) -> bool {
        let config = &factuals.config.firm;
        let Some(output) = process.outputs.first() else {
            return true;
        };
        // A margin push does not wait on the firm's own sales.
        if let Some(row) = self.property.get(&output.good).filter(|_| at > 0 || !self.strategy.pushed) {
            if let (Some(sold), Some(made)) = (row.sold_trend, row.made_trend) {
                if made > 1e-9 && sold + 1e-9 < config.growth_sell_share * made {
                    return false;
                }
            }
        }
        let Some(market) = market else {
            return true;
        };
        let short = market.goods.get(&output.good).is_some_and(|row| row.short_days > 0);
        if short {
            let unmet = if at == 0 {
                self.unmet_trend
            } else {
                Some(self.chase_gap(at, process, Some(market), factuals) + self.own_want(factuals, at))
            };
            if let Some(unmet) = unmet {
                if unmet + 1e-9 < self.realized_per_run(at, process, Some(market)) {
                    return false;
                }
            }
        }
        let days = if self.strategy.cash_target_days > 0.0 {
            self.strategy.cash_target_days
        } else {
            config.growth_runway_days
        };
        if days <= 0.0 {
            return true;
        }
        firm_purse(self, market, factuals) + 1e-9 >= days * self.running_cost(process, current + 1.0, market, factuals)
    }

    /// # Running Cost
    ///
    /// One day of `runs` runs of `process` at `market` prices, before what
    /// the firm holds.
    ///
    /// Each required input that is not capital costs `runs` times its
    /// amount. A factor costs its amount once `runs` is positive. Capital
    /// costs its wear: `runs` times its amount times its wear a run,
    /// [`crate::game::deal::wear_rate`] of its good's working decay, its
    /// use wear, at least `deal.min_wear`, as deal settling and selection
    /// charge it, so capital that doesn't rot still wears. Time
    /// and optional inputs are left out, and a missing or non-positive
    /// price adds nothing. The owner wage, [`FirmBudget::wage`], is added.
    /// `factuals` supplies the goods. Returns that cost.
    pub(crate) fn running_cost(&self, process: &Process, runs: f64, market: &Market, factuals: &Factuals) -> f64 {
        let mut cost = self.budget.wage.max(0.0);
        for input in &process.inputs {
            if input.is_optional() || input.good == TIME {
                continue;
            }
            let price = market.price(input.good);
            if !(price.is_finite() && price > 0.0) {
                continue;
            }
            let units = match input.input_type {
                InputType::Factor => {
                    if runs > 0.0 { input.amount } else { 0.0 }
                }
                InputType::Capital => {
                    let decay = factuals.get_good(input.good).map_or(0.0, |spec| spec.working_decay());
                    runs * input.amount * crate::game::deal::wear_rate(decay, factuals.config.deal.min_wear)
                }
                _ => runs * input.amount,
            };
            cost += units * price;
        }
        cost
    }

}
