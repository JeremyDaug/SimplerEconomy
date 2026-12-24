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
    line_value,
    market_price,
    optional_keeps_value_by,
    purchase_cost,
};
use crate::game::process::{InputEffect, InputType};
use super::{
    CapitalCost,
    DeathRecord,
    LineEvent,
    LineEventKind,
    LineReason,
    LineStatus,
    STARVE_DAYS,
    StrategyMode,
    buffer_days,
    capital_life_days,
    inputs_obtainable,
    needs_daily_input,
    run_step,
    trend_step,
};
use super::row::{bump, gap_toward, output_price_trend, output_short, recipe_pays};
use rand::RngCore;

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

    /// # Execute Plan
    ///
    /// Works the share goals for the day: [`FirmGoal::Buyback`],
    /// [`FirmGoal::Reissue`] and [`FirmGoal::Acquire`] step the firm's bid or
    /// ask on a share each day it did not trade. The other goals act once
    /// when picked, see [`Self::start_goal`], and move their line in
    /// [`Self::apply_goal_target`]. `market` prices the shares; with none,
    /// nothing is done.
    ///
    /// [`FirmGoal::Buyback`]: crate::game::personality::FirmGoal::Buyback
    /// [`FirmGoal::Reissue`]: crate::game::personality::FirmGoal::Reissue
    /// [`FirmGoal::Acquire`]: crate::game::personality::FirmGoal::Acquire
    pub fn execute_plan(&mut self, factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::FirmGoal;
        let Some(step) = self.plan.active().cloned() else { return; };
        let Some(market) = market else { return; };
        match step {
            FirmGoal::Buyback => {
                // Bid up on our own shares until half (rounded up) are back,
                // or only one remains outstanding.
                let id = crate::game::share::share_id(self.id);
                let outstanding = self.shares_outstanding;
                let total = crate::game::good::SHARES_PER_FIRM;
                let target = (outstanding / 2.0).ceil().max((total * crate::game::config::FIRM_SHARE_MIN_FRACTION).ceil()).min(outstanding);
                let have = self.holding(id);
                if outstanding <= 1.0 || have + 1e-9 >= target { return; }
                // Traded today: hold the bid. Do not chase a price that cleared.
                if market.goods.get(&id).is_some_and(|r| r.volume > 0.0) { return; }
                let price = market.price(id).max(1.0);
                let bid = self.deal.bid_abs.get(&id).copied().unwrap_or(price);
                self.deal.bid_abs.insert(id, bid * 1.1 + 1.0);
            }
            FirmGoal::Reissue => {
                let id = crate::game::share::share_id(self.id);
                if self.holding(id) <= self.plan.aim + 1e-9 { return; }
                // Sold today: hold the ask. Do not undersell a price that cleared.
                if market.goods.get(&id).is_some_and(|r| r.volume > 0.0) { return; }
                let price = market.price(id).max(1.0);
                let ask = self.deal.ask_abs.get(&id).copied().unwrap_or(price);
                self.deal.ask_abs.insert(id, (ask * factuals.config.firm.ask_hold_fraction).max(1.0));
            }
            FirmGoal::Acquire { firm } => {
                // Accumulate shares toward a controlling stake (supermajority >= 7/10).
                let id = crate::game::share::share_id(firm);
                let target_shares = (crate::game::good::SHARES_PER_FIRM * factuals.config.firm.share_control_fraction).ceil();
                if self.holding(id) + 1e-9 >= target_shares { return; }
                let price = market.price(id).max(1.0);
                let bid = self.deal.bid_abs.get(&id).copied().unwrap_or(price);
                self.deal.bid_abs.insert(id, bid * 1.05 + 1.0);
            }
            _ => {}
        }
    }

    /// # Goal Line
    ///
    /// The line a new goal works on. With `best` it is the line whose recipe
    /// has the highest margin at `market` prices, see [`line_value`], so a
    /// growth goal builds on what already succeeds. Without, it is the least
    /// efficient line: the lowest return on cost, see [`Self::line_return`].
    /// Lines whose process `factuals` lacks, or whose measure cannot be
    /// read, are passed over. Returns its index, or 0 when none is read.
    pub(crate) fn goal_line(&self, factuals: &Factuals, market: Option<&Market>, best: bool) -> usize {
        let mut pick: Option<(usize, f64)> = None;
        for (at, line) in self.production_lines().enumerate() {
            let Some(process) = factuals.get_process(line.process) else { continue; };
            let measure = if best {
                line_value(process, market, factuals).margin_percent()
            } else {
                self.line_return(at, factuals, market)
            };
            let Some(margin) = measure else { continue; };
            let better = pick.is_none_or(|(_, kept)| if best { margin > kept + 1e-9 } else { margin + 1e-9 < kept });
            if better {
                pick = Some((at, margin));
            }
        }
        pick.map_or(0, |(at, _)| at)
    }

    /// # Line Take
    ///
    /// What line `at` took in and cost today, as `(revenue, cost)`.
    ///
    /// Revenue is the units of its outputs the firm sold today at `market`
    /// prices (shared evenly by the lines that put out the same good), plus
    /// the value of its output that a later line spent the same day,
    /// [`LineBook::internal`]. Cost is the inputs it bought, `wage_share` of
    /// the day's owner wage, and `firm.unrelated_line_cost` when the line
    /// ties to none of the firm's other lines, see
    /// [`crate::playstate::line_relation`]. A line with no book for the day
    /// bought nothing and used nothing. `factuals` supplies the processes;
    /// a missing process takes in nothing and has no relation cost.
    fn line_take(&self, at: usize, wage_share: f64, factuals: &Factuals, market: Option<&Market>) -> (f64, f64) {
        let process_id = self.production_line_at(at).process;
        let process = factuals.get_process(process_id);
        let managed = process.map_or(0.0, |process| {
            let others: Vec<&Process> = self
                .production_lines()
                .enumerate()
                .filter(|&(other, _)| other != at)
                .filter_map(|(_, line)| factuals.get_process(line.process))
                .collect();
            match crate::playstate::line_relation(process, &others, factuals) {
                Some(_) => 0.0,
                None => factuals.config.firm.unrelated_line_cost,
            }
        });
        let book = self.line_books.get(&process_id).copied().unwrap_or_default();
        let sold: f64 = process.map_or(0.0, |process| self.line_sold_value(factuals, market, process));
        (sold + book.internal, book.bought + wage_share + managed)
    }

    /// # Line Return
    ///
    /// Line `at`'s return on cost: what it takes in for each coin it costs.
    ///
    /// On a day the line bought inputs it is today's revenue over cost, see
    /// [`Self::line_take`], with an even share of the owner wage. Otherwise
    /// it is its recipe's output value over its input cost at `market`
    /// prices, see [`line_value`]. `factuals` supplies the processes.
    /// Returns that, or `None` when neither can be read.
    fn line_return(&self, at: usize, factuals: &Factuals, market: Option<&Market>) -> Option<f64> {
        let process_id = self.get_production_line(at)?.process;
        let bought = self.line_books.get(&process_id).is_some_and(|book| book.bought > 1e-9);
        if bought {
            let wage_share = self.budget.wage / self.production_line_count().max(1) as f64;
            let (revenue, cost) = self.line_take(at, wage_share, factuals, market);
            if cost > 1e-9 {
                return Some(revenue / cost);
            }
        }
        let value = line_value(factuals.get_process(process_id)?, market, factuals);
        (value.cost > 1e-9).then(|| value.output / value.cost)
    }

    /// # Should Close Line
    ///
    /// Whether a drop goal closes line `at` outright instead of trimming it.
    ///
    /// Only a line after the first closes; the first is trimmed, and left to
    /// the firm's own death check. It closes when it is really unprofitable,
    /// a return on cost, see [`Self::line_return`], under
    /// [`DROP_CLOSE_RETURN`], or inconsistent: its idle or losing streak, see
    /// [`Self::line_idle_days`] and [`Self::line_loss_days`], is at least
    /// [`DROP_CLOSE_STREAK`] of `firm.line_drop_days`. `factuals` supplies
    /// the processes and the key, and `market` the prices. Returns that.
    ///
    /// [`DROP_CLOSE_RETURN`]: crate::game::personality::DROP_CLOSE_RETURN
    /// [`DROP_CLOSE_STREAK`]: crate::game::personality::DROP_CLOSE_STREAK
    fn should_close_line(&self, at: usize, factuals: &Factuals, market: Option<&Market>) -> bool {
        use crate::game::personality::{DROP_CLOSE_RETURN, DROP_CLOSE_STREAK};
        if at == 0 || at >= self.production_line_count() {
            return false;
        }
        let poor = self.line_return(at, factuals, market).is_some_and(|ret| ret + 1e-9 < DROP_CLOSE_RETURN);
        let process_id = self.production_line_at(at).process;
        let limit = factuals.config.firm.line_drop_days as f64;
        let streak = self.line_idle_days.get(&process_id).copied().unwrap_or(0)
            .max(self.line_loss_days.get(&process_id).copied().unwrap_or(0)) as f64;
        let inconsistent = limit > 0.0 && streak + 1e-9 >= DROP_CLOSE_STREAK * limit;
        poor || inconsistent
    }

    /// # Remove Line
    ///
    /// Removes line `at` and everything kept for it by index or process.
    ///
    /// `idle_reason` picks the count it adds to, [`Self::lines_dropped_idle`]
    /// or [`Self::lines_dropped_loss`], and the kind it writes to
    /// [`Self::line_log`] with `idle_days` and `loss_days`. Its idle and
    /// loss counts, book and age go. [`Self::yields`] moves down to the new
    /// line indexes, and the batch orders and tallies, see
    /// [`Self::plan_batches`], start over.
    fn remove_line(&mut self, at: usize, idle_reason: bool, idle_days: u32, loss_days: u32) {
        let process_id = self.production_line_at(at).process;
        if idle_reason {
            self.lines_dropped_idle += 1;
        } else {
            self.lines_dropped_loss += 1;
        }
        self.line_log.push(LineEvent {
            turn: 0,
            process: process_id,
            kind: if idle_reason { LineEventKind::DroppedIdle } else { LineEventKind::DroppedLoss },
            relation: None,
            share: 0.0,
            top_share: 0.0,
            pool: 0,
            all_pool: 0,
            all_top_share: 0.0,
            reason: LineReason::Market,
            roi: 0.0,
            profit_weight: 0.0,
            relation_factor: 1.0,
            security_factor: 1.0,
            demand_market: 0.0,
            demand_own: 0.0,
            demand_security: 0.0,
            idle_days,
            loss_days,
        });
        self.line_idle_days.remove(&process_id);
        self.line_loss_days.remove(&process_id);
        self.line_books.remove(&process_id);
        self.line_age.remove(&process_id);
        self.remove_production_line(at);
        // Later lines move down an index, and the orders and tallies go by index.
        self.batch_runs.clear();
        self.batch_tally.clear();
        self.catch_up.clear();
        self.catch_up_order.clear();
        self.chronic.clear();
        self.yields = std::mem::take(&mut self.yields)
            .into_iter()
            .filter(|&(line, _)| line != at)
            .map(|(line, made)| (if line > at { line - 1 } else { line }, made))
            .collect();
    }

    /// # Goal Line At
    ///
    /// The index of the line the active goal moves: the add or drop goal's
    /// line. A sales goal moves the first line whose first output is its
    /// good, from `factuals`. Returns it, or `None` when the goal moves no
    /// line.
    fn goal_line_at(&self, factuals: &Factuals) -> Option<usize> {
        use crate::game::personality::FirmGoal;
        match self.plan.active()? {
            FirmGoal::AddLine { process } | FirmGoal::DropLine { process } => {
                self.production_lines().position(|line| line.process == *process)
            }
            FirmGoal::SalesTarget { good, .. } => self.production_lines().position(|line| {
                factuals.get_process(line.process).is_some_and(|p| p.outputs.first().is_some_and(|o| o.good == *good))
            }),
            _ => None,
        }
    }

    /// # Return On Cost
    ///
    /// Today's sales, [`FirmBudget::sold_value`], over the firm's day cost,
    /// see [`Self::day_cost`], at least 1. Returns that.
    fn return_on_cost(&self) -> f64 {
        self.budget.sold_value / self.day_cost().unwrap_or(1.0).max(1.0)
    }

    /// # Dearest Input
    ///
    /// The required input of `process` with the highest price on `market`.
    /// `factuals` supplies the process. Returns its good, or `None` when it
    /// has none.
    fn dearest_input(process: usize, factuals: &Factuals, market: &Market) -> Option<usize> {
        let process = factuals.get_process(process)?;
        process
            .inputs
            .iter()
            .filter(|input| !input.is_optional())
            .map(|input| (input.good, market.price(input.good)))
            .fold(None, |kept: Option<(usize, f64)>, (good, price)| match kept {
                Some((_, dear)) if dear >= price => kept,
                _ => Some((good, price)),
            })
            .map(|(good, _)| good)
    }

    /// # Goal Progress
    ///
    /// How far the active goal has come and how far it must go, as
    /// `(have, target)`. A save counts its fund against `days` of cost, an
    /// add or drop the distance its line's target has moved from where it
    /// started, a gather its holding, and a sales goal today's sales. Other
    /// goals have no pace. Returns that, or `None`.
    fn goal_progress(&self) -> Option<(f64, f64)> {
        use crate::game::personality::FirmGoal;
        let target_of = |process: usize| {
            self.production_lines().find(|line| line.process == process).map(|line| line.target.unwrap_or(line.attempted))
        };
        match self.plan.active()? {
            FirmGoal::SaveFor { days } => Some((self.plan.fund, days * self.day_cost().unwrap_or(1.0))),
            FirmGoal::AddLine { process } => target_of(*process).map(|target| (target - self.plan.base, self.plan.aim - self.plan.base)),
            FirmGoal::DropLine { process } => target_of(*process).map(|target| (self.plan.base - target, self.plan.base - self.plan.aim)),
            FirmGoal::Gather { good, target } => Some((self.holding(*good), *target)),
            FirmGoal::SalesTarget { good, per_day } => Some((self.property.get(good).map_or(0.0, |row| row.sold), *per_day)),
            _ => None,
        }
    }

    /// # Goal Met
    ///
    /// Whether the active goal is met today. An add is met when its line
    /// completes its aim in runs, a drop when its line's target is at or
    /// under its aim, a save when the fund covers `days` of cost, a price
    /// goal on a day the output sold with its ask at least 95% of the aim, a
    /// sales goal when today's sales reach `per_day`, and reduce-cost when
    /// return on cost, see [`Self::return_on_cost`], is up 5% on where it
    /// started, 15% for the most aggressive. A research goal is met at once,
    /// since it acts when picked. Returns that.
    pub(crate) fn goal_met(&self) -> bool {
        use crate::game::personality::FirmGoal;
        match self.plan.active() {
            Some(FirmGoal::AddLine { process }) => {
                self.production_lines().find(|l| l.process == *process)
                    .is_some_and(|l| l.completed + 1e-9 >= self.plan.aim)
            }
            Some(FirmGoal::DropLine { process }) => {
                self.production_lines().find(|l| l.process == *process)
                    .is_none_or(|l| l.target.unwrap_or(l.attempted) <= self.plan.aim + 1e-9)
            }
            Some(FirmGoal::SaveFor { days }) => self.plan.fund + 1e-9 >= days * self.day_cost().unwrap_or(1.0),
            Some(FirmGoal::PriceTarget { good, .. }) => {
                let sold = self.property.get(good).is_some_and(|row| row.sold > 1e-9);
                sold && self.deal.ask_abs.get(good).is_some_and(|ask| *ask + 1e-9 >= self.plan.aim * crate::game::config::FIRM_ASK_HOLD_FRACTION)
            }
            Some(FirmGoal::SalesTarget { good, per_day }) => {
                self.property.get(good).is_some_and(|r| r.sold + 1e-9 >= *per_day)
            }
            Some(FirmGoal::Buyback) => {
                let id = crate::game::share::share_id(self.id);
                let outstanding = self.shares_outstanding;
                let total = crate::game::good::SHARES_PER_FIRM;
                let target = (outstanding / 2.0).ceil().max((total * crate::game::config::FIRM_SHARE_MIN_FRACTION).ceil()).min(outstanding.max(1.0));
                outstanding <= 1.0 || self.holding(id) + 1e-9 >= target
            }
            Some(FirmGoal::Reissue) => self.holding(crate::game::share::share_id(self.id)) <= self.plan.aim + 1e-9,
            Some(FirmGoal::Acquire { firm }) => {
                let target_shares = (crate::game::good::SHARES_PER_FIRM * crate::game::config::FIRM_SHARE_CONTROL_FRACTION).ceil();
                self.holding(crate::game::share::share_id(*firm)) + 1e-9 >= target_shares
            }
            Some(FirmGoal::Gather { good, target }) => self.holding(*good) + 1e-9 >= *target,
            Some(FirmGoal::Research) => true,
            Some(FirmGoal::ReduceCost { .. }) => {
                let lift = 0.05 + 0.10 * self.personality.aggression.max(0.0);
                self.plan.base > 0.0 && self.return_on_cost() + 1e-9 >= self.plan.base * (1.0 + lift)
            }
            _ => false,
        }
    }

    /// # Start Goal
    ///
    /// Sets the active goal's start and aim, and makes its one market move.
    ///
    /// An add aims its line 25% over its target, up to 50% for the most
    /// aggressive, at least one run more. A drop closes its line outright
    /// when [`Self::should_close_line`] says so; otherwise it aims the line
    /// 25% under, down to 40% for the most passive, never under
    /// `FIRM_MIN_TARGET`. Each is counted in [`FirmPlan::stats`]. Above one run
    /// an aim is whole runs. A price goal aims 5% over its `target`, or 10%
    /// under it for an aggressive firm that made a profit, and sets the ask
    /// there. A sales goal eases the ask on its good 5%, up to 10% for the
    /// most aggressive. Reduce-cost keeps today's return on cost, see
    /// [`Self::return_on_cost`], and cuts the bid on its input 3%, up to 10%.
    /// A reissue aims to keep the treasury less the larger of half of it or
    /// a tenth of all shares. A research goal grows the research budget, see
    /// [`Self::grow_research_budget`]. After this the deal layer moves the asks and
    /// bids; the goal does not override them each day. `market` prices the
    /// moves; with none, they are skipped. `factuals` supplies the processes.
    ///
    /// [`FirmPlan::stats`]: crate::game::personality::FirmPlan::stats
    pub(crate) fn start_goal(&mut self, factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::FirmGoal;
        let Some(step) = self.plan.active().cloned() else { return; };
        let aggressive = self.personality.aggression.max(0.0);
        let passive = (-self.personality.aggression).max(0.0);
        let target_of = |firm: &Self, process: usize| {
            firm.production_lines().find(|line| line.process == process).map(|line| line.target.unwrap_or(line.attempted))
        };
        match step {
            FirmGoal::AddLine { process } => {
                if let Some(target) = target_of(self, process) {
                    let mut aim = (target * (factuals.config.firm.aggressive_aim_base + factuals.config.firm.aggressive_aim_slope * aggressive)).max(target + run_step(target, true));
                    if target >= 1.0 {
                        aim = aim.ceil();
                    }
                    self.plan.base = target;
                    self.plan.aim = aim;
                }
            }
            FirmGoal::DropLine { process } => {
                let at = self.production_lines().position(|line| line.process == process);
                if let Some(at) = at.filter(|&at| self.should_close_line(at, factuals, market)) {
                    // Really unprofitable or inconsistent: close the line.
                    let idle = self.line_idle_days.get(&process).copied().unwrap_or(0);
                    let loss = self.line_loss_days.get(&process).copied().unwrap_or(0);
                    self.held_lines.remove(&process);
                    self.remove_line(at, idle > loss, idle, loss);
                    self.plan.stats.closes += 1;
                } else if let Some(target) = target_of(self, process) {
                    self.plan.stats.trims += 1;
                    let mut aim = target * (factuals.config.firm.passive_aim_base - factuals.config.firm.passive_aim_slope * passive);
                    if target >= 1.0 {
                        aim = aim.floor();
                    }
                    self.plan.base = target;
                    self.plan.aim = aim.max(FIRM_MIN_TARGET).min(target);
                }
            }
            FirmGoal::PriceTarget { good, target } => {
                let mark = if self.personality.aggression > 0.3 && self.made_a_profit() { 0.9 } else { 1.05 };
                self.plan.aim = target * mark;
                if market.is_some() {
                    self.deal.ask_abs.insert(good, self.plan.aim);
                }
            }
            FirmGoal::SalesTarget { good, .. } => {
                if let Some(market) = market {
                    let ask = self.deal.ask_abs.get(&good).copied().unwrap_or(market.price(good));
                    self.deal.ask_abs.insert(good, ask * (1.0 - 0.05 - 0.05 * aggressive));
                }
            }
            FirmGoal::ReduceCost { input, .. } => {
                self.plan.base = self.return_on_cost();
                if let Some(market) = market {
                    let bid = self.deal.bid_abs.get(&input).copied().unwrap_or(market.price(input));
                    self.deal.bid_abs.insert(input, bid * (1.0 - 0.03 - 0.07 * aggressive));
                }
            }
            FirmGoal::Reissue => {
                let treasury = self.holding(crate::game::share::share_id(self.id));
                let total = crate::game::good::SHARES_PER_FIRM;
                let sell = (treasury / 2.0).ceil().max((total * factuals.config.firm.share_min_fraction).ceil()).min(treasury);
                self.plan.aim = (treasury - sell).max(0.0);
            }
            FirmGoal::Research => {
                self.grow_research_budget();
            }
            _ => {}
        }
    }

    /// # Apply Goal Target
    ///
    /// Moves the line the active goal works on toward the goal's aim. This
    /// is the focused driver of growth; growth outside a goal is reserved,
    /// see [`Self::step_toward`].
    ///
    /// `start` holds each line's target from the start of the day. An add
    /// steps its line up from there toward its aim, and a sales goal short
    /// of `per_day` with no more stock than a day's aim on hand steps the
    /// line that makes its good up one run. The day's earlier steps, organic
    /// growth or shrink, can only take the line higher. A goal grows only a
    /// successful line: its recipe pays at `market` prices, see
    /// [`recipe_pays`], and its good is short or it is selling well, see
    /// [`Self::selling_well`]. The purse cap that runs after still holds it
    /// to what the firm can buy. A drop steps its line
    /// down from `start` toward its aim, and the earlier steps can only take
    /// it lower. A step is `PACE_BOOST` times the gap over the goal's days,
    /// see [`crate::game::personality::plan_days`], at least one run step,
    /// whole runs above one run, and never past the aim. `factuals`
    /// supplies the processes.
    fn apply_goal_target(&mut self, start: &[f64], factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::{plan_days, FirmGoal, PACE_BOOST};
        let Some(at) = self.goal_line_at(factuals) else { return; };
        let Some(&from) = start.get(at) else { return; };
        let Some(process) = factuals.get_process(self.production_line_at(at).process) else { return; };
        let (aim, up) = match self.plan.active() {
            Some(FirmGoal::AddLine { .. }) => (self.plan.aim, true),
            Some(FirmGoal::DropLine { .. }) => (self.plan.aim, false),
            Some(FirmGoal::SalesTarget { good, per_day }) => {
                let row = self.property.get(good);
                let sold = row.map_or(0.0, |row| row.sold);
                let held = row.map_or(0.0, |row| row.quantity);
                if sold + 1e-9 >= *per_day || held > *per_day + 1e-9 {
                    return;
                }
                (from + run_step(from, true), true)
            }
            _ => return,
        };
        // A goal grows a successful line only: its recipe pays, and its good
        // is short or its sales keep up with what it makes.
        let short = market.is_some_and(|market| {
            process.outputs.first().and_then(|o| market.goods.get(&o.good)).is_some_and(|row| row.short_days > 0)
        });
        let successful = recipe_pays(process, market, factuals) && (short || self.selling_well(process, factuals));
        if up && (from + 1e-9 >= aim || !successful) {
            return;
        }
        if !up && from <= aim + 1e-9 {
            return;
        }
        let span = plan_days(&self.personality).max(1) as f64;
        let gap = (aim - from).abs();
        let mut size = (gap / span * PACE_BOOST).max(run_step(from, up));
        if from >= 1.0 {
            size = size.ceil();
        }
        let size = size.min(gap);
        let today = self.production_line_at(at).target.unwrap_or(from);
        self.production_line_at_mut(at).target = Some(if up {
            today.max(from + size)
        } else {
            today.min(from - size).max(FIRM_MIN_TARGET)
        });
    }

    /// # Open Settling
    ///
    /// Puts this new firm in its settling phase, see [`Self::settling`].
    ///
    /// Its plan is one save goal of `firm.settle_save_days` of cost, so it
    /// sets coin aside, out of the excess dividend, from its first day. Does
    /// nothing when `firm.settle_max_days` is 0.
    pub fn open_settling(&mut self, factuals: &Factuals) {
        use crate::game::personality::{check_interval, plan_days, FirmGoal};
        let config = &factuals.config.firm;
        if config.settle_max_days == 0 {
            return;
        }
        self.settling = true;
        self.plan.steps = vec![FirmGoal::SaveFor { days: config.settle_save_days }];
        self.plan.current = 0;
        self.plan.fund = 0.0;
        self.plan.elapsed = 0;
        self.plan.held = 0;
        self.plan.check_in = check_interval(plan_days(&self.personality), 0);
    }

    /// # Settled
    ///
    /// Whether this firm has settled in. All must hold: it is at least
    /// `firm.settle_min_days` old; its average margin, see
    /// [`Self::average_margin`], is above 0; every line sells through, see
    /// [`Self::sells_through`], so its sold trend is `firm.growth_sell_share`
    /// of its made trend; its coin, see [`crate::game::pop::firm_purse`],
    /// covers its [`Self::reserve_target`] and its savings fund
    /// ([`FirmPlan::fund`]); and it has had no chronically short input, see
    /// [`Self::calm_days`], for `firm.settle_calm_days`. A day of starving
    /// does not count against it. With no market the coin check passes.
    /// `factuals` supplies the keys. Returns that.
    ///
    /// [`FirmPlan::fund`]: crate::game::personality::FirmPlan::fund
    pub fn settled(&self, market: Option<&Market>, factuals: &Factuals) -> bool {
        let config = &factuals.config.firm;
        if self.age < config.settle_min_days || self.calm_days < config.settle_calm_days {
            return false;
        }
        if !self.average_margin().is_some_and(|margin| margin > 0.0) {
            return false;
        }
        let sells = self
            .production_lines()
            .filter_map(|line| factuals.get_process(line.process))
            .all(|process| self.sells_through(process, factuals));
        if !sells {
            return false;
        }
        market.is_none_or(|market| firm_purse(self, market, factuals) + 1e-9 >= self.reserve_target + self.plan.fund)
    }

    /// # Update Settling
    ///
    /// Ends this firm's settling phase when it is over, see
    /// [`Self::settling`]. It ends when the firm is [`Self::settled`], and at
    /// `firm.settle_max_days` whatever its state, so a firm still losing
    /// then is under the normal rules. Its save goal is left as it is, and
    /// its fund carries into whatever follows. A firm not settling is left
    /// alone. `factuals` supplies the keys.
    pub fn update_settling(&mut self, market: Option<&Market>, factuals: &Factuals) {
        if !self.settling {
            return;
        }
        let max = factuals.config.firm.settle_max_days;
        if max == 0 || self.age >= max || self.settled(market, factuals) {
            self.settling = false;
        }
    }

    /// # Hold Settling Growth
    ///
    /// Takes back today's growth of every line of a settling firm.
    ///
    /// `before` holds each line's process and its target when planning
    /// began. A line now above that goes back to it; shrinking is kept. A
    /// firm not settling is left alone.
    fn hold_settling_growth(&mut self, before: &[(usize, f64)]) {
        if !self.settling {
            return;
        }
        for line in self.production_lines_mut() {
            let Some(&(_, from)) = before.iter().find(|(process, _)| *process == line.process) else {
                continue;
            };
            if line.target.unwrap_or(line.attempted) > from + 1e-9 {
                line.target = Some(from);
            }
        }
    }

    /// # Fund Goal
    ///
    /// Sets coin aside in [`FirmPlan::fund`] for a save goal, and holds the
    /// fund to the coin the firm has.
    ///
    /// The surplus is the firm's coin in `market`'s principal currency
    /// above [`Self::reserve_target`], [`Self::line_fund`] and the fund
    /// itself. A save goal adds [`crate::game::personality::fund_share`] of
    /// it at a pace of its whole target over the goal's days. Any other goal
    /// adds nothing. [`Market::pay_owners`] keeps the fund out of the excess
    /// dividend. With no market the coin is 0.
    ///
    /// [`FirmPlan::fund`]: crate::game::personality::FirmPlan::fund
    pub fn fund_goal(&mut self, market: Option<&Market>) {
        use crate::game::personality::{fund_share, plan_days, FirmGoal};
        let coin = market.and_then(|m| m.principal()).map_or(0.0, |c| self.holding(c));
        if let Some(FirmGoal::SaveFor { days }) = self.plan.active() {
            let target = days * self.day_cost().unwrap_or(1.0);
            let pace = target / plan_days(&self.personality).max(1) as f64;
            let surplus = coin - self.reserve_target - self.line_fund - self.plan.fund;
            self.plan.fund += fund_share(surplus, pace);
        }
        self.plan.fund = self.plan.fund.min(coin).max(0.0);
    }

    /// # Pick Acquire Target
    ///
    /// Selects the best acquisition candidate firm by combining valuation
    /// discount (`blended` fundamental value vs market share price) and
    /// vertical supply fit (upstream supplier / downstream customer overlap),
    /// with deterministic per-(buyer, target) hash tie-breaking so acquirers do
    /// not pile onto the lowest firm id.
    pub fn pick_acquire_target(&self, factuals: &Factuals, market: Option<&Market>) -> Option<usize> {
        let own = crate::game::share::share_id(self.id);
        let target_cap = (crate::game::good::SHARES_PER_FIRM * factuals.config.firm.share_control_fraction).ceil();

        let tie_key = |buyer_id: usize, target_id: usize| -> u64 {
            let mut z = (buyer_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ (target_id as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 30)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };

        if let Some(mkt) = market.filter(|m| !m.target_profiles.is_empty()) {
            let (my_inputs, my_outputs) = crate::game::subfirm::firm_io_goods(self, factuals, &mkt.currencies);
            let mut best: Option<(usize, f64, u64)> = None;
            for (&tid, prof) in &mkt.target_profiles {
                if tid == self.id || !mkt.firms.contains(&tid) {
                    continue;
                }
                if self.holding(prof.share_good) + 1e-9 >= target_cap {
                    continue;
                }
                let price = prof.market_price.max(1e-6);
                let val_discount = ((prof.blended_value - price) / price).clamp(-1.0, 3.0);
                let upstream = prof.outputs.iter().filter(|g| my_inputs.contains(g)).count();
                let downstream = prof.inputs.iter().filter(|g| my_outputs.contains(g)).count();
                let vertical = upstream as f64 * 1.5 + downstream as f64 * 1.0;
                let score = val_discount + vertical;
                let tk = tie_key(self.id, tid);
                let better = match best {
                    None => true,
                    Some((_, best_score, best_tk)) => {
                        score > best_score + 1e-9
                            || ((score - best_score).abs() <= 1e-9 && tk > best_tk)
                    }
                };
                if better {
                    best = Some((tid, score, tk));
                }
            }
            if let Some((tid, _, _)) = best {
                return Some(tid);
            }
        }

        // Fallback when target_profiles are not populated: deterministic hash tie-break.
        factuals
            .each_good()
            .filter(|g| g.is_share() && g.id != crate::game::good::SHARE_BASE && g.id != own)
            .map(|g| g.id)
            .filter(|&g| self.holding(g) + 1e-9 < target_cap)
            .map(|g| g.saturating_sub(crate::game::good::SHARE_BASE))
            .filter(|tid| !market.is_some_and(|m| m.ownership_graph.restricted_firms.contains(tid)))
            .max_by_key(|&tid| tie_key(self.id, tid))
    }

    /// # Review Plan
    ///
    /// Reviews the active goal, picks a new one when it is due, and funds it.
    ///
    /// A goal met five days running finishes, and one still on the plan when
    /// it falls due is abandoned; both are counted in `FirmPlan::stats`. A
    /// goal is due when there is
    /// none, when its days run out, see [`crate::game::personality::plan_days`],
    /// or at a check-in when it is at least half way through and 50% behind
    /// pace on [`Self::goal_progress`], see
    /// [`crate::game::personality::falling_behind`]. A new goal is drawn
    /// from the personality weights leaned by the firm's state, see
    /// [`crate::game::personality::leaned_weights`]; after a finished save,
    /// only add, reduce-cost, buyback or acquire, and the saved fund carries
    /// into that goal. Research is drawn only with a market, a tech left to
    /// aim at, see [`Self::research_targets`], and a profit surplus, and
    /// never while settling or right after a save. Add, price, gather and sales work the line with the
    /// best margin, drop and reduce-cost the worst, see [`Self::goal_line`].
    /// The draw uses `market`'s day rng. Then [`Self::start_goal`] sets it up
    /// and [`Self::fund_goal`] funds it. `factuals` supplies the processes.
    pub fn review_plan(&mut self, factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::{
            check_interval, falling_behind, firm_step_weights, leaned_weights, plan_days, step_kind, FirmGoal,
        };
        self.plan.elapsed = self.plan.elapsed.saturating_add(1);
        if self.goal_met() {
            self.plan.held = self.plan.held.saturating_add(1);
        } else {
            self.plan.held = 0;
        }
        if self.plan.held >= 5 {
            let saved = matches!(self.plan.active(), Some(FirmGoal::SaveFor { .. }));
            if let Some(kind) = self.plan.active().map(step_kind) {
                self.plan.stats.finished[kind as usize] += 1;
            }
            self.plan.steps.clear();
            self.plan.held = 0;
            if saved { self.plan.last_kind = Some(255); }
        }
        let span = plan_days(&self.personality);
        // Check pace on the check-in day only.
        self.plan.check_in = self.plan.check_in.saturating_sub(1);
        let behind = self.plan.check_in == 0
            && self.goal_progress().is_some_and(|(have, target)| falling_behind(target, span, self.plan.elapsed, have));
        if self.plan.check_in == 0 {
            self.plan.check_in = check_interval(span, self.plan.elapsed);
        }
        let due = self.plan.steps.is_empty() || self.plan.elapsed >= span || behind;
        if due {
            // A goal still on the plan when it falls due is abandoned.
            if let Some(kind) = self.plan.active().map(step_kind) {
                self.plan.stats.abandoned[kind as usize] += 1;
            }
            let all_ok = self.production_lines().all(|l| l.target.unwrap_or(0.0) > 0.0);
            let any_weak = self.starve_days > 0;
            let base = firm_step_weights(&self.personality);
            let mut w = leaned_weights(base, all_ok, any_weak, self.plan.last_kind);
            // Research needs a tech left to aim at and a profit to fund it.
            let can_research = self.profit_surplus() > 0.0
                && market.is_some_and(|market| !self.research_targets(factuals, &market.tech).is_empty());
            if !can_research {
                w[10] = 0.0;
            }
            let after_save = self.plan.last_kind == Some(255);
            if after_save && !self.settling {
                // After a save, only expansion: add, reduce-cost, buyback, acquire.
                for (i, weight) in w.iter_mut().enumerate() {
                    if !matches!(i, 1 | 6 | 7 | 9) { *weight = 0.0; }
                }
                self.plan.last_kind = None;
            } else if after_save {
                self.plan.last_kind = None;
            }
            // A settling firm draws only save, drop, price and reduce-cost.
            if self.settling {
                for (i, weight) in w.iter_mut().enumerate() {
                    if !matches!(i, 0 | 2 | 4 | 6) { *weight = 0.0; }
                }
            }
            let total: f64 = w.iter().sum();
            let best = self.goal_line(factuals, market, true);
            let worst = self.goal_line(factuals, market, false);
            let process = self.get_production_line(best).map(|l| l.process).unwrap_or(0);
            let weak = self.get_production_line(worst).map(|l| l.process).unwrap_or(process);
            let good = factuals.get_process(process).and_then(|p| p.outputs.first()).map(|o| o.good).unwrap_or(0);
            let input = market.and_then(|m| Self::dearest_input(weak, factuals, m)).unwrap_or(good);
            let pick = if total <= 0.0 { 0 } else {
                self.plan.picks = self.plan.picks.saturating_add(1);
                let mut roll = if let Some(market) = market {
                    let mut rng = market.day_rng.lock().unwrap();
                    (rng.next_u64() as f64) / (u64::MAX as f64) * total
                } else {
                    0.0
                };
                let mut chosen = 0;
                for (i, weight) in w.iter().enumerate() {
                    roll -= weight;
                    if roll <= 0.0 { chosen = i; break; }
                }
                chosen
            };
            let step = match pick {
                0 => FirmGoal::SaveFor { days: if self.settling { factuals.config.firm.settle_save_days } else { factuals.config.firm.goal_save_days } },
                1 => FirmGoal::AddLine { process },
                2 => FirmGoal::DropLine { process: weak },
                3 => FirmGoal::Gather { good, target: factuals.config.firm.goal_gather_target },
                4 => FirmGoal::PriceTarget { good, target: market.map(|m| m.price(good)).unwrap_or(1.0) },
                5 => {
                    let base = self.property.get(&good).and_then(|r| r.sold_trend).unwrap_or(1.0);
                    let lift = 0.05 + 0.45 * self.personality.aggression.max(0.0);
                    FirmGoal::SalesTarget { good, per_day: (base * (1.0 + lift)).max(1.0) }
                }
                6 => FirmGoal::ReduceCost { process: weak, input },
                7 => FirmGoal::Buyback,
                8 => FirmGoal::Reissue,
                10 => FirmGoal::Research,
                _ => {
                    if let Some(target_firm) = self.pick_acquire_target(factuals, market) {
                        FirmGoal::Acquire { firm: target_firm }
                    } else {
                        FirmGoal::ReduceCost { process: weak, input }
                    }
                },
            };
            self.plan.last_kind = Some(step_kind(&step));
            self.plan.steps = vec![step];
            self.plan.current = 0;
            if !after_save {
                self.plan.fund = 0.0;
            }
            self.plan.elapsed = 0;
            self.plan.aim = 0.0;
            self.plan.base = 0.0;
            self.plan.held = 0;
            self.plan.check_in = check_interval(span, 0);
            self.start_goal(factuals, market);
        }
        self.fund_goal(market);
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
            if let Some(mut runs) = self.capital_runs(process) {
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
                // Optional labor staffs the line. The aim cannot outrun what
                // that labor market offered, or a landowner climbs to its
                // full holdings over ~100 days and bids thousands of labor
                // the pops cannot grow.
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
                open.push(at);
                continue;
            }
            let short = market.is_some_and(|market| {
                process
                    .outputs
                    .first()
                    .and_then(|output| market.goods.get(&output.good))
                    .is_some_and(|row| row.short_days > 0)
            });
            // A profitable firm whose good buyers want more of plans past its
            // sales. Short output sells, so today's runs at market value count.
            // But a falling price or thin unmet means the shortage is gone or
            // already covered. Hold to demand in that case so the line does not
            // keep climbing into buyers that are not there.
            let price_trend = output_price_trend(process, market);
            let per_run = self.realized_per_run(at, process, market);
            // A later line chases what buyers sought of its own good past
            // what was offered or sold, and what the firm's own lines spend
            // of it, not the first line's unmet demand. Its share of that gap
            // is split with the other firms that make the good, and held to
            // what the line sells, see [`Self::chase_gap`].
            let own_want = self.own_want(factuals, at);
            let market_gap = if at > 0 { self.chase_gap(at, process, market, factuals) } else { 0.0 };
            let unmet = if at > 0 { market_gap + own_want } else { self.unmet_trend.unwrap_or(0.0) };
            let thin = unmet + 1e-9 < per_run * factuals.config.firm.thin_demand_ratio;
            let falling = price_trend < -factuals.config.firm.price_trend_fall_threshold;
            // A line that made or sold nothing has no sales or output value
            // to show a profit, so a short good whose recipe clears its
            // inputs at market prices also pulls it.
            let stalled = short && self.line_stalled(at, process);
            let pays = profitable || self.output_paid() || (stalled && recipe_pays(process, market, factuals));
            // A margin push holds a line off its demand cap too, since its
            // own sales are what the push grows past.
            let pushed = at == 0 && self.strategy.pushed;
            let pulled = if pushed { !thin && !falling } else { short && pays && !thin && !falling };
            let demand = if pulled {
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
                    process, made, headroom, config.unsold_stock_days, days, own_want, market_gap,
                    at > 0 && own_want + market_gap > 1e-9,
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
            let sells = self.sells_through(process, factuals) || (short && held <= per_run.max(1.0) + 1e-9);
            // Organic growth on a later line is reserved as on the first: at
            // most one run a day, and only while [`Self::may_grow_at`] passes.
            let now = self.production_line_at(at).target.unwrap_or(self.production_line_at(at).attempted);
            let may_grow = at > 0 && self.may_grow_at(at, process, now, market, factuals);
            let ramp = self.ramp_step(at, process, market, factuals);
            let line = self.production_line_at_mut(at);
            // A firm losing money on a good buyers have enough of gives up a run.
            if !profitable && !short && !pushed && market.is_some() && !rested {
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
                        Some(demand) if stalled => demand.max(target),
                        Some(demand) => demand,
                        None if pulled && sells => target + run_step(target, true),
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
                (Some(target), Some(_)) if stalled => Some(target),
                (Some(target), Some(demand)) => Some(target.min(demand)),
                (None, demand) => demand,
                (target, None) => target,
            };
            // The first line also steps up toward what the lines after it
            // spend of its output, since sales marks alone would not grow it
            // for them.
            if at == 0 && own_want > 1e-9 && per_run > 1e-9 {
                let runs = own_want / per_run;
                if let Some(target) = line.target.filter(|&target| target < runs) {
                    line.target = Some(gap_toward(target, runs, FIRM_GAP_STEP));
                }
            }
            open.push(at);
        }
        self.apply_goal_target(&start, factuals, market);
        self.hold_unfunded_growth(&before, factuals, market);
        self.hold_settling_growth(&before);
        // A line whose good sells below what a run costs, while buyers are
        // not short of it, gives up a run and its firm holds its stock back.
        self.below_cost.clear();
        if let Some(market) = market {
            for &at in &open {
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
                if let Some(b) = intent.bid { self.auction_notes.entry(good).or_default().bid = b; }
                if let Some(a) = intent.reasonable_ask { self.auction_notes.entry(good).or_default().ask = a; }
                self.auction_intent.push(intent);
            }
        }
    }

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
    fn output_cover(&self, process: &Process, factuals: &Factuals, market: Option<&Market>) -> (f64, bool) {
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
    fn plan_daily(&mut self, at: usize, rate: f64, process: &Process, factuals: &Factuals, market: Option<&Market>) {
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
    fn sells_through(&self, process: &Process, factuals: &Factuals) -> bool {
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
    fn note_unmet(&mut self, process: &Process, market: &Market, window: f64) {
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
    fn may_grow(&self, process: &Process, current: f64, market: Option<&Market>, factuals: &Factuals) -> bool {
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
    fn may_grow_at(&self, at: usize, process: &Process, current: f64, market: Option<&Market>, factuals: &Factuals) -> bool {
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
    fn running_cost(&self, process: &Process, runs: f64, market: &Market, factuals: &Factuals) -> f64 {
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

    /// # Expansion Funded
    ///
    /// Whether this firm may grow its line of `process` from `from` to `to`
    /// runs.
    ///
    /// Growth is funded expansion only. Every input the runs spend or keep
    /// must be had, see [`inputs_obtainable`], and the firm's coin above its
    /// [`Self::reserve_target`] must cover `firm.expand_fund_days` days of
    /// the coin the added runs spend, the inputs they use up at market
    /// prices, plus the capital the `to` runs need that it does not hold.
    /// So the reserve is funded before any line grows, whatever moved it: a
    /// ramp, organic growth or a goal. No growth always passes, and so does
    /// growth with no market. `factuals` supplies the keys. Returns that.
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
    pub fn is_depreciated(&self, factuals: &Factuals, good: usize) -> bool {
        let rots = factuals
            .get_good(good)
            .and_then(|spec| capital_life_days(spec.working_decay()))
            .is_some();
        if !rots {
            return false;
        }
        let mut capital = false;
        for line in self.production_lines() {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            if process.outputs.iter().any(|row| row.good == good) {
                return false;
            }
            capital |= process.inputs.iter().any(|input| {
                input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
            });
        }
        capital
    }

    /// # Is Own Capital
    ///
    /// Whether `good` is capital this firm makes for itself.
    ///
    /// `factuals` supplies the processes and goods. That is a good one of
    /// its lines takes as required [`InputType::Capital`], that one of its
    /// lines puts out, and that rots, see [`capital_life_days`]. Returns
    /// that check.
    pub fn is_own_capital(&self, factuals: &Factuals, good: usize) -> bool {
        let rots = factuals
            .get_good(good)
            .and_then(|spec| capital_life_days(spec.working_decay()))
            .is_some();
        let mut makes = false;
        let mut capital = false;
        for line in self.production_lines() {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            makes |= process.outputs.iter().any(|row| row.good == good);
            capital |= process.inputs.iter().any(|input| {
                input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
            });
        }
        rots && makes && capital
    }

    /// # Capital Need
    ///
    /// Units of `good` this firm's lines keep as capital.
    ///
    /// `factuals` supplies the processes. Each line whose process takes
    /// `good` as required [`InputType::Capital`] needs its runs, its target
    /// or what it attempted when it has none, times that amount. A bucket
    /// slot's need is all on its current good, and a member after it needs
    /// only what the members before it in
    /// [`crate::game::process::ProcessInput::draw_order`] do not hold, so the
    /// slot is not counted once for each member. Returns the sum.
    pub fn capital_need(&self, factuals: &Factuals, good: usize) -> f64 {
        self.production_lines()
            .filter_map(|line| {
                let process = factuals.get_process(line.process)?;
                let runs = line.target.unwrap_or(line.attempted);
                let need: f64 = process
                    .inputs
                    .iter()
                    .filter(|input| {
                        input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
                    })
                    .map(|input| self.member_need(input, good, runs * input.amount))
                    .sum();
                Some(need)
            })
            .sum()
    }

    /// # Member Need
    ///
    /// The part of `need` units of the slot `input` that falls on its member
    /// `good`.
    ///
    /// A one-good slot, or the slot's current good, takes all of it. Any
    /// other member takes what is left after the members before it in
    /// [`crate::game::process::ProcessInput::draw_order`] cover it from their
    /// holdings. Returns those units.
    fn member_need(&self, input: &crate::game::process::ProcessInput, good: usize, need: f64) -> f64 {
        if !input.is_bucket() || good == input.good {
            return need;
        }
        let mut left = need;
        for member in input.draw_order() {
            if member == good {
                break;
            }
            left -= self.holding(member).min(left);
        }
        left.max(0.0)
    }

    /// # Note Capital
    ///
    /// Puts `units` of `good` that cost `cost` on [`Self::capital_costs`].
    ///
    /// `factuals` supplies the goods and processes. Only a good
    /// [`Self::is_depreciated`] takes, with a positive cost and units, is
    /// noted. The cost is spread evenly over [`capital_life_days`] of the
    /// good's decay rate.
    pub fn note_capital(&mut self, factuals: &Factuals, good: usize, units: f64, cost: f64) {
        if !(units > 0.0 && cost > 0.0) || !self.is_depreciated(factuals, good) {
            return;
        }
        let Some(days) = factuals.get_good(good).and_then(|spec| capital_life_days(spec.working_decay())) else {
            return;
        };
        self.capital_costs.push(CapitalCost { good, units, per_day: cost / days as f64, days_left: days });
    }

    /// # Book Rot
    ///
    /// Books tonight's rot and the day's depreciation.
    ///
    /// Run after [`Self::decay_goods`]. `market` prices the goods, every
    /// good at 1 without one, and `factuals` supplies the goods and
    /// processes. Each good's [`FirmPRow::lost`] at that price is added to
    /// [`FirmBudget::rot_cost`], except a good [`Self::is_depreciated`]
    /// takes. A good [`Self::is_own_capital`] takes is split on the books:
    /// its [`Self::own_capital`] units lose their share of the night's rot,
    /// up to their units times [`crate::game::good::Good::working_decay`], and that share is
    /// not booked.
    /// The rest of the rot is the stock's and is booked. Then the own units,
    /// at most the row's quantity, are topped up from stock to
    /// [`Self::capital_need`], and the units moved are put on
    /// [`Self::capital_costs`] at that price over [`capital_life_days`].
    /// The first night, the capital the firm holds beyond the units
    /// already noted is put on [`Self::capital_costs`] at that price with
    /// [`Self::note_capital`], so capital it started with is depreciated
    /// too. Then each capital cost adds its `per_day` to
    /// [`FirmBudget::depreciation`] and loses a day, and a cost with no days
    /// left is dropped.
    pub fn book_rot(&mut self, market: Option<&Market>, factuals: &Factuals) {
        let mut goods: Vec<usize> = self.property.keys().copied().collect();
        goods.sort_unstable();
        let mut rot = 0.0;
        for good in goods {
            if self.is_depreciated(factuals, good) {
                continue;
            }
            let price = market_price(market, good);
            let (lost, quantity) = {
                let row = &self.property[&good];
                (row.lost, row.quantity)
            };
            if !self.is_own_capital(factuals, good) {
                rot += lost * price;
                continue;
            }
            let Some(days) = factuals.get_good(good).and_then(|spec| capital_life_days(spec.working_decay())) else {
                rot += lost * price;
                continue;
            };
            let rate = factuals.get_good(good).map_or(0.0, |spec| spec.working_decay());
            let own = self.own_capital.get(&good).copied().unwrap_or(0.0);
            // The own tools' share of tonight's rot is depreciated, not booked.
            let own_lost = lost.min(own * rate);
            rot += (lost - own_lost) * price;
            let kept = (own - own_lost).min(quantity).max(0.0);
            let moved = (self.capital_need(factuals, good).min(quantity) - kept).max(0.0);
            if moved > 0.0 && price > 0.0 {
                let cost = moved * price;
                self.capital_costs.push(CapitalCost { good, units: moved, per_day: cost / days as f64, days_left: days });
            }
            self.own_capital.insert(good, kept + moved);
        }
        debug_assert!(rot.is_finite() && rot >= 0.0);
        self.budget.rot_cost += rot;
        if !self.capital_seeded {
            self.capital_seeded = true;
            let mut held: Vec<(usize, f64)> =
                self.property.iter().map(|(&good, row)| (good, row.quantity)).collect();
            held.sort_by_key(|&(good, _)| good);
            for (good, quantity) in held {
                let noted: f64 =
                    self.capital_costs.iter().filter(|cost| cost.good == good).map(|cost| cost.units).sum();
                let units = quantity - noted;
                self.note_capital(factuals, good, units, units * market_price(market, good));
            }
        }
        let mut depreciation = 0.0;
        for cost in &mut self.capital_costs {
            depreciation += cost.per_day;
            cost.days_left -= 1;
        }
        self.capital_costs.retain(|cost| cost.days_left > 0);
        debug_assert!(depreciation.is_finite() && depreciation >= 0.0);
        self.budget.depreciation += depreciation;
    }

    /// # Day Marks
    ///
    /// How many of this day's three planning marks the first line earned.
    ///
    /// Profitable is a positive [`FirmBudget::output_value`] at least
    /// [`FIRM_MIN_MARGIN`] above [`FirmBudget::input_cost`]. Finished is
    /// [`ProductionLine::completed`] covering the ask past
    /// [`FIRM_FINISH_GRACE`] when that ask is positive. Selling is
    /// [`FirmBudget::sold_value`] covering the higher of the input cost and
    /// [`FIRM_SELL_SHARE`] of the output value. On a day the line runs a
    /// batch larger than its plan, see [`Self::plan_batches`], that bar is
    /// scaled by the plan over the batch, the day's share of it. A day with
    /// neither bar earns no selling mark. A firm with no line earns none. Returns that count,
    /// from 0 to 3.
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

