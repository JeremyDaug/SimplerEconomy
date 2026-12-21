//! Debt, interest, budget limits, the ruler's dividend, crises and defaults.

use std::collections::HashMap;

use super::{LawAction, LawChange, Nation};
use super::constants::{
    BASE_INTEREST_RATE, BUDGETARY_AUTHORITY_HIT, BUDGETARY_LEGITIMACY_HIT,
    BUDGETARY_RATE_CAP_MULT, CRISIS_RATE_RELAX, CRISIS_RATE_STEP_UP, DEBT_BRAKE_FREE_RATIO,
    DEBT_BRAKE_SLOPE, EPS_LOOSE, EXCESS_BUFFER_SPEND_SHARE, FULL_DEFAULT_AUTHORITY_HIT,
    FULL_DEFAULT_LEGITIMACY_HIT, FULL_DEFAULT_RATE_CAP_MULT, GRACE_MULT_BASE, MIN_CASH_BUFFER,
    POST_COLLAPSE_AUTHORITY, POST_COLLAPSE_LEGITIMACY, REGIME_FLIP_DEADZONE,
    REGIME_FLIP_FALLBACK, REVENUE_EMA_DAYS, REVENUE_EMA_IDLE_DECAY,
    RULER_DIVIDEND_DECENTRALIZED_BONUS, RULER_DIVIDEND_MAX_SHARE, RULER_DIVIDEND_MIN_SHARE,
};

impl Nation {
    /// # Print Debt
    ///
    /// Adds `amount` coin to the treasury and records it as debt.
    /// Used when a PublicProvision or loss coverage is short and
    /// `allow_debt` is set. Returns the coin minted.
    pub fn print_debt(&mut self, coin: usize, amount: f64) -> f64 {
        if amount > 0.0 && amount.is_finite() {
            self.receive(coin, amount);
            self.debt += amount;
            amount
        } else {
            0.0
        }
    }

    /// Updates the 20-day rolling revenue EMA from today's collected tax.
    pub fn update_revenue_ema(&mut self, collected: f64) {
        let c = collected.max(0.0);
        if c > 0.0 {
            if self.revenue_ema <= 0.0 {
                self.revenue_ema = c;
            } else {
                self.revenue_ema += (c - self.revenue_ema) / REVENUE_EMA_DAYS;
            }
        } else if self.revenue_ema > 0.0 {
            self.revenue_ema *= REVENUE_EMA_IDLE_DECAY;
        }
    }

    /// Maximum sustainable debt from rolling revenue and personality.
    pub fn debt_cap(&self) -> f64 {
        self.revenue_ema.max(1.0) * self.personality.gov_debt_cap_days()
    }

    /// Recomputes `debt_brake` in `0.0..=1.0` from `debt / debt_cap`.
    /// Full spending (`1.0`) up to 50% of cap, smoothly throttling to `0.0` at 100%.
    pub fn update_debt_brake(&mut self) {
        let cap = self.debt_cap();
        let ratio = if cap > 0.0 { (self.debt / cap).max(0.0) } else { 0.0 };
        self.debt_brake = if ratio <= DEBT_BRAKE_FREE_RATIO {
            1.0
        } else {
            (1.0 - (ratio - DEBT_BRAKE_FREE_RATIO) * DEBT_BRAKE_SLOPE).clamp(0.0, 1.0)
        };
    }

    /// Prints debt up to `amount`, strictly bounded so `self.debt <= self.debt_cap()`.
    pub fn print_debt_capped(&mut self, coin: usize, amount: f64) -> f64 {
        if amount <= 0.0 || !amount.is_finite() {
            return 0.0;
        }
        let room = (self.debt_cap() - self.debt).max(0.0);
        let take = amount.min(room);
        if take > 0.0 {
            self.print_debt(coin, take)
        } else {
            0.0
        }
    }

