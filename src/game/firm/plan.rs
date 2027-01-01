//! Firm planning, goals, and line management.
//!
//! Split from firm.rs.

use super::Firm;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::process::Process;
use crate::game::config::{
    FIRM_FINISH_GRACE,
    FIRM_GAP_STEP,
    FIRM_MIN_MARGIN,
    FIRM_MIN_TARGET,
    FIRM_SELL_SHARE,
};
use crate::game::good::TIME;
use crate::game::pop::{
    affordable_runs,
    can_fund_one,
    firm_purse,
    optional_keeps_value_by,
    purchase_cost,
};
use crate::game::process::{InputEffect, InputType};
use super::{
    DeathRecord,
    LineStatus,
    STARVE_DAYS,
    StrategyMode,
    buffer_days,
    inputs_obtainable,
    run_step,
};
use super::row::{bump, gap_toward, output_price_trend, output_short, recipe_pays};


/// Signals for one line's planning step.
#[allow(dead_code)]
struct LineSignals {
    short: bool,
    thin: bool,
    falling: bool,
    stalled: bool,
    pays: bool,
    pushed: bool,
    pulled: bool,
    per_run: f64,
    own_want: f64,
    market_gap: f64,
}

impl Firm {

    /// # Planning
    ///
    /// Sets the next target on each of this firm's production lines.
    ///
    /// `factuals` supplies the processes and the `firm.*` keys. `market`
    /// prices a run the firm still has to buy. No market cannot buy a
    /// missing input. A dead firm stays dead. A firm with no first line, or
    /// whose first process is missing, is left as it is. A firm that
    /// cannot fund its first line's target, at most one run, becomes dead
    /// and keeps its targets. A target may be a fraction of a run, since a
    /// process scales its inputs and outputs by the iterations it is given.
    ///
    /// The first line plans from the iterations it was asked to run. It
    /// rises by one [`run_step`] when the day was profitable, the run
    /// finished, and the firm sold, and [`Self::may_grow`] lets it. It holds
    /// when one or two of those are true. It falls by one step when none are,
    /// and it stops at [`FIRM_MIN_TARGET`]. A line of capital alone is not
    /// stepped by the marks: it steps toward its own aim below. Profitable
    /// means [`FirmBudget::output_value`] cleared [`FIRM_MIN_MARGIN`] on
    /// [`FirmBudget::input_cost`]. A later line starts from its own target.
    ///
    /// Each line is then held to demand, see [`Self::demand_target`]. A
    /// line with no target takes the demand target. When the line's first
    /// output had more sought than offered on `market` and the firm
    /// [`Self::made_a_profit`], its runs paid at market value, see
    /// [`Self::output_paid`], or one run is worth more than its inputs at
    /// market prices, the line is not held to demand, so it can grow past
    /// its sales; that last only for a line that made or sold none of its
    /// output today, which has no sales or output value to show a profit.
    /// While that output is short, such a line does not step down toward
    /// demand, and the first line does not step down on its marks, so held
    /// stock and days without a run or a sale do not shrink a line buyers
    /// are waiting on. Each of these holds only while the good is short and
    /// ends the first day offers cover the bids. When the firm did not make a profit and that
    /// output was not short, the line first gives up one iteration, down to
    /// [`FIRM_MIN_TARGET`], so a losing firm works back toward breaking
    /// even. A firm competes with subsistence like any other seller, so a
    /// good pops also make for themselves is planned the same way. With a
    /// market, the lines whose process is there are then held to what the
    /// firm can buy inputs for, see [`Self::cap_to_purse`]. Last, when
    /// every such line is under `firm.min_line_target`, the smallest nonzero
    /// plan, the first of them is raised to it, so the firm keeps working
    /// and needs only a plan above 0, however small. When the first line's
    /// output is short on `market` that floor is `firm.found_target`, so a
    /// firm facing demand it is not meeting does not shrink under the size
    /// it started at. The held stock comes off each line's demand spread over
    /// `firm.unsold_stock_days`. A line whose process needs only capital,
    /// such as land rented out, costs nothing more to run, so it skips all
    /// of that and its target is [`Self::capital_runs`], held to the runs
    /// that make `firm.rent_offer_share` of what was sought of its first
    /// output on `market`, at what a run of the line makes, see
    /// [`Self::realized_per_run`], when that share is above 0 and some was
    /// sought.
    ///
    /// Last, [`Self::plan_batches`] turns each line's plan under one run a
    /// day into tomorrow's order. A first line that idled today because of
    /// its batch cycle, see [`Self::is_resting`], earned no marks, so the
    /// marks do not step it, and its plan stays. A day it idles counts
    /// toward no drop, and does not bear on [`can_fund_one`], which reads the
    /// plan and not the order.

    /// # Strategy Aim
    ///
    /// The Active line target for `process`, if Strategy is tracking it.
    fn strategy_aim(&self, process: usize) -> Option<f64> {
        self.strategy.lines.iter().find(|line| {
            line.process == process && line.status == LineStatus::Active
        }).map(|line| line.target_runs)
    }

    /// # Step Toward
    ///
    /// One step from `current` toward `aim`, biased by Strategy mode.
    ///
    /// Hold freezes. Shrink allows a down step even on mixed marks.
    /// Grow steps up only on three marks and when [`Self::may_grow`] passes,
    /// so growth outside a goal stays reserved; a goal's growth is
    /// [`Self::apply_goal_target`]. Returns the new target.
    fn step_toward(
        &self, aim: f64, current: f64, marks: u8, process: &Process,
        market: Option<&Market>, factuals: &Factuals,
    ) -> f64 {
        match self.strategy.mode {
            StrategyMode::Hold => current,
            StrategyMode::Shrink => {
                if current > aim || marks == 0 {
                    self.gap_step(current, aim.min(current), FIRM_GAP_STEP).max(FIRM_MIN_TARGET)
                } else {
                    current
                }
            }
            StrategyMode::Grow => {
                // Do not climb if there is no lasting unmet. A Grow that was
                // set on an earlier review must not keep adding runs after
                // the demand has gone.
                let unmet = self.unmet_trend.unwrap_or(0.0);
                let per_run = self.realized_per_run(0, process, market);
                let has_demand = unmet + 1e-9 >= per_run * factuals.config.firm.thin_demand_ratio;
                if current + 1e-9 < aim && marks == 3 && has_demand && self.may_grow(process, current, market, factuals) {
                    let stepped = self.gap_step(current, aim, self.ramp_step(0, process, market, factuals));
                    self.cap_by_runway(stepped, process, market, factuals)
                } else if marks == 0 || !has_demand {
                    self.gap_step(current, aim.min(current), FIRM_GAP_STEP).max(FIRM_MIN_TARGET)
                } else {
                    current
                }
            }
        }
    }

    /// # Gap Step
    ///
    /// Moves `fraction` of the way from `current` to `aim`, at least one
    /// [`run_step`], and never past `aim`.
    fn gap_step(&self, current: f64, aim: f64, fraction: f64) -> f64 {
        gap_toward(current, aim, fraction)
    }

