//! Firm strategy and personality: review, drift, and margin push.
//!
//! Split from mod.rs.

use super::Firm;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::process::Process;
use crate::game::config::{FIRM_GROW_AIM, FIRM_SHRINK_AIM, FIRM_MIN_TARGET};
use crate::game::pop::line_value;
use super::{StrategyMode, StrategyIntent, LineStatus, StrategyLine, run_step, output_price_trend};


/// Pick the strategy mode and aim from the day's signals.
///
/// Falling price with weak sales shrinks. With trends, grow only on
/// selling + lasting unmet + stable price; shrink on weak sales with
/// zero marks or thin demand. Without trends, grow on three marks with
/// lasting unmet; shrink on zero marks or thin demand. Otherwise hold.
fn pick_mode(
    selling: bool, has_trends: bool, lasting: bool, thin: bool,
    price_falling: bool, marks: u8, current: f64,
) -> (StrategyMode, f64) {
    let grow = (current * FIRM_GROW_AIM).max(current + run_step(current, true));
    let shrink = (current * FIRM_SHRINK_AIM).max(FIRM_MIN_TARGET);
    if price_falling && !selling {
        return (StrategyMode::Shrink, shrink);
    }
    if has_trends {
        if selling && lasting && !price_falling {
            return (StrategyMode::Grow, grow);
        }
        if !selling && (marks == 0 || thin) {
            return (StrategyMode::Shrink, shrink);
        }
        return (StrategyMode::Hold, current);
    }
    if marks == 3 && lasting {
        return (StrategyMode::Grow, grow);
    }
    if marks == 0 || thin {
        return (StrategyMode::Shrink, shrink);
    }
    (StrategyMode::Hold, current)
}

impl Firm {
    pub fn drift_personality(&mut self, owners: &[(crate::game::personality::Personality, f64)], inherit_rate: f64) {
        let total: f64 = owners.iter().map(|(_, w)| *w).sum();
        if total <= 0.0 { return; }
        // Non-linear weight: 20% share → 2x, >50% → 10x.
        // Linear below 20%, then scales up.
        let weight = |fraction: f64| -> f64 {
            if fraction > 0.5 { 10.0 }
            else if fraction >= 0.2 { 2.0 + (fraction - 0.2) / 0.3 * 8.0 }
            else { fraction / 0.2 * 2.0 }
        };
        let mut wsum = 0.0;
        let mut avg = crate::game::personality::Personality::default();
        for (p, w) in owners {
            let frac = w / total;
            let wt = weight(frac);
            avg.aggression += p.aggression * wt;
            avg.novelty += p.novelty * wt;
            avg.centralization += p.centralization * wt;
            avg.intervention += p.intervention * wt;
            avg.cooperation += p.cooperation * wt;
            wsum += wt;
        }
        if wsum <= 0.0 { return; }
        avg.aggression /= wsum;
        avg.novelty /= wsum;
        avg.centralization /= wsum;
        avg.intervention /= wsum;
        avg.cooperation /= wsum;
        self.personality = self.personality.inherit(&avg, inherit_rate);
    }

