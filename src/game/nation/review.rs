//! The ruler's law review: when to look, how candidates are scored, and how a
//! chosen change is applied.

use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::module::{AppliesTo, Module, Price, PublicPricing, TaxKind};

use super::helpers::*;
use super::{DecreeKind, LawAction, LawChange, Nation};
use super::constants::{
    ADMIN_STRAINED_EFFECTIVENESS, BAN_ENACT_LEGITIMACY_DELTA, BAN_MIN_INTERVENTION,
    BAN_SCORE_AGG, BAN_SCORE_BASE, BAN_SCORE_INTV, CLASH_AUTHORITY_MARGIN,
    CLASH_MAX_CENTRALIZATION, CLASH_MAX_INTERVENTION, CLASH_REPEAL_LEGITIMACY_DELTA,
    CLOSE_SCORE_BAND, CRANKED_RATE_PERCENT, CRANKED_RATE_POLL, CRANKED_RATE_WEALTH,
    DECREE_AUTHORITY_MARGIN, DEREGULATION_AUTHORITY_MARGIN, DEREGULATION_BIAS,
    DEREGULATION_LEGITIMACY_DELTA, DISBURSEMENT_SURPLUS_MULT, DIVERSIFY_LOAD_ALLOWANCE,
    DRIFT_REPEAL_MIN_NOVELTY, DUD_REPEAL_LEGITIMACY_DELTA, EMERGENCY_REPEAL_LEGITIMACY_DELTA,
    ENACT_AUTHORITY_MARGIN, ENACT_MIN_LEGITIMACY, ENFORCEMENT_GOOD, EPS, EPS_LOOSE,
    EXPENSE_REPEAL_LEGITIMACY_DELTA, EXPORT_SUBVENTION_DEFICIT_BONUS, EXPORT_SUBVENTION_MIN_AGG,
    EXPORT_SUBVENTION_MIN_CEN, EXPORT_SUBVENTION_RATE, EXPORT_SUBVENTION_SCORE_AGG,
    EXPORT_SUBVENTION_SCORE_BASE, EXPORT_SUBVENTION_SCORE_CEN, FALLBACK_COIN,
    FLUSH_TREASURY_MULT, HOUSEHOLDS_PER_ADMIN_UNIT, IMPORT_SUBVENTION_RATE,
    IMPORT_SUBVENTION_SCORE_BASE, IMPORT_SUBVENTION_SCORE_INTV, INCOME_CENTRALIZED,
    INCOME_MIN_CENTRALIZATION, INCOME_RATE, INCOME_RATE_CENTRALIZED, INCOME_SCORE_BASE,
    INCOME_SCORE_CEN, MILITARY_STRAINED_ENFORCEMENT_SHARE, MILITARY_STRAINED_HELD_SHARE,
    MIN_CASH_BUFFER, MIN_PEACETIME_REVIEW_COOLDOWN, MIN_TAX_AGE_FOR_REPEAL,
    MODIFY_AUTHORITY_MARGIN, PICK_DAY_STRIDE, POLL_RATE, POLL_SCORE_AGG, POLL_SCORE_BASE,
    POLL_SCORE_CEN, PRESSURE_DECREE, PRESSURE_IMPLEMENT, PRESSURE_MODIFY, PRESSURE_REPEAL,
    PROVISION_ENACT_LEGITIMACY_DELTA, PROVISION_MIN_INTERVENTION, PROVISION_RESALE_MARGIN,
    PROVISION_SCORE_BASE, PROVISION_SCORE_CEN, PROVISION_SCORE_INTV, REPEAL_AUTHORITY_MARGIN,
    REVIEW_COOLDOWN_BASE_DAYS, REVIEW_COOLDOWN_NOVELTY_SPAN, SALES_RATE, SALES_SCORE_BASE,
    SALES_SCORE_MODERATION, SPECIAL_TAX_DECREE_RATE, STAPLE_GOODS, STARVED_EFFECTIVENESS,
    STATE_OWNED_MIN_CEN, STATE_OWNED_MIN_INTV, STRESS_DEBT_BRAKE, STRESS_SCORE_BONUS,
    STRESS_TREASURY_SHARE, SUBVENTION_ENACT_LEGITIMACY_DELTA, SUBVENTION_MIN_INTERVENTION,
    TARIFF_DEFICIT_BONUS, TARIFF_ENACT_LEGITIMACY_DELTA, TARIFF_RATE, TARIFF_SCORE_AGG,
    TARIFF_SCORE_BASE, TARIFF_SCORE_CEN, TARIFF_SCORE_INTV, TAX_APPETITE_AXIS,
    TAX_CUT_LEGITIMACY_DELTA, TAX_CUT_UNREST_THRESHOLD, TAX_ENACT_LEGITIMACY_DELTA,
    TAX_RAISE_LEGITIMACY_DELTA, TAX_RAISE_MIN_LEGITIMACY, TRADE_DEFICIT_IMBALANCE,
    TRADE_DEFICIT_MIN_INTERVENTION, TRADE_DEFICIT_RANGE, UNDERPERFORMING_EFFECTIVENESS,
    UNREST_REPEAL_LEGITIMACY_DELTA, UNREST_THRESHOLD, VAT_MIN_CENTRALIZATION, VAT_RATE,
    VAT_SCORE_BASE, VAT_SCORE_CEN, VERY_FLUSH_MULT, WEALTH_FLOOR, WEALTH_MIN_INTERVENTION,
    WEALTH_RATE, WEALTH_SCORE_BASE, WEALTH_SCORE_CEN, WEALTH_SCORE_INTV,
};