    /// # Cap By Runway
    ///
    /// Holds `proposed` to the runs the purse can fund for the cash target days.
    ///
    /// No market or a non-positive cash target leaves `proposed` alone.
    fn cap_by_runway(
        &self, proposed: f64, process: &Process, market: Option<&Market>, factuals: &Factuals,
    ) -> f64 {
        let Some(market) = market else { return proposed; };
        let days = if self.strategy.cash_target_days > 0.0 {
            self.strategy.cash_target_days
        } else {
            factuals.config.firm.growth_runway_days
        };
        if days <= 0.0 {
            return proposed;
        }
        let purse = firm_purse(self, market, factuals);
        // Linear search down from proposed until the cost fits. Runs are small.
        let mut runs = proposed;
        while runs > FIRM_MIN_TARGET && purse + 1e-9 < days * self.running_cost(process, runs, market, factuals) {
            runs -= run_step(runs, false);
        }
        runs.max(FIRM_MIN_TARGET)
    }



    /// Step each open line toward its aim or demand.
    ///
    /// Capital lines step toward their holdings. Other lines step toward
    /// demand, or up one run while their good is short and pays. Returns
    /// the indices of lines whose process is present.

    /// Step a capital-only line toward its holdings, held to demand share
    /// and offered optional labor. Falls back on thin or falling price.
    fn step_capital_line(
        &mut self, at: usize, process: &Process,
        market: Option<&Market>, factuals: &Factuals,
    ) {
        let Some(mut runs) = self.capital_runs(process) else { return; };
        let share = factuals.config.firm.rent_offer_share;
        let row = market
            .zip(process.outputs.first())
            .and_then(|(market, output)| market.goods.get(&output.good));
        let sought = row.map_or(0.0, |row| row.sought);
        if share > 0.0 && sought > 0.0 {
            let made = self.realized_per_run(at, process, market);
            if made > 1e-9 {
                runs = runs.min(share * sought / made);
            }
        }
        if let Some(market) = market {
            for input in process.inputs.iter().filter(|input| input.is_optional() && input.amount > 0.0) {
                let offered = market.goods.get(&input.good).map_or(0.0, |row| row.offered);
                runs = runs.min((offered / input.amount) + 1.0);
            }
        }
        let current = self.production_line_at(at).target
            .unwrap_or(self.production_line_at(at).attempted)
            .max(FIRM_MIN_TARGET);
        let falling = row.is_some_and(|row| row.price_trend < -factuals.config.firm.price_trend_fall_threshold);
        let per_run = self.realized_per_run(at, process, market);
        let unmet = (sought - row.map_or(0.0, |row| row.volume)).max(0.0);
        let thin = unmet + 1e-9 < per_run * factuals.config.firm.thin_demand_ratio;
        let next = if falling || thin {
            self.gap_step(current, runs.min(current), FIRM_GAP_STEP).max(FIRM_MIN_TARGET)
        } else {
            let step = if runs > current { self.ramp_step(at, process, market, factuals) } else { FIRM_GAP_STEP };
            self.gap_step(current, runs, step).max(FIRM_MIN_TARGET)
        };
        self.production_line_at_mut(at).target = Some(next);
    }


    /// Gather the day's signals for one line.
    fn line_signals(
        &self, at: usize, process: &Process, market: Option<&Market>,
        factuals: &Factuals, profitable: bool,
    ) -> LineSignals {
        let short = market.is_some_and(|market| {
            process.outputs.first()
                .and_then(|output| market.goods.get(&output.good))
                .is_some_and(|row| row.short_days > 0)
        });
        let price_trend = output_price_trend(process, market);
        let per_run = self.realized_per_run(at, process, market);
        let own_want = self.own_want(factuals, at);
        let market_gap = if at > 0 { self.chase_gap(at, process, market, factuals) } else { 0.0 };
        let unmet = if at > 0 { market_gap + own_want } else { self.unmet_trend.unwrap_or(0.0) };
        let thin = unmet + 1e-9 < per_run * factuals.config.firm.thin_demand_ratio;
        let falling = price_trend < -factuals.config.firm.price_trend_fall_threshold;
        let stalled = short && self.line_stalled(at, process);
        let pays = profitable || self.output_paid() || (stalled && recipe_pays(process, market, factuals));
        let pushed = at == 0 && self.strategy.pushed;
        let pulled = if pushed { !thin && !falling } else { short && pays && !thin && !falling };
        LineSignals { short, thin, falling, stalled, pays, pushed, pulled, per_run, own_want, market_gap }
    }

    fn step_open_lines(
        &mut self, factuals: &Factuals, market: Option<&Market>,
        headroom: f64, profitable: bool,
    ) -> Vec<usize> {
        let mut open = Vec::new();
        for at in 0..self.production_line_count() {
            let Some(process) = factuals.get_process(self.production_line_at(at).process) else {
                continue;
            };
            // A run of capital alone costs nothing, so the aim is the capital
            // runs, held to a share of what buyers sought. It steps toward
            // that aim like any other line. Setting it straight to the
            // holdings made a landowner bid for every optional input, such
            // as craftsman labor, on the same day.
            if self.capital_runs(process).is_some() {
                self.step_capital_line(at, process, market, factuals);
                open.push(at);
                continue;
            }
            let sig = self.line_signals(at, process, market, factuals, profitable);
            let demand = if sig.pulled {
                None
            } else {
                let made = self.realized_per_run(at, process, market);
                let config = &factuals.config.firm;
                let days = buffer_days(
                    process.outputs.first().and_then(|output| factuals.get_good(output.good)).map_or(1.0, |good| good.decay_rate),
                    config.stock_keep_share,
                    config.growth_window_days,
                );
                self.demand_target(
                    process, made, headroom, config.unsold_stock_days, days, sig.own_want, sig.market_gap,
                    at > 0 && sig.own_want + sig.market_gap > 1e-9,
                )
            };
            let rested = self.is_resting(at);
            // A short good with no pile of it in the firm's hands sells what
            // the line makes, even when the trends are too thin to show it.
            let held = process
                .outputs
                .first()
                .and_then(|output| self.property.get(&output.good))
                .map_or(0.0, |row| row.quantity);
            let sells = self.sells_through(process, factuals) || (sig.short && held <= sig.per_run.max(1.0) + 1e-9);
            // Organic growth on a later line is reserved as on the first: at
            // most one run a day, and only while [`Self::may_grow_at`] passes.
            let now = self.production_line_at(at).target.unwrap_or(self.production_line_at(at).attempted);
            let may_grow = at > 0 && self.may_grow_at(at, process, now, market, factuals);
            let ramp = self.ramp_step(at, process, market, factuals);
            let line = self.production_line_at_mut(at);
            // A firm losing money on a good buyers have enough of gives up a run.
            if !profitable && !sig.short && !sig.pushed && market.is_some() && !rested {
                if let Some(target) = line.target {
                    line.target = Some((target - run_step(target, false)).max(FIRM_MIN_TARGET));
                }
            }
            line.target = match (line.target, demand) {
                // A later line has no strategy of its own, so it steps
                // toward its demand, or up one run while pulled.
                (Some(target), demand) if at > 0 => {
                    // A pulled line steps up only while it sells what it
                    // makes, as the first line does in [`Self::may_grow`].
                    // A short good that made or sold nothing does not step
                    // down toward demand: held stock and a day without sales
                    // are not a glut while buyers want more than is offered.
                    let aim = match demand {
                        Some(demand) if sig.stalled => demand.max(target),
                        Some(demand) => demand,
                        None if sig.pulled && sells => target + run_step(target, true),
                        None => target,
                    };
                    let step = if aim > target { ramp } else { FIRM_GAP_STEP };
                    let next = gap_toward(target, aim, step).max(FIRM_MIN_TARGET);
                    let next = match next > target + 1e-9 {
                        true if may_grow => next.min(target.max(now) + run_step(now, true)),
                        true => target,
                        false => next,
                    };
                    Some(next)
                }
                (Some(target), Some(_)) if sig.stalled => Some(target),
                (Some(target), Some(demand)) => Some(target.min(demand)),
                (None, demand) => demand,
                (target, None) => target,
            };
            // The first line also steps up toward what the lines after it
            // spend of its output, since sales marks alone would not grow it
            // for them.
            if at == 0 && sig.own_want > 1e-9 && sig.per_run > 1e-9 {
                let runs = sig.own_want / sig.per_run;
                if let Some(target) = line.target.filter(|&target| target < runs) {
                    line.target = Some(gap_toward(target, runs, FIRM_GAP_STEP));
                }
            }
            open.push(at);
        }
        open
    }


