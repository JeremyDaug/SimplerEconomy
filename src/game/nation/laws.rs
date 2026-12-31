//! Laws and decrees: authority costs, lockouts, decree handling, and the
//! nation's list of law modules with their daily statistics.

use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::module::Module;

use super::helpers::*;
use super::{ActiveDecree, DecreeKind, LawAction, ModuleStats, Nation};
use super::constants::{
    EPS, EPS_TIGHT, GOODWILL_BUDGET_SHARE, GOODWILL_DAYS, GOODWILL_LEGITIMACY_DELTA,
    GOODWILL_LEGITIMACY_PUSH, GOODWILL_SENTIMENT_DELTA, LOCKOUT_CYCLES, MIN_CASH_BUFFER,
    MIN_COMPLIANCE, MIN_REVIEW_RECESS_DAYS, REFORM_DAYS, REFORM_LEGITIMACY_DELTA,
    SPECIAL_TAX_DAYS, SPECIAL_TAX_LEGITIMACY_DELTA,
};

impl Nation {
    /// Authority cost to enact a brand-new law module.
    pub const IMPLEMENT_LAW_AUTHORITY_COST: f64 = 0.12;

    /// Authority cost to repeal an existing law module (cheaper than enacting).
    pub const REPEAL_LAW_AUTHORITY_COST: f64 = 0.06;

    /// Authority cost to tweak an existing law module's rate.
    pub const MODIFY_LAW_AUTHORITY_COST: f64 = 0.02;

    /// Authority cost to issue an instant/temporary [`DecreeKind`].
    pub const DECREE_AUTHORITY_COST: f64 = 0.08;

    /// Returns the day until which `key` is locked out from being re-enacted or
    /// repealed, if any.
    pub fn law_lockout_until(&self, key: &str) -> Option<u64> {
        self.law_lockouts.get(key).copied()
    }

    /// True if the law identified by `key` is currently within its soft lockout window.
    pub fn is_law_locked_out(&self, key: &str, day: u64) -> bool {
        self.law_lockouts.get(key).is_some_and(|&until| day < until)
    }

    pub(super) fn set_law_lockout(&mut self, key: String, day: u64) {
        let span = (LOCKOUT_CYCLES as f64 * self.law_review_cooldown() as f64).round() as u64;
        self.law_lockouts.insert(key, day.saturating_add(span));
    }

    /// True if the decree identified by `key` is currently within its anti-spam lockout.
    pub fn is_decree_locked_out(&self, key: &str, day: u64) -> bool {
        self.decree_lockouts.get(key).is_some_and(|&until| day < until)
    }

    /// True if a decree with `key` is currently active.
    pub fn has_active_decree(&self, key: &str) -> bool {
        self.active_decrees.iter().any(|d| d.kind.lockout_key() == key && d.days_remaining > 0)
    }

    /// True while [`DecreeKind::BureaucracyReform`] is active.
    pub fn has_bureaucracy_reform(&self) -> bool {
        self.has_active_decree("BureaucracyReform")
    }

    /// True while [`DecreeKind::MilitaryReform`] is active.
    pub fn has_military_reform(&self) -> bool {
        self.has_active_decree("MilitaryReform")
    }

    /// Issues a temporary or instant [`DecreeKind`], setting a shorter post-enactment
    /// review recess (half normal cooldown, minimum 10 days) and a 3-cycle per-decree
    /// anti-spam lockout. Returns `false` if the decree is already active or locked out.
    ///
    /// Callers that have the tech tree should check
    /// [`DecreeKind::feature_key`] with
    /// [`crate::game::techtree::TechTree::is_feature_open`] first.
    pub fn enact_decree(
        &mut self,
        day: u64,
        kind: DecreeKind,
        reason: String,
        households: f64,
    ) -> bool {
        let key = kind.lockout_key();
        if self.has_active_decree(key) || self.is_decree_locked_out(key, day) {
            return false;
        }
        let duration = match kind {
            DecreeKind::SpecialTax { .. } => SPECIAL_TAX_DAYS,
            DecreeKind::GoodwillDisbursement => GOODWILL_DAYS,
            DecreeKind::BureaucracyReform => REFORM_DAYS,
            DecreeKind::MilitaryReform => REFORM_DAYS,
        };
        let leg_delta = match kind {
            DecreeKind::SpecialTax { .. } => SPECIAL_TAX_LEGITIMACY_DELTA,
            DecreeKind::GoodwillDisbursement => GOODWILL_LEGITIMACY_DELTA,
            DecreeKind::BureaucracyReform | DecreeKind::MilitaryReform => REFORM_LEGITIMACY_DELTA,
        };
        let cooldown = self.law_review_cooldown();
        self.next_law_review_day = day.saturating_add((cooldown / 2).max(MIN_REVIEW_RECESS_DAYS));
        self.decree_lockouts.insert(key.to_string(), day.saturating_add(cooldown.saturating_mul(LOCKOUT_CYCLES)));
        self.active_decrees.push(ActiveDecree {
            kind,
            enacted_day: day,
            days_remaining: duration,
        });
        self.apply_law_change(day, LawAction::Decreed, kind.label(), reason, leg_delta, households);
        true
    }