    /// Pays down outstanding debt using treasury coin above `reserve_floor`.
    ///
    /// Returns the coin removed from circulation (caller must book it as a
    /// ledger sink on `day.coins[coin].destroyed`).
    pub fn service_debt(&mut self, coin: usize, reserve_floor: f64) -> f64 {
        if self.debt <= 0.0 {
            return 0.0;
        }
        let have = self.holding(coin);
        let avail = (have - reserve_floor.max(0.0)).max(0.0);
        let repay = self.debt.min(avail);
        if repay <= 0.0 {
            return 0.0;
        }
        let paid = self.pay_out(coin, repay);
        if paid > 0.0 {
            self.debt = (self.debt - paid).max(0.0);
            self.last_day.debt_paid += paid;
        }
        paid
    }

    /// Daily spending envelope `(total_budget, military_budget, subsidy_budget)`
    /// derived from rolling revenue, excess treasury above the target cash
    /// buffer, personality shares, and `debt_brake`.
    ///
    /// During Full Default (`debt_crisis && interest_crisis`), all secondary
    /// expenses (military, subsidies, ruler dividends, and future institutional
    /// transfers) collapse to `0.0` while the government attempts to salvage
    /// solvency.
    pub fn budget_envelope(&self, coin: usize) -> (f64, f64, f64) {
        if self.in_full_default() {
            // TODO(future): when institutional transfers/stipends are funded
            // from the national budget, collapse those here as well.
            return (0.0, 0.0, 0.0);
        }
        let buffer_target = self.revenue_ema * self.personality.gov_buffer_days();
        let excess = (self.holding(coin) - buffer_target).max(0.0);
        let base = self.revenue_ema + excess * EXCESS_BUFFER_SPEND_SHARE;
        let total = (base * self.debt_brake).max(0.0);
        let military = total * self.personality.gov_military_share();
        let subsidy = total * self.personality.gov_subsidy_share();
        (total, military, subsidy)
    }

    /// Multiple of the cash buffer the treasury keeps reserved before the
    /// ruler dividend skims surplus. Kept at or above the GoodwillDisbursement
    /// thresholds (1.15x / 1.6x buffer) so daily dividends do not starve it.
    pub const RULER_DIVIDEND_RESERVE_MULT: f64 = 1.6;

    /// Pays a remainder dividend to the ruler pop out of treasury surplus
    /// above RULER_DIVIDEND_RESERVE_MULT times the target cash buffer once
    /// debt is cleared.
    pub fn pay_ruler_dividend(
        &mut self,
        coin: usize,
        pops: &mut HashMap<usize, crate::game::pop::Pop>,
    ) -> f64 {
        if self.debt > EPS_LOOSE || self.in_full_default() {
            return 0.0;
        }
        let Some(ruler_id) = self.ruler else { return 0.0; };
        let Some(pop) = pops.get_mut(&ruler_id) else { return 0.0; };
        // Reserve the disbursement headroom: only skim surplus above
        // RULER_DIVIDEND_RESERVE_MULT * buffer_target, so the treasury can
        // stay above the GoodwillDisbursement threshold between law reviews.
        let buffer_target = (self.revenue_ema * self.personality.gov_buffer_days()).max(MIN_CASH_BUFFER);
        let surplus = (self.holding(coin) - buffer_target * Self::RULER_DIVIDEND_RESERVE_MULT).max(0.0);
        if surplus <= EPS_LOOSE {
            return 0.0;
        }
        let decen = (1.0 - self.personality.centralization.clamp(-1.0, 1.0)) * 0.5;
        let share = (self.ruler_share.clamp(0.0, 1.0) + RULER_DIVIDEND_DECENTRALIZED_BONUS * decen).clamp(RULER_DIVIDEND_MIN_SHARE, RULER_DIVIDEND_MAX_SHARE);
        let paid = self.pay_out(coin, surplus * share);
        if paid > 0.0 {
            pop.receive_payment(coin, paid);
            self.last_day.ruler_dividend += paid;
        }
        paid
    }

    /// # Accrue Interest
    ///
    /// Adds one day's interest to the debt. Rate is 5% per 50 days.
    pub fn accrue_interest(&mut self) {
        if self.debt > 0.0 {
            self.debt += self.debt * self.interest_rate;
        }
    }

