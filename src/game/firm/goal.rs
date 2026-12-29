//! Firm goals: selection, execution, settling, and acquire.
//!
//! Split from plan.rs.

use super::Firm;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::process::Process;
use crate::game::config::FIRM_MIN_TARGET;
use crate::game::pop::{firm_purse, line_value};
use super::row::recipe_pays;
use super::{run_step, LineEvent, LineEventKind, LineReason};
use rand::{RngCore, SeedableRng};

impl Firm {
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
    pub(crate) fn line_take(&self, at: usize, wage_share: f64, factuals: &Factuals, market: Option<&Market>) -> (f64, f64) {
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
    pub(crate) fn remove_line(&mut self, at: usize, idle_reason: bool, idle_days: u32, loss_days: u32) {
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
    pub(crate) fn goal_line_at(&self, factuals: &Factuals) -> Option<usize> {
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
    pub(crate) fn apply_goal_target(&mut self, start: &[f64], factuals: &Factuals, market: Option<&Market>) {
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
    pub(crate) fn hold_settling_growth(&mut self, before: &[(usize, f64)]) {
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
                    // Derive a per-firm, per-pick seed so parallel planning produces
                    // identical rolls regardless of worker thread scheduling.
                    let seed = market.day_seed
                        ^ (self.id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                        ^ (self.plan.picks as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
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
}

#[cfg(test)]
mod determinism_tests {
    use super::*;
    use crate::game::good::TIME;
    use crate::game::market::Market;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    fn sample_world() -> (Factuals, Market) {
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "farm", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(2, 5.0, false)),
        );
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.day_seed = 42;
        (factuals, market)
    }

    fn make_firm(id: usize) -> Firm {
        let mut f = Firm::new(id, format!("firm-{id}"));
        f.add_production_line(crate::game::firm::ProductionLine { process: 1, target: Some(1.0), attempted: 0.0, completed: 0.0, inputs: Vec::new() });
        f
    }

    #[test]
    fn goal_pick_is_order_independent_across_firms() {
        let (factuals, market) = sample_world();

        // Order A -> B
        let mut a1 = make_firm(10);
        let mut b1 = make_firm(20);
        a1.review_plan(&factuals, Some(&market));
        b1.review_plan(&factuals, Some(&market));

        // Order B -> A (simulating different worker thread scheduling)
        let mut a2 = make_firm(10);
        let mut b2 = make_firm(20);
        b2.review_plan(&factuals, Some(&market));
        a2.review_plan(&factuals, Some(&market));

        assert_eq!(a1.plan.steps, a2.plan.steps);
        assert_eq!(b1.plan.steps, b2.plan.steps);
    }
}