impl Nation {
    pub(super) fn apply_law_change(
        &mut self,
        day: u64,
        action: LawAction,
        summary: String,
        reason: String,
        leg_delta: f64,
        households: f64,
    ) {
        let (cost, pressure_scale) = match action {
            LawAction::Implemented => (Self::IMPLEMENT_LAW_AUTHORITY_COST, PRESSURE_IMPLEMENT),
            LawAction::Repealed => (Self::REPEAL_LAW_AUTHORITY_COST, PRESSURE_REPEAL),
            LawAction::Modified => (Self::MODIFY_LAW_AUTHORITY_COST, PRESSURE_MODIFY),
            LawAction::Defaulted => (0.0, 0.0),
            LawAction::Decreed => (Self::DECREE_AUTHORITY_COST, PRESSURE_DECREE),
        };
        let actual_cost = self.authority.clamp(0.0, cost);
        let base = (households / HOUSEHOLDS_PER_ADMIN_UNIT).max(1.0);
        self.authority = (self.authority - actual_cost).clamp(0.0, 1.0);
        self.enforcement_pressure += base * pressure_scale;
        self.legitimacy_push += leg_delta;
        self.law_history.push(LawChange {
            day,
            action,
            summary,
            authority_cost: actual_cost,
            reason,
        });
    }