    /// Apply the goal, hold unfunded growth, cut below-cost lines, cap to
    /// the purse, enforce the floor, drop weak lines, and plan batches.
    fn finish_planning(
        &mut self, factuals: &Factuals, market: Option<&Market>,
        open: &mut Vec<usize>, start: &[f64], before: &[(usize, f64)],
    ) {
        self.apply_goal_target(&start, factuals, market);
        self.hold_unfunded_growth(&before, factuals, market);
        self.hold_settling_growth(&before);
        // A line whose good sells below what a run costs, while buyers are
        // not short of it, gives up a run and its firm holds its stock back.
        self.below_cost.clear();
        if let Some(market) = market {
            for &at in open.iter() {
                let Some(process) = factuals.get_process(self.production_line_at(at).process) else {
                    continue;
                };
                let Some(good) = process.outputs.first().map(|output| output.good) else {
                    continue;
                };
                let short = market.goods.get(&good).is_some_and(|row| row.short_days > 0);
                if short || self.capital_runs(process).is_some() || recipe_pays(process, Some(market), factuals) {
                    continue;
                }
                self.below_cost.insert(good);
                if let Some(target) = self.production_line_at(at).target {
                    self.production_line_at_mut(at).target = Some((target - run_step(target, false)).max(FIRM_MIN_TARGET));
                }
            }
        }
        self.margin_cut(&open, factuals);
        if let Some(market) = market {
            // Suppliers are held first, so a later line's own supply is
            // what the purse left them.
            let order = self.line_order(factuals);
            open.sort_by_key(|at| order.iter().position(|line| line == at));
            self.cap_to_purse(factuals, market, &open);
        }
        // A firm whose first good is short keeps its starting size, since a
        // line planned smaller than that gets no marks and cannot grow into
        // the demand it is missing.
        let first_short = open.first().is_some_and(|&at| {
            market.is_some_and(|market| {
                factuals
                    .get_process(self.production_line_at(at).process)
                    .and_then(|process| process.outputs.first())
                    .and_then(|output| market.goods.get(&output.good))
                    .is_some_and(|row| row.short_days > 0)
            })
        });
        let floor = if first_short {
            factuals.config.firm.min_line_target.max(factuals.config.firm.found_target)
        } else {
            factuals.config.firm.min_line_target
        };
        let working = open.iter().any(|&at| {
            self.production_line_at(at)
                .target
                .is_none_or(|target| target + 1e-9 >= floor)
        });
        if let (false, Some(&first)) = (working, open.iter().min()) {
            self.production_line_at_mut(first).target = Some(floor);
        }
        self.drop_weak_lines(factuals, market);
        self.plan_batches(factuals, market);
    }

    /// # Planning
    ///
    /// Sets each production line's target for tomorrow.
    ///
    /// `factuals` supplies the processes and the `firm` config, and `market`
    /// the prices and demand; no market buys nothing. A dead firm, or one
    /// with no first line or a missing first process, plans nothing. A firm
    /// that cannot fund one run of its first line dies. The research budget
    /// is held or shrunk after the profit is noted, see
    /// [`Self::hold_research_budget`], starving days included. The firm's goal is
    /// reviewed and worked first, see [`Self::review_plan`] and
    /// [`Self::execute_plan`]. The first line steps by its strategy and day
    /// marks. Growth outside a goal is
    /// reserved and general, on any line: the first steps up only on three
    /// marks, see [`Self::step_toward`], and a later line steps up at most
    /// one run a day, only while [`Self::may_grow_at`] passes. A capital-only line steps toward
    /// the capital it holds, held to `firm.rent_offer_share` of what buyers
    /// sought. Any other line is held to its demand, see
    /// [`Self::demand_target`], which counts what the firm's later lines
    /// spend of its output; a later line steps toward that demand, or up
    /// one run while its good is short and pays, and a short good's line
    /// that made or sold nothing does not step down. A losing firm whose good
    /// is not short gives up a run on each such line. A line whose recipe
    /// does not clear its inputs at market prices, for a good that is not
    /// short, gives up a run too, and its good goes in [`Self::below_cost`].
    /// With a market, the
    /// lines are held to what the purse buys, suppliers first, see
    /// [`Self::cap_to_purse`]; a line still new, see [`Self::is_new_line`],
    /// is held to the profit surplus instead. When no line is left at
    /// `firm.min_line_target`, the first open line is set to it. Last, idle
    /// or money-losing later lines are dropped, see [`Self::drop_weak_lines`].
    /// The goal is the focused driver: the line it works on moves toward its
    /// aim from where the day started, after the line steps and before the
    /// purse cap, see [`Self::apply_goal_target`], so those steps do not undo
    /// it.
    pub fn planning(&mut self, factuals: &Factuals, market: Option<&Market>) {
        if self.is_dead() {
            return;
        }
        self.write_auction_intent(factuals, market);
        self.age = self.age.saturating_add(1);
        self.calm_days = if self.chronic_inputs().is_empty() {
            self.calm_days.saturating_add(1)
        } else {
            0
        };
        // Economic modules close when idle or losing; a firm with no line and
        // no module left is dead.
        self.review_econ_modules();
        if self.is_dead() {
            return;
        }
        let Some(process_id) = self.first_production_line().map(|line| line.process) else {
            return;
        };
        let Some(process) = factuals.get_process(process_id) else {
            return;
        };
        // A line planning under one run need only fund that fraction of a run.
        let funded = self.production_line_at(0).target.map_or(1.0, |target| target.clamp(FIRM_MIN_TARGET, 1.0));
        if !can_fund_one(self, process, market, factuals, funded) {
            self.starve_days = self.starve_days.saturating_add(1);
            self.hold_research_budget();
            if self.starve_days >= STARVE_DAYS {
                self.dead = true;
                self.death = Some(self.death_record(process, market, factuals));
            }
            return;
        }
        self.starve_days = 0;
        self.update_settling(market, factuals);
        // Each line's target as planning begins, so growth it cannot fund is
        // taken back at the end, see [`Self::hold_unfunded_growth`].
        let before: Vec<(usize, f64)> = self
            .production_lines()
            .map(|line| (line.process, line.target.unwrap_or(line.attempted)))
            .collect();
        if let Some(market) = market {
            self.note_unmet(process, market, factuals.config.firm.growth_window_days);
        }
        for age in self.line_age.values_mut() {
            *age = age.saturating_add(1);
        }
        self.note_base_profit(factuals, market);
        self.hold_research_budget();
        // A batch line between runs earned no marks today, and is held
        // as it is, not stepped down for a day it was meant to idle.
        let resting = self.is_resting(0);
        let marks = self.day_marks();
        let current = match self.production_line_at(0).target {
            Some(n) => {
                debug_assert!(n.is_finite() && n >= 0.0);
                n
            }
            None => self.production_line_at(0).attempted,
        };
        debug_assert!(current.is_finite() && current >= 0.0);
        // Review seeds lines and sets mode/aim from marks so Strategy drives.
        let window = factuals.config.firm.growth_window_days as u32;
        if !resting {
            self.review_strategy(window, factuals.config.firm.growth_runway_days, marks, current, process, market, factuals);
        }
        self.review_plan(factuals, market);
        self.execute_plan(factuals, market);
        // Where each line starts the day, for the goal's step at the end.
        let start: Vec<f64> = self.production_lines().map(|line| line.target.unwrap_or(line.attempted)).collect();
        // A line of capital alone steps toward its own aim below, so the
        // marks do not step it here too.
        let next = if self.capital_runs(process).is_some() || resting {
            current
        } else if let Some(aim) = self.strategy_aim(process_id) {
            self.step_toward(aim, current, marks, process, market, factuals)
        } else if marks == 3 && self.may_grow(process, current, market, factuals) {
            current + run_step(current, true)
        } else if marks == 0 {
            (current - run_step(current, false)).max(FIRM_MIN_TARGET)
        } else {
            current
        };
        // A short first output that made or sold nothing today holds its
        // size: such a day earns no marks, and buyers still want more than
        // is offered.
        let next = if output_short(process, market) && self.line_stalled(0, process) { next.max(current) } else { next };
        self.production_line_at_mut(0).target = Some(next);
        let headroom = factuals.config.firm.demand_headroom;
        let profitable = self.made_a_profit();
        // Lines free to run: their process is there.
        let mut open = self.step_open_lines(factuals, market, headroom, profitable);
        self.finish_planning(factuals, market, &mut open, &start, &before);
    }