    /// Ticks active temporary decrees once per day:
    /// - Collects daily coin-conserving [`DecreeKind::SpecialTax`] surcharges from pops.
    /// - Executes one-shot coin-conserving [`DecreeKind::GoodwillDisbursement`] payouts
    ///   (12% of surplus above `buffer_target`) and pop mood bumps.
    /// - Decrements `days_remaining` and drops expired decrees.
    ///
    /// Returns `(special_tax_collected, goodwill_disbursed)`.
    pub fn tick_decrees(
        &mut self,
        pops: &mut HashMap<usize, crate::game::pop::Pop>,
        coin: usize,
    ) -> (f64, f64) {
        if self.active_decrees.is_empty() {
            return (0.0, 0.0);
        }
        let mut special_tax_collected = 0.0;
        let mut goodwill_disbursed = 0.0;
        let mut pop_ids: Vec<usize> = pops.keys().copied().collect();
        pop_ids.sort_unstable();
        let compliance = self.legitimacy.clamp(MIN_COMPLIANCE, 1.0);

        let kinds: Vec<DecreeKind> = self
            .active_decrees
            .iter()
            .filter(|d| d.days_remaining > 0)
            .map(|d| d.kind)
            .collect();

        for kind in kinds {
            match kind {
                DecreeKind::SpecialTax { rate } => {
                    let daily_rate = (rate.max(0.0) / SPECIAL_TAX_DAYS as f64) * compliance;
                    if daily_rate > 0.0 {
                        for &pid in &pop_ids {
                            let Some(pop) = pops.get_mut(&pid) else { continue; };
                            let cash = pop.holding(coin);
                            let owed = (cash * daily_rate).max(0.0);
                            if owed > EPS_TIGHT {
                                let paid = pop.pay_up_to(coin, owed);
                                if paid > 0.0 {
                                    self.receive(coin, paid);
                                    special_tax_collected += paid;
                                }
                            }
                        }
                    }
                }
                DecreeKind::GoodwillDisbursement => {
                    let buffer_target =
                        (self.revenue_ema * self.personality.gov_buffer_days()).max(MIN_CASH_BUFFER);
                    let surplus = (self.holding(coin) - buffer_target).max(0.0);
                    let budget = (surplus * GOODWILL_BUDGET_SHARE).min(self.holding(coin));
                    let total_hh: f64 = pop_ids
                        .iter()
                        .filter_map(|pid| pops.get(pid))
                        .map(|p| p.demographics.household.count.max(0.0))
                        .sum();
                    if budget > EPS && total_hh > 0.0 {
                        for &pid in &pop_ids {
                            let Some(pop) = pops.get_mut(&pid) else { continue; };
                            let hh = pop.demographics.household.count.max(0.0);
                            if hh <= 0.0 {
                                continue;
                            }
                            let share = budget * (hh / total_hh);
                            let paid = self.pay_out(coin, share);
                            if paid > 0.0 {
                                pop.receive_payment(coin, paid);
                                goodwill_disbursed += paid;
                                pop.sentiment.apply_mods_simultaniously([
                                    crate::game::sentiment::SentimentMod::Flat {
                                        kind: crate::game::sentiment::SentimentKind::Happiness,
                                        delta: GOODWILL_SENTIMENT_DELTA,
                                    },
                                    crate::game::sentiment::SentimentMod::Flat {
                                        kind: crate::game::sentiment::SentimentKind::Hope,
                                        delta: GOODWILL_SENTIMENT_DELTA,
                                    },
                                    crate::game::sentiment::SentimentMod::Flat {
                                        kind: crate::game::sentiment::SentimentKind::Anger,
                                        delta: -GOODWILL_SENTIMENT_DELTA,
                                    },
                                ]);
                            }
                        }
                        self.legitimacy_push += GOODWILL_LEGITIMACY_PUSH;
                    }
                }
                DecreeKind::BureaucracyReform | DecreeKind::MilitaryReform => {}
            }
        }

        if special_tax_collected > 0.0 {
            self.last_day.tax_collected += special_tax_collected;
        }

        for d in &mut self.active_decrees {
            d.days_remaining = d.days_remaining.saturating_sub(1);
        }
        self.active_decrees.retain(|d| d.days_remaining > 0);
        (special_tax_collected, goodwill_disbursed)
    }