    /// Days between autocratic law reviews.
    ///
    /// Normally `20..=50` days (shorter for high `personality.novelty`).
    /// During a Budgetary Crisis (either crisis flag active), the cooldown is
    /// cut in half with no peacetime minimum-days floor (down to `1` day).
    pub fn law_review_cooldown(&self) -> u64 {
        let nov01 = (self.personality.novelty.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let base = (REVIEW_COOLDOWN_BASE_DAYS - REVIEW_COOLDOWN_NOVELTY_SPAN * nov01).round().max(1.0) as u64;
        if self.in_budgetary_crisis() {
            (base / 2).max(1)
        } else {
            base.max(MIN_PEACETIME_REVIEW_COOLDOWN)
        }
    }

    /// Periodic autocratic law review driven by personality, fiscal pressure,
    /// per-law efficiency, and public sentiment.
    ///
    /// - In a Budgetary Crisis (either crisis flag), the review cooldown is
    ///   halved (pulling forward any distant peacetime schedule) and the
    ///   peacetime minimum `days_active` floor is removed.
    /// - In Full Default (both crisis flags), authority triggers are dropped
    ///   for fiscal rescue actions: repealing spending laws (`PublicProvision`),
    ///   enacting revenue taxes, and modifying laws to fix the budget.
    ///
    /// Performs at most one action per review cycle, deducts tiered authority
    /// costs, and appends every change to [`Self::law_history`]. Returns `true`
    /// if a law was implemented, modified, or repealed.
    pub fn review_laws(
        &mut self,
        day: u64,
        avg_mood: f64,
        households: f64,
        market: &Market,
        factuals: &Factuals,
    ) -> bool {
        let in_crisis = self.in_budgetary_crisis();
        let in_default = self.in_full_default();
        let cooldown = self.law_review_cooldown();
        if in_crisis {
            // Pull a distant peacetime review schedule forward so the government
            // reacts promptly upon entering a crisis.
            let crisis_cap = day.saturating_add(cooldown);
            if self.next_law_review_day > crisis_cap {
                self.next_law_review_day = crisis_cap;
            }
        }
        if day < self.next_law_review_day {
            return false;
        }
        self.next_law_review_day = day.saturating_add(cooldown);

        self.ensure_module_stats();
        let coin = market.principal().unwrap_or(FALLBACK_COIN);
        let buffer_target = (self.revenue_ema * self.personality.gov_buffer_days()).max(MIN_CASH_BUFFER);
        let treasury = self.holding(coin);
        let fiscal_stress = in_crisis || self.debt_brake < STRESS_DEBT_BRAKE || treasury < buffer_target * STRESS_TREASURY_SHARE;
        let treasury_flush = !in_crisis && self.debt <= EPS_LOOSE && treasury > buffer_target * FLUSH_TREASURY_MULT;
        let revenue_tax_count = self.modules.iter().filter(|m| Self::is_revenue_tax(m)).count();
        let cen = self.personality.centralization.clamp(-1.0, 1.0);
        let intv = self.personality.intervention.clamp(-1.0, 1.0);
        let agg = self.personality.aggression.clamp(-1.0, 1.0);
        let shrink_bias = (-cen - intv - agg) / 3.0;

        let can_repeal_idx = |nation: &Nation, idx: usize| -> bool {
            let key = nation.modules[idx].lockout_key();
            if !nation.is_law_locked_out(&key, day) {
                return true;
            }
            // Exception: expense / non-revenue laws may still be repealed during a
            // budgetary crisis to resolve the deficit, but never bypass the lockout
            // to repeal a revenue tax.
            nation.in_budgetary_crisis() && !Self::is_revenue_tax(&nation.modules[idx])
        };

        // 0. Full Default emergency: repeal spending PublicProvision laws immediately
        //    with authority triggers waived.
        if in_default {
            if let Some(idx) = self
                .modules
                .iter()
                .position(|m| matches!(m, Module::PublicProvision { .. }))
                .or_else(|| self.modules.iter().position(|m| matches!(m, Module::Subvention { .. })))
            {
                let removed = self.remove_module(idx).expect("checked idx");
                let summary = describe_module(&removed, factuals);
                self.set_law_lockout(removed.lockout_key(), day);
                self.apply_law_change(
                    day,
                    LawAction::Repealed,
                    summary,
                    "full default emergency spending repeal (authority trigger waived)".to_string(),
                    EMERGENCY_REPEAL_LEGITIMACY_DELTA,
                    households,
                );
                return true;
            }
        }

        // 0b. Budgetary crisis expense repeal: lift lockout on expense / non-revenue
        //     laws (PublicProvision first, then other non-revenue modules with
        //     net_ema <= 0.0) so the state immediately cuts bleeding expenses.
        if in_crisis
            && self.modules.len() > 1
            && (in_default || self.authority >= Self::REPEAL_LAW_AUTHORITY_COST + REPEAL_AUTHORITY_MARGIN)
        {
            let expense_idx = self
                .modules
                .iter()
                .enumerate()
                .filter(|&(idx, m)| {
                    !Self::is_revenue_tax(m)
                        && (Self::is_provision_law(m)
                            || self.module_stats[idx].net_ema() <= 0.0)
                })
                .min_by(|&(ia, ma), &(ib, mb)| {
                    let prov_a = Self::is_provision_law(ma);
                    let prov_b = Self::is_provision_law(mb);
                    prov_b
                        .cmp(&prov_a)
                        .then_with(|| {
                            self.module_stats[ia]
                                .net_ema()
                                .partial_cmp(&self.module_stats[ib].net_ema())
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| ia.cmp(&ib))
                })
                .map(|(idx, _)| idx);

            if let Some(idx) = expense_idx {
                let removed = self.remove_module(idx).expect("checked idx");
                let summary = describe_module(&removed, factuals);
                self.set_law_lockout(removed.lockout_key(), day);
                self.apply_law_change(
                    day,
                    LawAction::Repealed,
                    summary,
                    "budgetary crisis expense repeal (lockout lifted)".to_string(),
                    EXPENSE_REPEAL_LEGITIMACY_DELTA,
                    households,
                );
                return true;
            }
        }

        // 1. Repeal a dud/starved established tax or relieve acute unrest.
        if self.modules.len() > 1
            && (in_default || self.authority >= Self::REPEAL_LAW_AUTHORITY_COST + REPEAL_AUTHORITY_MARGIN)
        {
            let dud_idx = self
                .modules
                .iter()
                .enumerate()
                .filter(|&(idx, m)| {
                    if !Self::is_revenue_tax(m) || revenue_tax_count <= 1 {
                        return false;
                    }
                    if !can_repeal_idx(self, idx) {
                        return false;
                    }
                    let st = &self.module_stats[idx];
                    // Always keep a 20-day floor for revenue taxes and require that
                    // the tax actually ran (effectiveness > 0.10) before calling it a
                    // negative-net-return dud, preventing crisis flip-flop loops.
                    st.days_active >= MIN_TAX_AGE_FOR_REPEAL
                        && ((st.effectiveness > STARVED_EFFECTIVENESS && st.net_ema() < 0.0)
                            || (!in_crisis && st.effectiveness < UNDERPERFORMING_EFFECTIVENESS))
                })
                .min_by(|&(ia, _), &(ib, _)| {
                    let sa = &self.module_stats[ia];
                    let sb = &self.module_stats[ib];
                    sa.net_ema()
                        .partial_cmp(&sb.net_ema())
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| sa.effectiveness.partial_cmp(&sb.effectiveness).unwrap_or(std::cmp::Ordering::Equal))
                        .then_with(|| ib.cmp(&ia))
                })
                .map(|(idx, _)| idx);

            if let Some(idx) = dud_idx {
                let st = self.module_stats[idx].clone();
                let removed = self.remove_module(idx).expect("checked idx");
                let summary = describe_module(&removed, factuals);
                let reason = if st.net_ema() < 0.0 {
                    format!("negative net return ({:+.2}/day)", st.net_ema())
                } else {
                    format!("admin starved ({:.0}% effective)", st.effectiveness * 100.0)
                };
                self.set_law_lockout(removed.lockout_key(), day);
                self.apply_law_change(day, LawAction::Repealed, summary, reason, DUD_REPEAL_LEGITIMACY_DELTA, households);
                return true;
            }

            if !in_default && (self.legitimacy < UNREST_THRESHOLD || avg_mood < UNREST_THRESHOLD) {
                let repeal_idx = self
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|&(idx, m)| (!Self::is_revenue_tax(m) || revenue_tax_count > 1) && can_repeal_idx(self, idx))
                    .min_by(|&(ia, ma), &(ib, mb)| {
                        let ban_a = matches!(ma, Module::Ban { .. });
                        let ban_b = matches!(mb, Module::Ban { .. });
                        ban_b.cmp(&ban_a).then_with(|| {
                            self.module_stats[ia]
                                .net_ema()
                                .partial_cmp(&self.module_stats[ib].net_ema())
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                    })
                    .map(|(idx, _)| idx);
                if let Some(idx) = repeal_idx {
                    let removed = self.remove_module(idx).expect("checked idx");
                    let summary = describe_module(&removed, factuals);
                    let reason = format!(
                        "low legitimacy/mood (leg {:.2}, mood {:.2})",
                        self.legitimacy, avg_mood
                    );
                    self.set_law_lockout(removed.lockout_key(), day);
                    self.apply_law_change(day, LawAction::Repealed, summary, reason, UNREST_REPEAL_LEGITIMACY_DELTA, households);
                    return true;
                }
            }

            // Small-state / libertarian pole: decentralizing, non-interventionist,
            // non-aggressive governments actively shrink the state when not under fiscal stress.
            if !in_default
                && !fiscal_stress
                && shrink_bias > DEREGULATION_BIAS
                && self.authority >= Self::REPEAL_LAW_AUTHORITY_COST + DEREGULATION_AUTHORITY_MARGIN
            {
                let shrink_idx = self
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|&(idx, m)| (!Self::is_revenue_tax(m) || revenue_tax_count > 1) && can_repeal_idx(self, idx))
                    .max_by_key(|&(idx, m)| {
                        let prio: u8 = match m {
                            Module::Ban { .. } => 4,
                            Module::PublicProvision { .. } | Module::Tariff { .. } | Module::Subvention { .. } => 3,
                            Module::Vat { .. } | Module::WealthTax { .. } | Module::IncomeTax { .. } => 2,
                            _ => 1,
                        };
                        (prio, usize::MAX - idx)
                    })
                    .map(|(idx, _)| idx);
                if let Some(idx) = shrink_idx {
                    let removed = self.remove_module(idx).expect("checked idx");
                    let summary = describe_module(&removed, factuals);
                    let reason = format!("small-state deregulation (shrink bias {:+.2})", shrink_bias);
                    self.set_law_lockout(removed.lockout_key(), day);
                    self.apply_law_change(day, LawAction::Repealed, summary, reason, DEREGULATION_LEGITIMACY_DELTA, households);
                    return true;
                }
            }
        }

        // 2. Modify an existing tax rate up (fiscal stress) or down (flush/unpopular).
        //    In Full Default, authority and legitimacy gates are dropped so the
        //    government can adjust taxes immediately to salvage its budget.
        //    If fiscal stress persists after a sole tax has already been nudged up
        //    (e.g. SalesTax >= 14%), yield to Step 3 so the government diversifies
        //    its tax base instead of cranking a single narrow levy to 25%.
        let should_diversify_tax = fiscal_stress
            && revenue_tax_count == 1
            && (in_default || self.tax_load() + DIVERSIFY_LOAD_ALLOWANCE <= self.tax_capacity(fiscal_stress))
            && (in_default
                || (self.authority >= Self::IMPLEMENT_LAW_AUTHORITY_COST + ENACT_AUTHORITY_MARGIN
                    && self.legitimacy >= ENACT_MIN_LEGITIMACY))
            && self.modules.iter().any(|m| match m {
                Module::SalesTax { kind: TaxKind::Percent, rate: Price::Static(r), .. }
                | Module::Vat { rate: Price::Static(r) }
                | Module::IncomeTax { rate: Price::Static(r) } => *r >= CRANKED_RATE_PERCENT - EPS,
                Module::PollTax { rate: Price::Static(r), .. } => *r >= CRANKED_RATE_POLL - EPS,
                Module::WealthTax { rate: Price::Static(r), .. } => *r >= CRANKED_RATE_WEALTH - EPS,
                _ => false,
            });

        if in_default || self.authority >= Self::MODIFY_LAW_AUTHORITY_COST + MODIFY_AUTHORITY_MARGIN {
            if fiscal_stress && !should_diversify_tax && (in_default || self.legitimacy >= TAX_RAISE_MIN_LEGITIMACY) {
                let best_idx = self
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| tax_rate_can_step(m, true))
                    .max_by(|&(ia, ma), &(ib, mb)| {
                        let ea = self.module_stats[ia].efficiency(Self::module_admin_weight(ma));
                        let eb = self.module_stats[ib].efficiency(Self::module_admin_weight(mb));
                        ea.partial_cmp(&eb)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| ib.cmp(&ia))
                    })
                    .map(|(idx, _)| idx);
                if let Some(idx) = best_idx {
                    if let Some(desc) = step_tax_rate(&mut self.modules[idx], true, factuals) {
                        let reason = if in_default {
                            format!(
                                "full default emergency tax hike (authority trigger waived, treasury {:.1})",
                                treasury
                            )
                        } else {
                            format!(
                                "fiscal stress (debt brake {:.0}%, treasury {:.1})",
                                self.debt_brake * 100.0,
                                treasury
                            )
                        };
                        self.apply_law_change(day, LawAction::Modified, desc, reason, TAX_RAISE_LEGITIMACY_DELTA, households);
                        return true;
                    }
                }
            } else if !fiscal_stress && (treasury_flush || self.legitimacy < TAX_CUT_UNREST_THRESHOLD || avg_mood < TAX_CUT_UNREST_THRESHOLD) {
                let high_idx = self
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| tax_rate_can_step(m, false))
                    .max_by(|&(ia, ma), &(ib, mb)| {
                        let ra = tax_static_rate(ma).unwrap_or(0.0);
                        let rb = tax_static_rate(mb).unwrap_or(0.0);
                        ra.partial_cmp(&rb)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| ib.cmp(&ia))
                    })
                    .map(|(idx, _)| idx);
                if let Some(idx) = high_idx {
                    if let Some(desc) = step_tax_rate(&mut self.modules[idx], false, factuals) {
                        let reason = if treasury_flush {
                            format!("treasury surplus ({:.1})", treasury)
                        } else {
                            format!("ease tax burden (leg {:.2}, mood {:.2})", self.legitimacy, avg_mood)
                        };
                        self.apply_law_change(day, LawAction::Modified, desc, reason, TAX_CUT_LEGITIMACY_DELTA, households);
                        return true;
                    }
                }
            }
        }

        // 3. Implement a new personality-spectrum law if capacity and authority allow.
        //    In Full Default, authority and legitimacy triggers are dropped for
        //    enacting revenue-raising taxes, while new spending laws are blocked.
        //    There is no fixed law count: new laws are gated by bureaucratic strain
        //    ([Self::admin_can_support]) and, for revenue taxes, by maximal taxation
        //    capacity ([Self::tax_capacity]); see [Self::law_fits_capacity].
        //    Small-state rulers still resist expanding once they hold a tax.
        let small_state_restraint =
            !in_default && !fiscal_stress && revenue_tax_count > 0 && shrink_bias > DEREGULATION_BIAS;

        if !small_state_restraint {
            let can_enact_tax = in_default
                || (self.authority >= Self::IMPLEMENT_LAW_AUTHORITY_COST + ENACT_AUTHORITY_MARGIN
                    && self.legitimacy >= ENACT_MIN_LEGITIMACY);
            let can_enact_non_tax = !in_default
                && !fiscal_stress
                && self.debt_brake >= STRESS_DEBT_BRAKE
                && self.authority >= Self::IMPLEMENT_LAW_AUTHORITY_COST + ENACT_AUTHORITY_MARGIN
                && self.legitimacy >= ENACT_MIN_LEGITIMACY;
            let trade_imbalance = market.external.as_ref().map_or(0.0, |ext| ext.trade_imbalance);
            let trade_deficit = trade_imbalance > TRADE_DEFICIT_IMBALANCE && intv >= TRADE_DEFICIT_MIN_INTERVENTION;
            let wants_tax = in_default
                || fiscal_stress
                || trade_deficit
                || revenue_tax_count < 2
                || cen > TAX_APPETITE_AXIS
                || intv > TAX_APPETITE_AXIS
                || agg > TAX_APPETITE_AXIS;

            let candidates: Vec<_> = self
                .score_law_candidates(
                    fiscal_stress,
                    in_default,
                    can_enact_tax && wants_tax,
                    can_enact_non_tax,
                    trade_imbalance,
                    factuals,
                )
                .into_iter()
                .filter(|c| {
                    (in_crisis && Self::is_revenue_tax(&c.0))
                        || !self.is_law_locked_out(&c.0.lockout_key(), day)
                })
                .filter(|c| self.law_fits_capacity(&c.0, in_default, fiscal_stress))
                .filter(|c| !self.has_conflicting_trade_module(&c.0))
                .collect();
            if let Some(best_score) = candidates
                .iter()
                .map(|c| c.3)
                .filter(|s| s.is_finite() && *s > 0.0)
                .reduce(f64::max)
            {
                let close: Vec<_> = candidates
                    .into_iter()
                    .filter(|c| c.3 >= best_score - CLOSE_SCORE_BAND && c.3 > 0.0)
                    .collect();
                if !close.is_empty() {
                    let pick = ((day / PICK_DAY_STRIDE) + self.law_history.len() as u64) as usize % close.len();
                    let (module, mut reason, leg_delta, _) = close.into_iter().nth(pick).unwrap();
                    if in_default {
                        reason = format!("full default emergency tax ({reason})");
                    }
                    let summary = describe_module(&module, factuals);
                    let key = module.lockout_key();
                    self.push_module(module);
                    self.set_law_lockout(key, day);
                    self.apply_law_change(day, LawAction::Implemented, summary, reason, leg_delta, households);
                    return true;
                }
            }
        }

        // 4. Personality drift repeal: prune laws that strongly clash with drifted personality.
        if self.modules.len() > 1
            && self.personality.novelty > DRIFT_REPEAL_MIN_NOVELTY
            && self.authority >= Self::REPEAL_LAW_AUTHORITY_COST + CLASH_AUTHORITY_MARGIN
        {
            let clash_idx = if self.personality.intervention < CLASH_MAX_INTERVENTION {
                self.modules
                    .iter()
                    .enumerate()
                    .position(|(idx, m)| {
                        matches!(m, Module::PublicProvision { .. } | Module::Ban { .. } | Module::Tariff { .. } | Module::Subvention { .. })
                            && can_repeal_idx(self, idx)
                    })
            } else if self.personality.centralization < CLASH_MAX_CENTRALIZATION && revenue_tax_count > 1 {
                self.modules
                    .iter()
                    .enumerate()
                    .position(|(idx, m)| {
                        matches!(m, Module::Vat { .. } | Module::IncomeTax { .. })
                            && can_repeal_idx(self, idx)
                    })
            } else {
                None
            };
            if let Some(idx) = clash_idx {
                let removed = self.remove_module(idx).expect("checked idx");
                let summary = describe_module(&removed, factuals);
                let reason = format!(
                    "personality drift (cen {:+.2}, intv {:+.2})",
                    self.personality.centralization, self.personality.intervention
                );
                self.set_law_lockout(removed.lockout_key(), day);
                self.apply_law_change(day, LawAction::Repealed, summary, reason, CLASH_REPEAL_LEGITIMACY_DELTA, households);
                return true;
            }
        }

        // 5. Decrees (instant / temporary laws) as a tactical tool or holding-pattern
        //    buffer when no structural law change was needed or available.
        if !in_default && self.authority >= Self::DECREE_AUTHORITY_COST + DECREE_AUTHORITY_MARGIN {
            let (_, e_need) = self.bureaucracy_needs(households);
            // Base admin_strained on actual module effectiveness rather than decayed
            // end-of-day holding(111) (bureaucracy decays 100%/day).
            let admin_strained = self.module_stats.iter().any(|st| st.effectiveness < ADMIN_STRAINED_EFFECTIVENESS);
            let mil_strained = self.military.size > 0.0
                && (self.military.enforcement_share > MILITARY_STRAINED_ENFORCEMENT_SHARE
                    || (e_need > 0.0 && self.holding(ENFORCEMENT_GOOD) < e_need * MILITARY_STRAINED_HELD_SHARE));
            let has_disbursement_surplus =
                !fiscal_stress && self.debt <= EPS_LOOSE && treasury > buffer_target * DISBURSEMENT_SURPLUS_MULT;
            let very_flush =
                has_disbursement_surplus && treasury > buffer_target * VERY_FLUSH_MULT;

            let mut decree_pick: Option<(DecreeKind, String)> = None;
            if fiscal_stress
                && !self.has_active_decree("SpecialTax")
                && !self.is_decree_locked_out("SpecialTax", day)
            {
                decree_pick = Some((
                    DecreeKind::SpecialTax { rate: SPECIAL_TAX_DECREE_RATE },
                    format!("temporary fiscal bridge (treasury {:.1})", treasury),
                ));
            } else if very_flush
                && !self.has_active_decree("GoodwillDisbursement")
                && !self.is_decree_locked_out("GoodwillDisbursement", day)
            {
                decree_pick = Some((
                    DecreeKind::GoodwillDisbursement,
                    format!("surplus goodwill payout (treasury {:.1})", treasury),
                ));
            } else if admin_strained
                && !self.has_active_decree("BureaucracyReform")
                && !self.is_decree_locked_out("BureaucracyReform", day)
            {
                decree_pick = Some((
                    DecreeKind::BureaucracyReform,
                    "ease administrative bottleneck".to_string(),
                ));
            } else if mil_strained
                && !self.has_active_decree("MilitaryReform")
                && !self.is_decree_locked_out("MilitaryReform", day)
            {
                decree_pick = Some((
                    DecreeKind::MilitaryReform,
                    "improve military & enforcement readiness".to_string(),
                ));
            } else if has_disbursement_surplus
                && !self.has_active_decree("GoodwillDisbursement")
                && !self.is_decree_locked_out("GoodwillDisbursement", day)
            {
                decree_pick = Some((
                    DecreeKind::GoodwillDisbursement,
                    format!("surplus goodwill payout (treasury {:.1})", treasury),
                ));
            }

            if let Some((kind, reason)) = decree_pick {
                if self.enact_decree(day, kind, reason, households) {
                    return true;
                }
            }
        }

        false
    }

    /// Scores candidate new laws across the personality spectrum.
    ///
    /// - Neutral / midpoint rulers (~0.0) have neutral taxes (`SalesTax`,
    ///   `PollTax`, `IncomeTax`) and modest buy-and-resell `PublicProvision`
    ///   open with close scores so they balance the budget and sample both
    ///   sides without diving into extreme laws.
    /// - Extreme laws (`Vat`, `WealthTax`, `Ban`, state-owned `PublicProvision`)
    ///   are soft-locked to their corresponding personality ranges.
    /// Returns `(module, reason, legitimacy_delta, score)`.
    pub(super) fn score_law_candidates(
        &self,
        fiscal_stress: bool,
        in_default: bool,
        allow_tax: bool,
        allow_non_tax: bool,
        trade_imbalance: f64,
        factuals: &Factuals,
    ) -> Vec<(Module, String, f64, f64)> {
        let cen = self.personality.centralization.clamp(-1.0, 1.0);
        let intv = self.personality.intervention.clamp(-1.0, 1.0);
        let agg = self.personality.aggression.clamp(-1.0, 1.0);
        let stress_bonus = if fiscal_stress { STRESS_SCORE_BONUS } else { 0.0 };
        let why = if fiscal_stress { "fiscal need" } else { "state policy" };
        let mut out: Vec<(Module, String, f64, f64)> = Vec::new();

        if allow_tax {
            let has_vat = self.modules.iter().any(|m| matches!(m, Module::Vat { .. }));
            let has_income = self.modules.iter().any(|m| matches!(m, Module::IncomeTax { .. }));
            let has_wealth = self.modules.iter().any(|m| matches!(m, Module::WealthTax { .. }));
            let has_poll = self.modules.iter().any(|m| matches!(m, Module::PollTax { .. }));
            let has_broad_sales = self.modules.iter().any(|m| {
                matches!(m, Module::SalesTax { target, .. } if target.goods.is_empty() && target.categories.is_empty())
            });

            if !has_broad_sales {
                let score = SALES_SCORE_BASE + SALES_SCORE_MODERATION * (1.0 - cen.abs()) + stress_bonus;
                out.push((
                    Module::SalesTax {
                        target: crate::game::module::GoodTarget::default(),
                        rate: Price::Static(SALES_RATE),
                        kind: TaxKind::Percent,
                        applies_to: AppliesTo::Both,
                        bureaucracy_cost: 0.0,
                    },
                    format!("{why} (general sales levy)"),
                    TAX_ENACT_LEGITIMACY_DELTA,
                    score,
                ));
            }
            if !has_poll {
                let score = POLL_SCORE_BASE - POLL_SCORE_CEN * cen + POLL_SCORE_AGG * agg + stress_bonus;
                out.push((
                    Module::PollTax {
                        target: crate::game::household::HouseholdTarget::ADULT,
                        rate: Price::Static(POLL_RATE),
                        applies_to: AppliesTo::Pops,
                    },
                    format!("{why} (broad poll levy)"),
                    TAX_ENACT_LEGITIMACY_DELTA,
                    score,
                ));
            }
            if !has_income && (cen >= INCOME_MIN_CENTRALIZATION || in_default) {
                let rate = if cen > INCOME_CENTRALIZED { INCOME_RATE_CENTRALIZED } else { INCOME_RATE };
                let score = INCOME_SCORE_BASE + INCOME_SCORE_CEN * cen + stress_bonus;
                out.push((
                    Module::IncomeTax { rate: Price::Static(rate) },
                    format!("{why} (income levy, cen {cen:+.2})"),
                    TAX_ENACT_LEGITIMACY_DELTA,
                    score,
                ));
            }
            // VAT is soft-locked to centralizing governments (cen >= 0.15).
            if !has_vat && (cen >= VAT_MIN_CENTRALIZATION || (in_default && cen >= 0.0)) {
                let score = VAT_SCORE_BASE + VAT_SCORE_CEN * cen + stress_bonus;
                out.push((
                    Module::Vat { rate: Price::Static(VAT_RATE) },
                    format!("{why} (centralizing VAT, cen {cen:+.2})"),
                    TAX_ENACT_LEGITIMACY_DELTA,
                    score,
                ));
            }
            // A general import tariff, only when the world has an external market.
            // It is the protectionist law: interventionist, centralizing and
            // aggressive rulers favor it, and a free-market ruler scores it low
            // (and may repeal it later), but a fiscal need lifts it for anyone.
            let has_import_tariff = self
                .modules
                .iter()
                .any(|m| matches!(m, Module::Tariff { good: None, import: true, .. }));
            if factuals.external_market.is_some() && !has_import_tariff {
                // Persistent import coin drain (trade_imbalance > 0.2) lifts the
                // tariff score proportionally, allowing even moderate/neutral
                // rulers to respond to a severe trade deficit while still
                // respecting strongly free-trade rulers (intv < -0.35).
                let deficit_bonus = if trade_imbalance > TRADE_DEFICIT_IMBALANCE && intv >= TRADE_DEFICIT_MIN_INTERVENTION {
                    ((trade_imbalance - TRADE_DEFICIT_IMBALANCE) / TRADE_DEFICIT_RANGE).clamp(0.0, 1.0) * TARIFF_DEFICIT_BONUS
                } else {
                    0.0
                };
                let score = TARIFF_SCORE_BASE + TARIFF_SCORE_INTV * intv + TARIFF_SCORE_CEN * cen + TARIFF_SCORE_AGG * agg + stress_bonus + deficit_bonus;
                let reason = if deficit_bonus > 0.0 {
                    format!("{why} (trade deficit import tariff, imbalance {trade_imbalance:+.2}, intv {intv:+.2})")
                } else {
                    format!("{why} (protectionist import tariff, intv {intv:+.2}, cen {cen:+.2})")
                };
                out.push((
                    Module::Tariff { good: None, rate: TARIFF_RATE, import: true, export: false },
                    reason,
                    TARIFF_ENACT_LEGITIMACY_DELTA,
                    score,
                ));
            }
            // WealthTax is soft-locked to interventionist governments (intv >= 0.10).
            if !has_wealth && intv >= WEALTH_MIN_INTERVENTION {
                let score = WEALTH_SCORE_BASE + WEALTH_SCORE_INTV * intv + WEALTH_SCORE_CEN * cen + stress_bonus;
                out.push((
                    Module::WealthTax {
                        target: crate::game::module::GoodTarget::default(),
                        rate: Price::Static(WEALTH_RATE),
                        floor: WEALTH_FLOOR,
                        applies_to: AppliesTo::Both,
                    },
                    format!("{why} (interventionist wealth levy, intv {intv:+.2})"),
                    TAX_ENACT_LEGITIMACY_DELTA,
                    score,
                ));
            }
        }

        if allow_non_tax {
            // Staple PublicProvision: neutral/moderate rulers use buy-and-resell
            // (owned_firm: None); centralizing + interventionist rulers create a
            // state-owned firm (owned_firm: Some(0), spawned by ensure_owned_firms).
            // TODO(future): allow centralizing + interventionist governments to
            // nationalize / take over an existing private firm instead of only
            // founding a new public firm.
            let state_owned = cen > STATE_OWNED_MIN_CEN && intv > STATE_OWNED_MIN_INTV;
            if intv >= PROVISION_MIN_INTERVENTION {
                for candidate in STAPLE_GOODS {
                    if !factuals.goods.contains_key(&candidate) {
                        continue;
                    }
                    let already = self.modules.iter().any(|m| {
                        m.public_provision().is_some_and(|(g, _, _, _, _)| g == candidate)
                    });
                    if !already {
                        let (owned_firm, reason, score) = if state_owned {
                            (
                                Some(0usize),
                                format!("state-owned staple enterprise (cen {cen:+.2}, intv {intv:+.2})"),
                                PROVISION_SCORE_BASE + PROVISION_SCORE_CEN * cen + PROVISION_SCORE_INTV * intv,
                            )
                        } else {
                            (
                                None,
                                format!("staple market provision (intv {intv:+.2})"),
                                PROVISION_SCORE_BASE + PROVISION_SCORE_INTV * intv,
                            )
                        };
                        out.push((
                            Module::PublicProvision {
                                good: candidate,
                                target_units: if state_owned { 1.0 } else { 0.0 },
                                pricing: PublicPricing::Margin(PROVISION_RESALE_MARGIN),
                                allow_debt: false,
                                owned_firm,
                            },
                            reason,
                            PROVISION_ENACT_LEGITIMACY_DELTA,
                            score,
                        ));
                        break;
                    }
                }
            }

            // Moral/luxury Ban is strongly soft-locked to interventionist governments (intv >= 0.30).
            if intv >= BAN_MIN_INTERVENTION {
                const NON_ESSENTIAL: &[&str] = &["jewelry", "bronze_mirror", "beer"];
                for &name in NON_ESSENTIAL {
                    let Some((&good_id, _)) = factuals
                        .goods
                        .iter()
                        .filter(|(_, g)| g.name == name)
                        .min_by_key(|(id, _)| **id)
                    else {
                        continue;
                    };
                    let already_banned = self.modules.iter().any(|m| {
                        m.ban().is_some_and(|(t, _)| t.goods.contains(&good_id))
                    });
                    let directly_taxed = self.modules.iter().any(|m| {
                        m.sales_tax().is_some_and(|(t, _, _, _, _)| t.goods.contains(&good_id))
                    });
                    if !already_banned && !directly_taxed {
                        let score = BAN_SCORE_BASE + BAN_SCORE_INTV * intv + BAN_SCORE_AGG * agg;
                        out.push((
                            Module::Ban {
                                target: crate::game::module::GoodTarget {
                                    goods: vec![good_id],
                                    ..Default::default()
                                },
                                bureaucracy_cost: 0.0,
                            },
                            format!("interventionist moral ban (intv {intv:+.2})"),
                            BAN_ENACT_LEGITIMACY_DELTA,
                            score,
                        ));
                        break;
                    }
                }
            }

            // Border subventions, only when the world has an external market.
            // They are spending laws, so they ride with the non-tax candidates
            // and the treasury pays them out of what it holds. An interventionist
            // ruler subsidizes imports of a staple good (food security) unless
            // the coin is already draining out; a centralizing, aggressive
            // (mercantilist) ruler subsidizes exports in general, and a persistent
            // deficit lifts that score since exports bring coin in.
            if factuals.external_market.is_some() {
                let draining = trade_imbalance > TRADE_DEFICIT_IMBALANCE;
                if intv >= SUBVENTION_MIN_INTERVENTION && !draining {
                    for candidate in STAPLE_GOODS {
                        if !factuals.goods.contains_key(&candidate) {
                            continue;
                        }
                        let already = self.modules.iter().any(|m| {
                            m.subvention().is_some_and(|(g, _, i, _)| g == Some(candidate) && i)
                        });
                        if !already {
                            let score = IMPORT_SUBVENTION_SCORE_BASE + IMPORT_SUBVENTION_SCORE_INTV * intv;
                            out.push((
                                Module::Subvention { good: Some(candidate), rate: IMPORT_SUBVENTION_RATE, import: true, export: false },
                                format!("staple import subvention (intv {intv:+.2})"),
                                SUBVENTION_ENACT_LEGITIMACY_DELTA,
                                score,
                            ));
                            break;
                        }
                    }
                }
                let has_export_subvention = self
                    .modules
                    .iter()
                    .any(|m| matches!(m, Module::Subvention { good: None, export: true, .. }));
                if !has_export_subvention && cen > EXPORT_SUBVENTION_MIN_CEN && agg > EXPORT_SUBVENTION_MIN_AGG {
                    let deficit_bonus = if draining {
                        ((trade_imbalance - TRADE_DEFICIT_IMBALANCE) / TRADE_DEFICIT_RANGE).clamp(0.0, 1.0) * EXPORT_SUBVENTION_DEFICIT_BONUS
                    } else {
                        0.0
                    };
                    let score = EXPORT_SUBVENTION_SCORE_BASE + EXPORT_SUBVENTION_SCORE_AGG * agg + EXPORT_SUBVENTION_SCORE_CEN * cen + deficit_bonus;
                    out.push((
                        Module::Subvention { good: None, rate: EXPORT_SUBVENTION_RATE, import: false, export: true },
                        format!("mercantilist export subvention (cen {cen:+.2}, agg {agg:+.2})"),
                        SUBVENTION_ENACT_LEGITIMACY_DELTA,
                        score,
                    ));
                }
            }
        }

        out
    }
}