    /// # Margin Cut
    ///
    /// Steps down each line whose good has sold under its break-even, at
    /// the firm's own realized prices, for `deal.margin_window_days` days in
    /// a row.
    ///
    /// `open` are the lines free to run. The count is
    /// [`crate::game::deal::DealBook::under_cost_days`], which the market's
    /// deal settling writes. A line at the window gives up one run step, see
    /// [`run_step`], at least `FIRM_MIN_TARGET`, and its count starts over, so
    /// a loss that lasts cuts once a window. A line of capital alone, a line
    /// the below-cost check already stepped down today, and the line an add
    /// or sales goal grows, see [`Self::goal_line_at`], are left for this day.
    /// A drop goal only takes its line lower, so this does not fight it.
    /// `factuals` supplies the processes and the window.
    pub(crate) fn margin_cut(&mut self, open: &[usize], factuals: &Factuals) {
        use crate::game::personality::FirmGoal;
        let window = factuals.config.deal.margin_window_days;
        let growing = match self.plan.active() {
            Some(FirmGoal::AddLine { .. } | FirmGoal::SalesTarget { .. }) => self.goal_line_at(factuals),
            _ => None,
        };
        for &at in open {
            if growing == Some(at) {
                continue;
            }
            let Some(process) = factuals.get_process(self.production_line_at(at).process) else {
                continue;
            };
            let Some(good) = process.outputs.first().map(|output| output.good) else {
                continue;
            };
            if self.capital_runs(process).is_some() || self.below_cost.contains(&good) {
                continue;
            }
            if self.deal.under_cost_days.get(&good).is_none_or(|&days| days < window) {
                continue;
            }
            self.deal.under_cost_days.insert(good, 0);
            if let Some(target) = self.production_line_at(at).target {
                self.production_line_at_mut(at).target = Some((target - run_step(target, false)).max(FIRM_MIN_TARGET));
            }
        }
    }

    /// # Death Record
    ///
    /// Writes down the state a dying firm was in.
    ///
    /// `process` is the first line's process. The purse and the cost of one
    /// run, [`purchase_cost`], are at `market` prices and 0 without a market.
    /// The budget terms are the day's, and `later_bought` sums what
    /// [`Self::line_books`] holds as bought for the lines after the first.
    /// Returns the record.
    fn death_record(&self, process: &Process, market: Option<&Market>, factuals: &Factuals) -> DeathRecord {
        let (purse, need) = market.map_or((0.0, 0.0), |market| {
            (firm_purse(self, market, factuals), purchase_cost(self, process, market, factuals, 1.0))
        });
        let later_bought = self
            .production_lines()
            .skip(1)
            .filter_map(|line| self.line_books.get(&line.process))
            .map(|book| book.bought)
            .sum();
        DeathRecord {
            lines: self.production_line_count(),
            lines_added: self.lines_added,
            purse,
            need,
            sold_value: self.budget.sold_value,
            input_cost: self.budget.input_cost,
            wage: self.budget.wage,
            dividend: self.budget.dividend,
            later_bought,
        }
    }

    /// # Last Supplier
    ///
    /// Whether this firm is the last supplier of `process`'s first output.
    ///
    /// True when `market` lists no other live firm that makes the good,
    /// [`crate::game::market::MarketGood::makers`] at most 1, or when the
    /// good's firm production on `market` came from this firm alone. No
    /// market or no output is not the last supplier. Returns that.
    pub fn last_supplier(&self, process: &Process, market: Option<&Market>) -> bool {
        let Some((row, good)) = market
            .zip(process.outputs.first())
            .and_then(|(market, output)| market.goods.get(&output.good).map(|row| (row, output.good)))
        else {
            return false;
        };
        let own = self.property.get(&good).map_or(0.0, |row| row.produced.max(row.made));
        row.makers <= 1 || row.firm_production <= own + 1e-9
    }