    pub fn review_strategy(
        &mut self, window: u32, cash_target_days: f64, marks: u8, current: f64,
        process: &Process, market: Option<&Market>, factuals: &Factuals,
    ) {
        if self.strategy.review_in > 0 {
            self.strategy.review_in -= 1;
            return;
        }
        let process_id = process.id;
        if self.strategy.lines.is_empty() {
            self.strategy.lines.push(StrategyLine {
                process: process_id,
                target_runs: current,
                status: LineStatus::Active,
            });
        }
        let selling = self.selling_well(process, factuals);
        let has_trends = self.has_sales_trends(process);
        let unmet = self.unmet_trend.unwrap_or(0.0);
        let per_run = self.realized_per_run(0, process, market);
        // Lasting unmet is the only signal that more production can be consumed.
        // Marks and a rising price are not enough: they can be true while the
        // good is already covered, and a Grow that sticks for the review window
        // then overshoots.
        let lasting = unmet + 1e-9 >= per_run;
        let thin = unmet + 1e-9 < per_run * factuals.config.firm.thin_demand_ratio;
        let price_falling = output_price_trend(process, market) < -factuals.config.firm.price_trend_fall_threshold;
        let (mode, aim) = pick_mode(selling, has_trends, lasting, thin, price_falling, marks, current);
        // A big margin with lasting unmet demand grows the line a little even
        // when its own sales trail its output. A falling price does not.
        let push = self.margin_push(process, market, factuals);
        let pushed = push > 0.0 && mode != StrategyMode::Grow && !self.settling;
        let (mode, aim) = if pushed { (StrategyMode::Grow, current * (1.0 + push)) } else { (mode, aim) };
        // A settling firm holds where it is rather than grow.
        let (mode, aim) = if self.settling && mode == StrategyMode::Grow { (StrategyMode::Hold, current) } else { (mode, aim) };
        self.strategy.pushed = pushed;
        self.strategy.reviews += 1;
        self.strategy.pushes += u32::from(pushed);
        self.strategy.mode = mode;
        if let Some(line) = self.strategy.lines.iter_mut().find(|line| line.process == process_id) {
            line.target_runs = aim;
        }
        // Ask for more runway after a shrink, less after a grow.
        self.strategy.cash_target_days = match mode {
            StrategyMode::Shrink => cash_target_days * factuals.config.firm.cash_target_shrink_mult,
            StrategyMode::Grow => cash_target_days * factuals.config.firm.cash_target_grow_mult,
            StrategyMode::Hold => cash_target_days,
        };
        self.strategy.review_in = window.max(1);
    }


    /// # Margin Push
    ///
    /// The share of its target the first line may add at a review on the
    /// strength of its margin and the unmet demand it faces.
    ///
    /// `process` is the first line's recipe and `market` prices it. The push
    /// is 0 with no market, when `firm.margin_push_max` or
    /// `firm.margin_push_weight` is 0, when the recipe's margin, see
    /// [`crate::game::pop::LineValue::margin_percent`], is under
    /// `firm.margin_push_margin`, when the output price is falling, or when
    /// the line is not facing lasting unmet demand: [`Self::unmet_trend`],
    /// whole units sought past whole units offered, must be at least one
    /// run's output, see [`Self::realized_per_run`]. Otherwise it is
    /// `firm.margin_push_weight` for each run's output of that trend, at
    /// most `firm.margin_push_max`. Returns that share.
    pub fn margin_push(&self, process: &Process, market: Option<&Market>, factuals: &Factuals) -> f64 {
        let config = &factuals.config.firm;
        let Some(market) = market else {
            return 0.0;
        };
        if config.margin_push_max <= 0.0 || config.margin_push_weight <= 0.0 {
            return 0.0;
        }
        let Some(margin) = line_value(process, Some(market), factuals).margin_percent() else {
            return 0.0;
        };
        if margin / 100.0 + 1e-9 < config.margin_push_margin || output_price_trend(process, Some(market)) < -factuals.config.firm.price_trend_fall_threshold {
            return 0.0;
        }
        let per_run = self.realized_per_run(0, process, Some(market));
        if per_run <= 1e-9 {
            return 0.0;
        }
        let runs = self.unmet_trend.unwrap_or(0.0) / per_run;
        if runs + 1e-9 < 1.0 {
            return 0.0;
        }
        (config.margin_push_weight * runs).min(config.margin_push_max)
    }

    /// # Has Sales Trends
    ///
    /// Whether the first output has both a sold and a made trend.
    fn has_sales_trends(&self, process: &Process) -> bool {
        let Some(output) = process.outputs.first() else { return false; };
        self.property.get(&output.good).is_some_and(|row| {
            row.sold_trend.is_some() && row.made_trend.is_some()
        })
    }
    /// # Selling Well
    ///
    /// Whether the first output's sold trend covers the sell-share of its made trend.
    pub(crate) fn selling_well(&self, process: &Process, factuals: &Factuals) -> bool {
        let Some(output) = process.outputs.first() else { return true; };
        let Some(row) = self.property.get(&output.good) else { return true; };
        match (row.sold_trend, row.made_trend) {
            (Some(sold), Some(made)) if made > 1e-9 => {
                sold + 1e-9 >= factuals.config.firm.growth_sell_share * made
            }
            _ => true,
        }
    }



}