    /// Base number of consecutive days a nation has in Full Default to salvage
    /// its finances before completing total default and regime collapse.
    pub const DEFAULT_GRACE_BASE_DAYS: f64 = 30.0;

    /// True when either crisis flag (`debt_crisis` or `interest_crisis`) is active.
    pub fn in_budgetary_crisis(&self) -> bool {
        self.debt_crisis || self.interest_crisis
    }

    /// True when both crisis flags (`debt_crisis` and `interest_crisis`) are active
    /// (Full Default / last-chance solvency window).
    pub fn in_full_default(&self) -> bool {
        self.debt_crisis && self.interest_crisis
    }

    /// # Check Crises
    ///
    /// Sets the two crisis flags.
    ///
    /// `gdp` is a rough daily product measure (sum of traded value or
    /// similar). `tax_revenue` is coin collected today.
    /// Debt > GDP → `debt_crisis`. Interest due > tax_revenue → `interest_crisis`.
    /// Either flag triggers a Budgetary Crisis; both true triggers Full Default.
    pub fn check_crises(&mut self, gdp: f64, tax_revenue: f64) {
        let interest_due = self.debt * self.interest_rate;
        self.debt_crisis = self.debt > gdp.max(0.0);
        self.interest_crisis = interest_due > tax_revenue.max(0.0);
    }

    /// # Apply Crises
    ///
    /// Applies daily fiscal and political pressure from [`Self::check_crises`].
    ///
    /// - One flag (Budgetary Crisis): interest rate steps up, legitimacy and
    ///   authority take a small push down.
    /// - Both flags (Full Default): sharper legitimacy/authority pressure and
    ///   elevated borrowing rate during the last-chance salvage window; actual
    ///   debt cancellation and regime collapse happen in [`Self::complete_default`]
    ///   if the nation fails to exit Full Default within [`Self::default_grace_days`].
    pub fn apply_crises(&mut self) {
        let base = BASE_INTEREST_RATE;
        if self.in_full_default() {
            // Full Default salvage window: severe daily political & credit pressure.
            self.interest_rate = (self.interest_rate * CRISIS_RATE_STEP_UP).min(base * FULL_DEFAULT_RATE_CAP_MULT);
            self.legitimacy_push -= FULL_DEFAULT_LEGITIMACY_HIT;
            self.authority_push -= FULL_DEFAULT_AUTHORITY_HIT;
        } else if self.in_budgetary_crisis() {
            // Budgetary crisis (single flag). Rate steps up to at most 2x base,
            // small mood hit. Only Full Default reaches 4x base.
            self.interest_rate = (self.interest_rate * CRISIS_RATE_STEP_UP).min(base * BUDGETARY_RATE_CAP_MULT);
            self.legitimacy_push -= BUDGETARY_LEGITIMACY_HIT;
            self.authority_push -= BUDGETARY_AUTHORITY_HIT;
        } else {
            // Outside crisis, borrowing cost relaxes back toward the base rate.
            self.interest_rate = (self.interest_rate * CRISIS_RATE_RELAX).max(base);
        }
    }

    /// Days the nation gets in Full Default to salvage its position before
    /// completing total default.
    ///
    /// Base is [`Self::DEFAULT_GRACE_BASE_DAYS`] (30 days), scaled from `0.5x`
    /// to `1.5x` (15..=45 days) by `legitimacy`, `authority`, and `avg_mood`
    /// (popularity proxy).
    ///
    /// Future hooks:
    /// - TODO(future): scale by unlocked financial/administrative technologies
    ///   (e.g. central banking, sovereign bond markets).
    /// - TODO(future): scale by creditor relations and sovereign credit reputation.
    /// - TODO(future): scale by support from joined `self.institutions`.
    pub fn default_grace_days(&self, avg_mood: f64) -> u64 {
        let leg = self.legitimacy.clamp(0.0, 1.0);
        let auth = self.authority.clamp(0.0, 1.0);
        let mood = avg_mood.clamp(0.0, 1.0);
        let composite = (leg + auth + mood) / 3.0;
        let mult = GRACE_MULT_BASE + composite; // GRACE_MULT_BASE..=1.5
        (Self::DEFAULT_GRACE_BASE_DAYS * mult).round().max(1.0) as u64
    }