    /// # May Hold
    ///
    /// Whether a later line running `process` that reached its drop count
    /// is held at the least target instead of dropped.
    ///
    /// It is held when `firm.last_supplier_hold_days` is above 0, the firm
    /// is the last supplier of the good, see [`Self::last_supplier`], it has
    /// been held fewer days than that, and the coin it lost while held plus
    /// `lost` today stays within `firm.last_supplier_burn_share` of the
    /// firm's purse at `market` prices. `factuals` supplies the keys.
    /// Returns that.
    fn may_hold(&self, process: &Process, market: Option<&Market>, factuals: &Factuals, lost: f64) -> bool {
        let config = &factuals.config.firm;
        if config.last_supplier_hold_days == 0 || !self.last_supplier(process, market) {
            return false;
        }
        let Some(market) = market else {
            return false;
        };
        let held = self.held_lines.get(&process.id).copied().unwrap_or_default();
        let purse = firm_purse(self, market, factuals);
        held.days < config.last_supplier_hold_days
            && held.burned + lost <= config.last_supplier_burn_share * purse + 1e-9
    }

    /// # Drop Weak Lines
    ///
    /// Removes the lines after the first that stayed idle or lost money too
    /// long.
    ///
    /// `factuals` supplies the processes and `firm.line_drop_days`, and
    /// `market` prices a run, see [`can_fund_one`]. A line after the first
    /// is idle on a day it cannot fund one run, or its target is at most
    /// [`FIRM_MIN_TARGET`] and it earned nothing (see below). It does not pay for itself on a day its
    /// revenue is below its cost. Revenue is the units of its outputs the
    /// firm sold today at `market` prices (shared evenly by the lines that
    /// put out the same good), plus the value of its output that a later
    /// line spent the same day, [`LineBook::internal`]. Goods made and not
    /// sold or used do not count. Cost is the inputs it bought, an equal
    /// share of the day's owner wage ([`FirmBudget::wage`]) over the firm's
    /// lines, and `firm.unrelated_line_cost` when the line ties to none of
    /// the firm's other lines, see [`crate::playstate::line_relation`]. A
    /// line with no book for the day bought nothing and used nothing. Each count, in
    /// [`Self::line_idle_days`] and [`Self::line_loss_days`], rises by one
    /// on a day that condition holds and is cleared on any other. A line
    /// whose idle count, or else whose loss count, reaches
    /// `firm.line_drop_days` is removed with its counts, and
    /// [`Self::yields`] is moved down to the new line indexes, and the batch
    /// orders and tallies, see [`Self::plan_batches`], start over. A day a
    /// line idles between batch runs, see [`Self::is_resting`], leaves its
    /// counts as they were. The reason
    /// is added to [`Self::lines_dropped_idle`] or
    /// [`Self::lines_dropped_loss`]. A missing process is idle. 0 days never
    /// drops a line. A line that reached its count while it could still
    /// fund a run, and that [`Self::may_hold`] keeps as the last supplier
    /// of its good, is set to the least target and kept in
    /// [`Self::held_lines`] instead. A held line has a day added to its
    /// hold, and that day's loss added to its burn, on a resting day too,
    /// and is dropped once [`Self::may_hold`] no longer keeps it. The first
    /// line is left to the firm's own death check.
    fn drop_weak_lines(&mut self, factuals: &Factuals, market: Option<&Market>) {
        let limit = factuals.config.firm.line_drop_days;
        if limit == 0 {
            return;
        }
        let lines = self.production_line_count().max(1) as f64;
        let wage_share = self.budget.wage / lines;
        let mut at = 1;
        while at < self.production_line_count() {
            let process_id = self.production_line_at(at).process;
            let target = self.production_line_at(at).target;
            let completed = self.production_line_at(at).completed;
            if let Some(held) = self.held_lines.get_mut(&process_id) {
                held.quiet_days = if completed > 1e-9 { 0 } else { held.quiet_days + 1 };
            }
            // A day a batch line idles between runs is no idle or losing day:
            // its counts stay as they were. A held line's hold days and burn
            // still count on such a day.
            let resting = self.is_resting(at);
            if resting && !self.held_lines.contains_key(&process_id) {
                at += 1;
                continue;
            }
            let process = factuals.get_process(process_id);
            let at_least = target.is_some_and(|target| target <= FIRM_MIN_TARGET + 1e-9);
            let (revenue, cost) = self.line_take(at, wage_share, factuals, market);
            let loses = revenue + 1e-9 < cost;
            // A line held at the least target is idle only when it earned
            // nothing; one that sells, or feeds a later line, is doing its
            // work at that size.
            let unfunded = process.is_none_or(|process| {
                // A plan under one run need only fund that part of a run.
                let funded = target.map_or(1.0, |target| target.clamp(FIRM_MIN_TARGET, 1.0));
                !can_fund_one(self, process, market, factuals, funded)
            });
            let idle = (at_least && revenue <= 1e-9) || unfunded;
            let (idle_days, loss_days) = if resting {
                (
                    self.line_idle_days.get(&process_id).copied().unwrap_or(0),
                    self.line_loss_days.get(&process_id).copied().unwrap_or(0),
                )
            } else {
                (
                    bump(&mut self.line_idle_days, process_id, idle),
                    bump(&mut self.line_loss_days, process_id, loses),
                )
            };
            let reason = if idle_days >= limit {
                Some(true)
            } else if loss_days >= limit {
                Some(false)
            } else {
                None
            };
            // A held line stays at its drop count on a resting day, so its
            // hold goes on being counted.
            let reason = if resting && reason.is_none() {
                Some(loss_days >= idle_days)
            } else {
                reason
            };
            let Some(idle_reason) = reason else {
                self.held_lines.remove(&process_id);
                at += 1;
                continue;
            };
            // The last supplier of a good steps down to the least target and
            // holds, while the firm can fund it, for a limited time and coin.
            // A held line the firm can no longer fund is dropped on any day.
            let lost = (cost - revenue).max(0.0);
            if !unfunded && process.is_some_and(|process| self.may_hold(process, market, factuals, lost)) {
                let held = self.held_lines.entry(process_id).or_default();
                held.days += 1;
                held.burned += lost;
                if !resting {
                    self.production_line_at_mut(at).target = Some(FIRM_MIN_TARGET);
                }
                at += 1;
                continue;
            }
            self.held_lines.remove(&process_id);
            self.remove_line(at, idle_reason, idle_days, loss_days);
        }
    }

    /// # Run Target
    ///
    /// The iterations line `at` is ordered to run today.
    ///
    /// A line that batches has its day's order in [`Self::batch_runs`],
    /// which is 0 on a day it idles. Any other line has its
    /// [`ProductionLine::target`]. Shopping, reserving and
    /// [`Self::produce`] read this, so they agree on the day. Returns that
    /// order, or `None` for a line with no target and no batch.
    pub fn run_target(&self, at: usize) -> Option<f64> {
        self.batch_runs.get(&at).copied().or(self.production_line_at(at).target)
    }

    /// # Is Resting
    ///
    /// Whether line `at` idles today because its batch cycle is between
    /// runs. Returns that, true only for an order of 0 in
    /// [`Self::batch_runs`].
    pub fn is_resting(&self, at: usize) -> bool {
        self.batch_runs.get(&at).is_some_and(|runs| *runs <= 0.0)
    }