    /// Ensures [`Self::module_stats`] has the same length as [`Self::modules`].
    pub fn ensure_module_stats(&mut self) {
        if self.module_stats.len() < self.modules.len() {
            self.module_stats.resize_with(self.modules.len(), ModuleStats::default);
        } else if self.module_stats.len() > self.modules.len() {
            self.module_stats.truncate(self.modules.len());
        }
    }

    /// Appends `module` and a matching default [`ModuleStats`], unless it
    /// conflicts with a module already held, see [`Self::try_push_module`]; a
    /// conflicting module is dropped.
    pub fn push_module(&mut self, module: Module) {
        let _ = self.try_push_module(module);
    }

    /// Appends `module` and a matching default [`ModuleStats`], or refuses
    /// when [`Self::has_conflicting_trade_module`] says it cannot stand beside a
    /// module held. Returns whether it was added.
    pub fn try_push_module(&mut self, module: Module) -> bool {
        if self.has_conflicting_trade_module(&module) {
            return false;
        }
        self.ensure_module_stats();
        self.modules.push(module);
        self.module_stats.push(ModuleStats::default());
        true
    }

    /// # Try Push Module If Open
    ///
    /// Like [`Self::try_push_module`], but also refuses when the module's
    /// [`crate::game::module::Module::feature_key`] is not open to
    /// `holders` on `tree`. Returns whether it was added.
    pub fn try_push_module_if_open(
        &mut self,
        module: Module,
        tree: &crate::game::techtree::TechTree,
        holders: &[&crate::game::techtree::TechState],
    ) -> bool {
        if !tree.is_feature_open(module.feature_key(), holders) {
            return false;
        }
        self.try_push_module(module)
    }

    /// Whether `candidate` conflicts with any module held, see
    /// [`conflicts_with_trade_module`].
    pub fn has_conflicting_trade_module(&self, candidate: &Module) -> bool {
        self.modules.iter().any(|held| conflicts_with_trade_module(held, candidate))
    }

    /// Removes the module and its stats at `idx`. Returns `None` if out of bounds.
    pub fn remove_module(&mut self, idx: usize) -> Option<Module> {
        self.ensure_module_stats();
        if idx >= self.modules.len() {
            return None;
        }
        self.module_stats.remove(idx);
        Some(self.modules.remove(idx))
    }

    /// Current administrative effectiveness (`0.0..=1.0`) of module `idx`.
    /// Defaults to `1.0` when stats have not yet been initialized.
    pub fn module_effectiveness(&self, idx: usize) -> f64 {
        self.module_stats
            .get(idx)
            .map(|s| s.effectiveness.clamp(0.0, 1.0))
            .unwrap_or(1.0)
    }

    pub(super) fn record_pending_tax(&mut self, actor: Actor, module_idx: usize, owed: f64) {
        if owed > 0.0 {
            self.pending_by_module.entry(actor).or_default().push((module_idx, owed));
        }
    }

    /// Clears today's per-module revenue and cost accumulators at the start of a turn.
    pub fn reset_daily_module_stats(&mut self) {
        self.ensure_module_stats();
        for stats in &mut self.module_stats {
            stats.today_revenue = 0.0;
            stats.today_cost = 0.0;
        }
    }

    /// Credits market resale revenue from `sales` to buy-and-resell [`Module::PublicProvision`] modules.
    pub fn record_provision_sales(&mut self, sales: &HashMap<(Actor, usize), (f64, f64)>) {
        self.ensure_module_stats();
        let nation_actor = Actor::Nation(self.id);
        for (idx, module) in self.modules.iter().enumerate() {
            if let Some((good, _, _, _, None)) = module.public_provision() {
                if let Some(&(_, value)) = sales.get(&(nation_actor, good)) {
                    if value > 0.0 {
                        self.module_stats[idx].today_revenue += value;
                    }
                }
            }
        }
    }

    /// Updates rolling revenue/cost EMAs and increments `days_active` once per day.
    pub fn finalize_module_stats(&mut self) {
        self.ensure_module_stats();
        const ALPHA: f64 = 0.10;
        for stats in &mut self.module_stats {
            if stats.days_active == 0 {
                stats.revenue_ema = stats.today_revenue;
                stats.cost_ema = stats.today_cost;
            } else {
                stats.revenue_ema += ALPHA * (stats.today_revenue - stats.revenue_ema);
                stats.cost_ema += ALPHA * (stats.today_cost - stats.cost_ema);
            }
            stats.days_active += 1;
        }
    }
}