    /// Advances the Full Default countdown by one day.
    ///
    /// Resets `full_default_days` to `0` immediately if the nation exits Full
    /// Default. When `full_default_days` reaches [`Self::default_grace_days`],
    /// completes the default via [`Self::complete_default`] and returns `true`.
    pub fn step_default_countdown(&mut self, day: u64, avg_mood: f64) -> bool {
        if !self.in_full_default() {
            self.full_default_days = 0;
            return false;
        }
        self.full_default_days = self.full_default_days.saturating_add(1);
        if self.full_default_days >= self.default_grace_days(avg_mood) {
            self.complete_default(day);
            return true;
        }
        false
    }

    /// Completes a total sovereign default:
    /// 1. Closes all non-revenue / expense laws (`PublicProvision`, `Ban`,
    ///    `Charter`, `MonopolyCharter`), clears active decrees, and zeros
    ///    military target size and enforcement pressure while keeping revenue
    ///    taxes intact so the post-default state can rebuild revenue.
    /// 2. Cancels all outstanding debts immediately and resets crisis flags.
    /// 3. Records the default in [`Self::law_history`].
    /// 4. Triggers radical government upheaval via [`Self::on_regime_collapse`].
    pub fn complete_default(&mut self, day: u64) {
        self.ensure_module_stats();
        let mut closed_spending = 0usize;
        for idx in (0..self.modules.len()).rev() {
            if !Self::is_revenue_tax(&self.modules[idx]) {
                self.remove_module(idx);
                closed_spending += 1;
            }
        }
        self.active_decrees.clear();
        self.military.target_size = 0.0;
        self.enforcement_pressure = 0.0;

        let cancelled_debt = self.debt;
        self.debt = 0.0;
        self.interest_rate = BASE_INTEREST_RATE;
        self.debt_crisis = false;
        self.interest_crisis = false;
        self.debt_brake = 1.0;
        self.full_default_days = 0;
        self.default_count = self.default_count.saturating_add(1);

        self.law_history.push(LawChange {
            day,
            action: LawAction::Defaulted,
            summary: format!(
                "Total default #{}: cancelled {:.1} debt, closed {} spending law(s)",
                self.default_count, cancelled_debt, closed_spending
            ),
            authority_cost: 0.0,
            reason: "full default grace period expired; regime collapse".to_string(),
        });

        self.on_regime_collapse(day);
    }

    /// Radical government upheaval hook triggered by [`Self::complete_default`].
    ///
    /// Flips the government's personality axes toward a reactionary/revolutionary
    /// stance and resets legitimacy and authority to fragile post-collapse levels.
    ///
    /// Future hooks:
    /// - TODO(future): Depose / replace `self.ruler` pop or transition the
    ///   regime type (e.g. republic, junta, oligarchy, revolutionary council).
    /// - TODO(future): Trigger civil unrest / rebellion events and pop mood shocks.
    /// - TODO(future): Apply creditor / market trust shock (borrowing lockout or
    ///   risk premium on future sovereign debt).
    /// - TODO(future): Split or detach joined `self.institutions` and revoke charters.
    fn on_regime_collapse(&mut self, _day: u64) {
        let flip = |v: f64| -> f64 {
            if v.abs() < REGIME_FLIP_DEADZONE {
                if v >= 0.0 { -REGIME_FLIP_FALLBACK } else { REGIME_FLIP_FALLBACK }
            } else {
                (-v).clamp(-1.0, 1.0)
            }
        };
        self.personality.aggression = flip(self.personality.aggression);
        self.personality.novelty = flip(self.personality.novelty);
        self.personality.centralization = flip(self.personality.centralization);
        self.personality.intervention = flip(self.personality.intervention);

        self.legitimacy = POST_COLLAPSE_LEGITIMACY;
        self.authority = POST_COLLAPSE_AUTHORITY;
        self.legitimacy_push = 0.0;
        self.authority_push = 0.0;
    }
}