    /// # Plan Batches
    ///
    /// Turns each line's plan under one run a day into tomorrow's order.
    ///
    /// Inputs are bought in whole units, so a plan of a fraction of a run is
    /// run in batches. `factuals` supplies the processes and the `firm.*`
    /// keys. For each open line whose target is above 0 and under 1, and that
    /// is not a line of capital alone, with `firm.batch_days` above 0, and
    /// that needs no required input that rots in a day, see
    /// [`needs_daily_input`]:
    ///
    /// 1. The target adds to the line's tally in [`Self::batch_tally`],
    ///    which holds at most 2.
    /// 2. The span is [`buffer_days`] of the first output's rot at
    ///    `firm.stock_keep_share`, at most `firm.batch_days` and at least
    ///    1 day. The batch is the tally that covers `target * span`
    ///    days of runs, at most 1 run, so a good that keeps runs one whole
    ///    run once the tally reaches it, and a good that rots runs a part of
    ///    a run every `span` days.
    /// 3. The line runs when the tally reaches the batch and the firm's
    ///    stock of the first output is no more than `span` days of
    ///    [`FirmPRow::sold_avg`]. A firm with no sales record has no cover to
    ///    judge and runs when the tally reaches the batch. A first output
    ///    that is short on `market`, [`crate::game::market::MarketGood::short_days`] above 0,
    ///    skips the cover test, so the line keeps running and bidding for
    ///    its inputs while buyers want more than is offered. Its order is
    ///    the whole runs in the tally from 1 up, otherwise the tally, and
    ///    that comes off the tally.
    /// 4. Otherwise the order is 0 and the line idles today.
    ///
    /// A line at 1 or more, with no target, or with batching off has no
    /// order, and its tally is cleared.
    ///
    /// A line that needs an input that rots in a day, such as labor, cannot
    /// be stocked for a batch, so a daily line, one with a target above 0 and
    /// under 1 that is not a line of capital alone, runs its fractional
    /// target every day on what it can get. Two rules keep that steady:
    ///
    /// 1. The same stock cover test as step 3 holds it. When the firm's stock
    ///    of the first output is over `span` days of its sales, and the output
    ///    is not short, the day's order is 0 and the line idles, with nothing
    ///    carried.
    /// 2. Otherwise the part of today's order it did not finish, the
    ///    iterations `attempted` less `completed`, rolls into its backlog in
    ///    [`Self::catch_up`], which keeps up to `firm.backlog_days` days of its
    ///    target. Tomorrow's order is the target plus up to
    ///    `firm.catch_up_days` days of the target out of the backlog. A run
    ///    missed on a day the input could not be bought is made up when it
    ///    can, as a batch tally carries a rate. A backlog at its cap marks the
    ///    line chronically short, see [`Self::chronic`].
    ///
    /// A daily line with nothing carried and cover has no entry in
    /// [`Self::batch_runs`] and runs its target.
    /// Writes [`Self::batch_runs`].
    /// # Write Controlled Auction Intent
    ///
    /// Writes auction bids only for auctioned goods required as inputs by this
    /// controlled firm's active production lines (never autonomous share buys).
    pub(crate) fn write_controlled_auction_intent(&mut self, factuals: &Factuals, market: Option<&Market>) {
        self.auction_intent.clear();
        let Some(market) = market else { return; };
        let Some(principal) = market.principal() else { return; };
        let mut needed: Vec<usize> = Vec::new();
        for line in self.production_lines() {
            let Some(proc) = factuals.get_process(line.process) else { continue; };
            for inp in &proc.inputs {
                if !inp.is_optional()
                    && factuals.is_auctioned(inp.good)
                    && !needed.contains(&inp.good)
                {
                    needed.push(inp.good);
                }
            }
        }
        if needed.is_empty() {
            return;
        }
        let tick = factuals.config.market.price_tick;
        let horizon = factuals.config.market.auction_horizon * self.time_preference;
        let coin = self.holding(principal);
        for good in needed {
            let price = market.price(good).max(tick);
            let note = self.auction_notes.get(&good);
            let daily = crate::game::auction::daily_for(market, factuals, good, note.map(|n| n.daily).unwrap_or(0.0), horizon);
            let last_bid = note.map(|n| n.bid).unwrap_or(0.0);
            let last_ask = note.map(|n| n.ask).unwrap_or(0.0);
            let held = self.holding(good);
            let can_pay = coin + 1e-9 >= price;
            if let Some(intent) = crate::game::auction::intent_for(
                crate::game::actor::Actor::Firm(self.id), good, price, daily, horizon, held, coin, can_pay, last_bid, last_ask, tick, false,
            ) {
                if let Some(b) = intent.bid { self.auction_notes.entry(good).or_default().bid = b; }
                if let Some(a) = intent.reasonable_ask { self.auction_notes.entry(good).or_default().ask = a; }
                self.auction_intent.push(intent);
            }
        }
    }

    fn write_auction_intent(&mut self, factuals: &Factuals, market: Option<&Market>) {
        let Some(market) = market else { self.auction_intent.clear(); return; };
        let principal = market.principal();
        let goods: Vec<usize> = factuals.each_good()
            .filter(|g| g.is_auctioned() || g.is_share())
            .filter(|g| g.id != crate::game::good::SHARE_BASE)
            .map(|g| g.id)
            .collect();
        if goods.is_empty() { self.auction_intent.clear(); return; }
        let tick = factuals.config.market.price_tick;
        let horizon = factuals.config.market.auction_horizon * self.time_preference;
        let coin = principal.map(|c| self.holding(c)).unwrap_or(0.0);
        let holdings: Vec<(usize, f64)> = goods.iter().map(|&g| (g, self.holding(g))).collect();
        let prices: Vec<(usize, f64)> = goods.iter().map(|&g| (g, market.price(g))).collect();
        let target = factuals.config.market.auction_horizon * self.time_preference;
        let selling = crate::game::auction::sell_target(&holdings, &prices, target);
        self.auction_intent.clear();
        for good in goods {
            let price = market.price(good).max(tick);
            let note = self.auction_notes.get(&good);
            let daily = crate::game::auction::daily_for(market, factuals, good, note.map(|n| n.daily).unwrap_or(0.0), horizon);
            let last_bid = note.map(|n| n.bid).unwrap_or(0.0);
            let last_ask = note.map(|n| n.ask).unwrap_or(0.0);
            let held = self.holding(good);
            let can_pay = principal.map(|c| self.holding(c) + 1e-9 >= price).unwrap_or(false);
            if let Some(intent) = crate::game::auction::intent_for(
                crate::game::actor::Actor::Firm(self.id), good, price, daily, horizon, held, coin, can_pay, last_bid, last_ask, tick, selling == Some(good),
            ) {
                let mut intent = intent;
                if !self.is_controlled() && crate::game::auction::share_trading::is_share_trading_open(market, factuals, None, Some(self), good) {
                    intent = crate::game::auction::share_trading::adjust_intent(
                        intent, factuals, price, daily, horizon, held, coin, self.get_reserve_target().max(0.0), selling == Some(good),
                    );
                }
                if let Some(b) = intent.bid { self.auction_notes.entry(good).or_default().bid = b; }
                if let Some(a) = intent.reasonable_ask { self.auction_notes.entry(good).or_default().ask = a; }
                self.auction_intent.push(intent);
            }
        }
    }

    pub fn expansion_funded(&self, process: &Process, from: f64, to: f64, market: Option<&Market>, factuals: &Factuals) -> bool {
        if to <= from + 1e-9 {
            return true;
        }
        let Some(market) = market else {
            return true;
        };
        if !inputs_obtainable(process, to, Some(self), market, None, factuals) {
            return false;
        }
        let days = factuals.config.firm.expand_fund_days;
        if days <= 0.0 {
            return true;
        }
        // The coin the added runs spend a day: what they use up, and a
        // factor on a line's first run. Wear on held capital is a cost but
        // no coin out today; the capital they still lack is bought below.
        let added: f64 = process
            .inputs
            .iter()
            .filter(|input| !input.is_optional() && input.good != TIME)
            .map(|input| {
                let units = match input.input_type {
                    InputType::Destroyed | InputType::Consumed => (to - from) * input.amount,
                    InputType::Factor if from <= 0.0 => input.amount,
                    _ => 0.0,
                };
                units * market.price(input.good).max(0.0)
            })
            .sum();
        let capital: f64 = process
            .inputs
            .iter()
            .filter(|input| !input.is_optional() && input.good != TIME && matches!(input.input_type, InputType::Capital))
            .map(|input| {
                let held = input.units_by(|good| self.holding(good));
                (to * input.amount - held).max(0.0) * market.price(input.good).max(0.0)
            })
            .sum();
        let spare = firm_purse(self, market, factuals) - self.reserve_target;
        spare + 1e-9 >= days * added + capital
    }

    /// # Hold Unfunded Growth
    ///
    /// Takes back today's growth of any line that is not funded, see
    /// [`Self::expansion_funded`].
    ///
    /// `before` holds each line's process and its target when planning
    /// began. A line now above that keeps its growth when it is funded, else
    /// one run step of it when that much is, else none. A line not in
    /// `before` is left as it is. `factuals` supplies the processes.
    fn hold_unfunded_growth(&mut self, before: &[(usize, f64)], factuals: &Factuals, market: Option<&Market>) {
        for at in 0..self.production_line_count() {
            let process_id = self.production_line_at(at).process;
            let Some(&(_, from)) = before.iter().find(|(process, _)| *process == process_id) else {
                continue;
            };
            let to = self.production_line_at(at).target.unwrap_or(self.production_line_at(at).attempted);
            if to <= from + 1e-9 {
                continue;
            }
            let Some(process) = factuals.get_process(process_id) else {
                continue;
            };
            if self.expansion_funded(process, from, to, market, factuals) {
                continue;
            }
            let step = from + run_step(from, true);
            let held = if step < to - 1e-9 && self.expansion_funded(process, from, step, market, factuals) { step } else { from };
            self.production_line_at_mut(at).target = Some(held);
        }
    }

    /// # Realized Per Run
    ///
    /// Units of its first output one run of line `at`, running `process`,
    /// is planned to make.
    ///
    /// The line's entry in [`Self::yields`], what its runs have made, when
    /// it has one. Otherwise [`Self::planned_per_run`], what a run with
    /// the line's listed optional inputs makes. Returns that.
    pub(crate) fn realized_per_run(&self, at: usize, process: &Process, market: Option<&Market>) -> f64 {
        match self.yields.get(&at) {
            Some(&made) => made,
            None => self.planned_per_run(at, process, market),
        }
    }

    /// # Planned Per Run
    ///
    /// Units of its first output one run of line `at`, running `process`,
    /// makes with the optional inputs the line lists.
    ///
    /// Each optional slot of `process` the line lists that keeps its value at
    /// `market` prices, see [`optional_keeps_value_by`], adds its
    /// [`InputEffect::Output`] share to the recipe's amount, as a run that
    /// gets them all would. The share is scaled by the efficiency of the
    /// slot's lead member among the members the firm holds, as a run
    /// scales it, see [`crate::game::process::ProcessInput::lead_by`]. A
    /// listed bucket draws every member held, listed or not. With none
    /// held it is the slot's current good. A fixed output takes no share.
    /// The firm may not buy them all, so it can make less than this, but
    /// not more. Returns that, or 1 for a process with no output.
    pub(crate) fn planned_per_run(&self, at: usize, process: &Process, market: Option<&Market>) -> f64 {
        let Some(output) = process.outputs.first() else {
            return 1.0;
        };
        if output.fixed {
            return output.amount;
        }
        let mut mult = 1.0;
        let listed = &self.production_line_at(at).inputs;
        for input in process.listed_optionals(listed) {
            // The lead member among the members the firm holds, as the run draws it.
            let member = input.lead_by(|good| self.holding(good));
            if !optional_keeps_value_by(process, input, member, market) {
                continue;
            }
            for effect in input.optional_effects().into_iter().flatten() {
                if let InputEffect::Output(share) = effect {
                    mult += share * input.effect_scale(member);
                }
            }
        }
        output.amount * mult
    }

    /// # Capital Runs
    ///
    /// Runs of `process` the capital this firm holds covers, when that
    /// capital is all the process needs.
    ///
    /// Every required input must be [`InputType::Capital`], and there must
    /// be at least one. Each gives the units [`Self::holding`] over its
    /// amount. Returns the fewest of those, or `None` when the process needs
    /// anything else.
    pub fn capital_runs(&self, process: &Process) -> Option<f64> {
        let mut runs: Option<f64> = None;
        for input in process.inputs.iter().filter(|input| !input.is_optional()) {
            if !matches!(input.input_type, InputType::Capital) || input.amount <= 0.0 {
                return None;
            }
            let covered = input.units_by(|good| self.holding(good)) / input.amount;
            runs = Some(runs.map_or(covered, |least: f64| least.min(covered)));
        }
        runs
    }

    /// # Cap To Purse
    ///
    /// Holds the lines at `open` to the runs this firm can buy inputs for.
    ///
    /// The firm plans its lines together from one budget, and coin given to
    /// one line is not left for another. The budget is the firm's purse at
    /// `market` prices, less `firm.wage_reserve_days` days of its last owner
    /// wage ([`FirmBudget::wage`]) from `factuals`. The first line is held
    /// first, and the [`purchase_cost`] of its runs comes off the budget
    /// before any other line is taken. The other lines that are not new, see
    /// [`Self::is_new_line`], follow in the order of `open`, each taking its
    /// cost off the budget for the next. A line with a target keeps the most
    /// runs of it, up to that target, whose inputs its share can buy, see
    /// [`affordable_runs`]. A line with no target or a missing process is
    /// left as it is.
    ///
    /// The new lines come last, in the order of `open`, and are held to the
    /// profit surplus, see [`Self::profit_surplus`]. Their pool is the least
    /// of that surplus and what the budget has left above
    /// [`Self::reserve_target`], at least 0, plus [`Self::line_fund`] up to
    /// what the budget has left. Each new line takes its
    /// [`purchase_cost`] off that pool and off the budget, so together they
    /// spend no more than the pool, and nothing they take is left for the
    /// lines that came first. A firm that grows only while it can still pay
    /// for its inputs and its wage does not plan itself into a day it cannot
    /// buy for.
    pub(crate) fn cap_to_purse(&mut self, factuals: &Factuals, market: &Market, open: &[usize]) {
        let reserve = factuals.config.firm.wage_reserve_days * self.budget.wage;
        let ramp = factuals.config.firm.line_ramp_days;
        let mut budget = firm_purse(self, market, factuals) - reserve;
        self.purse_cut = 0.0;
        // The first line is held first, from the whole budget, and its cost
        // comes off before any later line, so a later line never starves it.
        let mut first_done = false;
        if open.contains(&0) {
            let line = &self.production_line_at(0);
            if let (Some(target), Some(process)) = (line.target, factuals.get_process(line.process)) {
                let runs = affordable_runs(self, process, market, factuals, budget, target);
                self.purse_cut += (target - runs).max(0.0);
                budget -= purchase_cost(self, process, market, factuals, runs);
                self.production_line_at_mut(0).target = Some(runs);
                first_done = true;
            }
        }
        let is_new = |firm: &Self, at: usize| at != 0 && firm.is_new_line(firm.production_line_at(at).process, ramp);
        for &at in open {
            if (at == 0 && first_done) || is_new(self, at) {
                continue;
            }
            let Some(target) = self.production_line_at(at).target else {
                continue;
            };
            let Some(process) = factuals.get_process(self.production_line_at(at).process) else {
                continue;
            };
            let runs = affordable_runs(self, process, market, factuals, budget, target);
            self.purse_cut += (target - runs).max(0.0);
            budget -= purchase_cost(self, process, market, factuals, runs);
            self.production_line_at_mut(at).target = Some(runs);
        }
        // New lines draw on the profit surplus, above the reserve, and on
        // what an owner paid in for them.
        let mut pool = self.profit_surplus().min((budget - self.reserve_target).max(0.0))
            + self.line_fund.min(budget.max(0.0));
        for &at in open {
            if !is_new(self, at) {
                continue;
            }
            let Some(target) = self.production_line_at(at).target else {
                continue;
            };
            let Some(process) = factuals.get_process(self.production_line_at(at).process) else {
                continue;
            };
            let runs = affordable_runs(self, process, market, factuals, pool.min(budget), target);
            self.purse_cut += (target - runs).max(0.0);
            let cost = purchase_cost(self, process, market, factuals, runs);
            budget -= cost;
            pool = (pool - cost).max(0.0);
            self.production_line_at_mut(at).target = Some(runs);
        }
    }

    /// # Demand Target
    ///
    /// Iterations of `process` that would cover recent sales.
    ///
    /// The process's first output is the good it is planned for. Its
    /// [`FirmPRow::sold_avg`] is raised by `headroom` so the line can grow
    /// into new demand. The buffer is `buffer_days` of that average. The
    /// stock of that good the firm still holds past the buffer, spread over
    /// `stock_days` days, comes off, so unsold stock is sold down before
    /// more is made, and a stock under the buffer adds its gap the same
    /// way. `own_want` units a day that the firm's later lines spend, see
    /// [`Self::own_want`], and `market_gap` units a day of demand buyers
    /// showed past what sold, are added. What is left, at least 0, is divided
    /// by `made`, the units of that output a run makes, see
    /// [`Self::realized_per_run`]. A good with no sales record counts as
    /// sold 0 and its held stock when `unsold` is true (the caller sets it for
    /// a later line with own use or a market gap to plan for), so a new line
    /// can plan for them before it has sold anything.
    /// Returns `None` when the process has no output or the good has no
    /// sales record yet, and 0 when a run makes nothing.
    fn demand_target(
        &self, process: &Process, made: f64, headroom: f64, stock_days: f64, buffer_days: f64,
        own_want: f64, market_gap: f64, unsold: bool,
    ) -> Option<f64> {
        let output = process.outputs.first()?;
        let row = self.property.get(&output.good);
        let (sold, held) = match (row.and_then(|row| row.sold_avg), row) {
            (Some(sold), Some(row)) => (sold, row.quantity),
            _ if unsold => (0.0, row.map_or(0.0, |row| row.quantity)),
            _ => return None,
        };
        let extra = held - sold * buffer_days;
        let want = (sold * (1.0 + headroom) + own_want + market_gap - extra / stock_days).max(0.0);
        if made <= 1e-9 {
            return Some(0.0);
        }
        Some(want / made)
    }

    /// # Made A Profit
    ///
    /// Whether today's sales paid for today's inputs, rot, depreciation, and
    /// the owner wage.
    ///
    /// [`FirmBudget::sold_value`] less [`FirmBudget::input_cost`],
    /// [`FirmBudget::rot_cost`], [`FirmBudget::depreciation`] and
    /// [`FirmBudget::wage`] is above 0. Returns that.
    pub(crate) fn made_a_profit(&self) -> bool {
        let budget = &self.budget;
        budget.sold_value - budget.input_cost - budget.rot_cost - budget.depreciation - budget.wage
            > 1e-9
    }

    /// # Output Paid
    ///
    /// Whether today's runs, at market value, paid for today's inputs, rot,
    /// depreciation, and the owner wage.
    ///
    /// Like [`Self::made_a_profit`], with [`FirmBudget::output_value`] in
    /// place of [`FirmBudget::sold_value`]. A run's output sells on a later
    /// market day, so a firm that just stepped up sells yesterday's smaller
    /// output against today's larger cost, and its sales alone would read as
    /// a loss. Returns that check.
    pub(crate) fn output_paid(&self) -> bool {
        let budget = &self.budget;
        budget.output_value - budget.input_cost - budget.rot_cost - budget.depreciation - budget.wage
            > 1e-9
    }

    /// # Is Depreciated
    ///
    /// Whether this firm spreads the cost of `good` over its life instead
    /// of booking its rot.
    ///
    /// `factuals` supplies the processes and goods. That is a good one of
    /// its lines takes as required [`InputType::Capital`], that none of its
    /// lines puts out, and that rots, see [`capital_life_days`]. Capital the
    /// firm makes itself is split from its stock on the books instead, see
    /// [`Self::is_own_capital`]. Returns that check.
    fn day_marks(&self) -> u8 {
        let Some(line) = self.first_production_line() else {
            return 0;
        };
        let mut marks = 0;
        let cost = self.budget.input_cost;
        let output = self.budget.output_value;
        if output > 0.0 && output + 1e-9 >= cost * (1.0 + FIRM_MIN_MARGIN) {
            marks += 1;
        }
        if line.attempted > 0.0
            && line.completed + 1e-9 >= line.attempted * (1.0 - FIRM_FINISH_GRACE)
        {
            marks += 1;
        }
        // A batch's cost falls on its run day, and its sales over the days
        // to the next, so the bar is the day's share of the batch.
        let share = match (self.batch_runs.get(&0), line.target) {
            (Some(&runs), Some(target)) if runs > target + 1e-9 => target / runs,
            _ => 1.0,
        };
        let bar = cost.max(output * FIRM_SELL_SHARE) * share;
        if bar > 1e-9 && self.budget.sold_value + 1e-9 >= bar {
            marks += 1;
        }
        marks
    }
}

