//! Tax bags and collection, and the load a tax law puts on the economy.

use std::collections::HashMap;

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::module::{AppliesTo, Module, Price, TaxKind};

use super::Nation;
use super::helpers::*;

impl Nation {
    /// # Fill Tax Bags
    ///
    /// Walks the day's sales and adds owed tax to each seller's own bag.
    ///
    /// `sold` is `DealDay::sold`: (seller, good) -> (units, value).
    /// Only matching SalesTax modules contribute. The bag lives on the
    /// seller (pop or firm). Enforcement cost is recorded but not applied.
    /// `factuals` supplies goods so category matching can run.
    pub fn fill_tax_bags(
        &mut self,
        sold: &HashMap<(Actor, usize), (f64, f64)>,
        days_needs: f64,
        actors: &mut crate::game::actors::Actors,
        factuals: &Factuals,
    ) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 {
                continue;
            }
            let Some((target, rate, kind, applies_to, _cost)) = self.modules[idx].sales_tax() else {
                continue;
            };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 {
                continue;
            }
            let target = target.clone();
            for (&(seller, sale_good), &(units, value)) in sold {
                let categories = factuals
                    .goods
                    .get(&sale_good)
                    .map(|g| g.categories.as_slice())
                    .unwrap_or(&[]);
                if !target.matches(sale_good, categories) {
                    continue;
                }
                let matches = match applies_to {
                    AppliesTo::Both => true,
                    AppliesTo::Pops => matches!(seller, Actor::Pop(_)),
                    AppliesTo::Firms => matches!(seller, Actor::Firm(_)),
                };
                if !matches {
                    continue;
                }
                let owed = match kind {
                    TaxKind::Percent => value * rate_val,
                    TaxKind::Flat => units * rate_val,
                } * eff;
                if owed <= 0.0 {
                    continue;
                }
                match seller {
                    Actor::Pop(id) => {
                        if let Some(pop) = actors.pops.get_mut(&id) {
                            pop.pending_tax += owed;
                            self.record_pending_tax(Actor::Pop(id), idx, owed);
                        }
                    }
                    Actor::Firm(id) => {
                        if let Some(firm) = actors.firms.get_mut(&id) {
                            firm.pending_tax += owed;
                            self.record_pending_tax(Actor::Firm(id), idx, owed);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// # Fill Wealth Tax
    ///
    /// Charges rate × max(0, property value - floor) on each matching actor.
    /// Value is holdings at market price. Floor keeps actors from being
    /// taxed into nothing.
    pub fn fill_wealth_tax(
        &mut self,
        actors: &mut crate::game::actors::Actors,
        market: &crate::game::market::Market,
        factuals: &crate::game::factuals::Factuals,
        days_needs: f64,
    ) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 { continue; }
            let Some((target, rate, floor, applies_to)) = self.modules[idx].wealth_tax() else { continue; };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 { continue; }
            let target = target.clone();
            if matches!(applies_to, crate::game::module::AppliesTo::Both | crate::game::module::AppliesTo::Pops) {
                for (&pop_id, pop) in actors.pops.iter_mut() {
                    let value = pop_wealth(pop, market, &target, factuals);
                    let exempt = floor * pop.demographics.household.count.max(0.0);
                    let taxable = (value - exempt).max(0.0);
                    let owed = taxable * rate_val * eff;
                    if owed > 0.0 {
                        pop.pending_tax += owed;
                        self.record_pending_tax(Actor::Pop(pop_id), idx, owed);
                    }
                }
            }
            if matches!(applies_to, crate::game::module::AppliesTo::Both | crate::game::module::AppliesTo::Firms) {
                for (&firm_id, firm) in actors.firms.iter_mut() {
                    let value = firm_wealth(firm, market, &target, factuals);
                    let taxable = (value - floor).max(0.0);
                    let owed = taxable * rate_val * eff;
                    if owed > 0.0 {
                        firm.pending_tax += owed;
                        self.record_pending_tax(Actor::Firm(firm_id), idx, owed);
                    }
                }
            }
        }
    }

    /// # Fill Income Tax
    ///
    /// Charges rate × wages received (`pop.records.owner_pay`) on each pop.
    /// Owner wage and dividend paid that day. Firms are not charged.
    pub fn fill_income_tax(
        &mut self,
        actors: &mut crate::game::actors::Actors,
        days_needs: f64,
    ) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 { continue; }
            let Some(rate) = self.modules[idx].income_tax() else { continue; };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 { continue; }
            for (&pop_id, pop) in actors.pops.iter_mut() {
                let wages = pop.records.owner_pay;
                let owed = wages * rate_val * eff;
                if owed > 0.0 {
                    pop.pending_tax += owed;
                    self.record_pending_tax(Actor::Pop(pop_id), idx, owed);
                }
            }
        }
    }

    /// # Fill VAT
    ///
    /// Charges rate × max(0, output_value − input_cost) on each firm.
    /// Production value, already scaled by the runs done. Not sales.
    pub fn fill_vat(
        &mut self,
        actors: &mut crate::game::actors::Actors,
        days_needs: f64,
    ) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 { continue; }
            let Some(rate) = self.modules[idx].vat() else { continue; };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 { continue; }
            for (&firm_id, firm) in actors.firms.iter_mut() {
                let added = (firm.budget.output_value - firm.budget.input_cost).max(0.0);
                let owed = added * rate_val * eff;
                if owed > 0.0 {
                    firm.pending_tax += owed;
                    self.record_pending_tax(Actor::Firm(firm_id), idx, owed);
                }
            }
        }
    }

    /// # Fill Baby Tax
    ///
    /// For each BabyTax module, charges rate × live births × household
    /// count on every pop. Live births are those that survived infant
    /// mortality this update.
    pub fn fill_baby_tax(&mut self, actors: &mut crate::game::actors::Actors, days_needs: f64) {
        self.ensure_module_stats();
        let active: Vec<(usize, f64)> = self
            .modules
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| {
                let eff = self.module_effectiveness(idx);
                if eff <= 0.0 { return None; }
                let rate = m.baby_tax()?.resolve(days_needs)?;
                (rate > 0.0).then_some((idx, rate * eff))
            })
            .collect();
        if active.is_empty() {
            return;
        }
        for (&pop_id, pop) in actors.pops.iter_mut() {
            let live = pop.demographics.household.live_births;
            if live > 0.0 {
                let births = live * pop.demographics.household.count.max(0.0);
                if births > 0.0 {
                    for &(idx, eff_rate) in &active {
                        let owed = births * eff_rate;
                        if owed > 0.0 {
                            pop.pending_tax += owed;
                            self.record_pending_tax(Actor::Pop(pop_id), idx, owed);
                        }
                    }
                }
                pop.demographics.household.live_births = 0.0;
            }
        }
    }

    /// # Fill Poll Tax
    ///
    /// For each PollTax module, counts matching people in each pop
    /// (household count × targeted age/sex bands) and adds rate × count
    /// to the pop's pending_tax.
    pub fn fill_poll_tax(&mut self, actors: &mut crate::game::actors::Actors, days_needs: f64) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 { continue; }
            let Some((target, rate, applies_to)) = self.modules[idx].poll_tax() else { continue; };
            if !matches!(applies_to, crate::game::module::AppliesTo::Both | crate::game::module::AppliesTo::Pops) {
                continue;
            }
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 { continue; }
            for (&pop_id, pop) in actors.pops.iter_mut() {
                let count = targeted_people(&pop.demographics.household, target);
                let owed = count * rate_val * eff;
                if owed > 0.0 {
                    pop.pending_tax += owed;
                    self.record_pending_tax(Actor::Pop(pop_id), idx, owed);
                }
            }
        }
    }

    /// # Collect Taxes
    ///
    /// Pulls coin from each seller's tax bag up to the amount in the bag,
    /// scaled by legitimacy.
    ///
    /// The fraction actually demanded is `legitimacy` (clamped 0.2..=1.0)
    /// so low legitimacy raises dodge. Partial collection is still allowed
    /// if the seller lacks coin. The collected coin goes into the nation's
    /// property. The ruler share is paid to the ruler pop when set.
    /// Returns the total coin collected.
    pub fn collect_taxes(&mut self, coin: usize, actors: &mut crate::game::actors::Actors) -> f64 {
        self.ensure_module_stats();
        let compliance = self.legitimacy.clamp(0.2, 1.0);
        let mut collected = 0.0;
        let pending_map = std::mem::take(&mut self.pending_by_module);
        // Collect from pops. Dodged and unpaid portions do not carry over.
        for (&pop_id, pop) in actors.pops.iter_mut() {
            if pop.pending_tax <= 0.0 {
                continue;
            }
            let owed = pop.pending_tax * compliance;
            let paid = pop.pay_up_to(coin, owed);
            if paid > 0.0 {
                self.receive(coin, paid);
                collected += paid;
                if let Some(entries) = pending_map.get(&Actor::Pop(pop_id)) {
                    let sum: f64 = entries.iter().map(|(_, v)| *v).sum();
                    if sum > 0.0 {
                        for &(idx, part) in entries {
                            if let Some(stats) = self.module_stats.get_mut(idx) {
                                stats.today_revenue += paid * (part / sum);
                            }
                        }
                    }
                }
            }
            pop.pending_tax = 0.0;
        }
        // Collect from firms. Dodged and unpaid portions do not carry over.
        for (&firm_id, firm) in actors.firms.iter_mut() {
            if firm.pending_tax <= 0.0 {
                continue;
            }
            let owed = firm.pending_tax * compliance;
            let paid = firm.release_good(coin, owed);
            if paid > 0.0 {
                self.receive(coin, paid);
                collected += paid;
                if let Some(entries) = pending_map.get(&Actor::Firm(firm_id)) {
                    let sum: f64 = entries.iter().map(|(_, v)| *v).sum();
                    if sum > 0.0 {
                        for &(idx, part) in entries {
                            if let Some(stats) = self.module_stats.get_mut(idx) {
                                stats.today_revenue += paid * (part / sum);
                            }
                        }
                    }
                }
            }
            firm.pending_tax = 0.0;
        }
        collected
    }

    /// Nominal ad-valorem-equivalent tax load of one revenue-tax module.
    ///
    /// Percent sales tax, VAT and income tax count their rate; wealth tax counts
    /// twice its rate (it hits stocks); a tariff counts half its rate per
    /// direction (it only touches border trade; half again if good-specific);
    /// per-head poll / baby taxes and flat sales taxes count a flat `0.03`.
    /// Non-tax modules count `0.0`.
    pub fn module_tax_load(module: &Module) -> f64 {
        let rate_of = |p: &Price| match p {
            Price::Static(r) => r.max(0.0),
            Price::Unit { amount, .. } => (amount * 0.1).max(0.0),
        };
        match module {
            Module::SalesTax { rate, kind: TaxKind::Percent, .. } => rate_of(rate),
            Module::SalesTax { .. } | Module::PollTax { .. } | Module::BabyTax { .. } => 0.03,
            Module::Vat { rate } | Module::IncomeTax { rate } => rate_of(rate),
            Module::WealthTax { rate, .. } => 2.0 * rate_of(rate),
            Module::Tariff { good, rate, import, export } => {
                let dirs = (*import as u8 + *export as u8).max(1) as f64;
                let scope = if good.is_some() { 0.5 } else { 1.0 };
                0.5 * rate.max(0.0) * dirs * scope
            }
            _ => 0.0,
        }
    }

    /// Sum of [`Self::module_tax_load`] over the active revenue taxes.
    pub fn tax_load(&self) -> f64 {
        self.modules
            .iter()
            .filter(|m| Self::is_revenue_tax(m))
            .map(Self::module_tax_load)
            .sum()
    }

    /// Maximal taxation capacity: the tax load this state can sustain.
    ///
    /// `(0.20 + 0.06·cen + 0.04·intv + 0.03·agg)` clamped to `0.10..=0.35`,
    /// scaled by `(0.6 + 0.4·legitimacy)`, and by `1.25` under fiscal stress.
    pub fn tax_capacity(&self, fiscal_stress: bool) -> f64 {
        let cen = self.personality.centralization.clamp(-1.0, 1.0);
        let intv = self.personality.intervention.clamp(-1.0, 1.0);
        let agg = self.personality.aggression.clamp(-1.0, 1.0);
        let base = (0.20 + 0.06 * cen + 0.04 * intv + 0.03 * agg).clamp(0.10, 0.35);
        let stress = if fiscal_stress { 1.25 } else { 1.0 };
        base * (0.6 + 0.4 * self.legitimacy.clamp(0.0, 1.0)) * stress
    }

    /// Whether the state has the capacity to enact `module`.
    ///
    /// - Full default: revenue taxes bypass both gates (last-chance rescue).
    /// - Fiscal stress: revenue taxes with admin weight up to
    ///   [`Self::EMERGENCY_TAX_MAX_ADMIN_WEIGHT`] bypass the bureaucratic-strain
    ///   gate (a cheap tax is the cure, not the strain).
    /// - Otherwise [`Self::admin_can_support`] must hold, and a revenue tax must
    ///   also fit `tax_load + new_load <= tax_capacity`.
    pub fn law_fits_capacity(&self, module: &Module, in_default: bool, fiscal_stress: bool) -> bool {
        let is_tax = Self::is_revenue_tax(module);
        if in_default && is_tax {
            return true;
        }
        let emergency_tax = fiscal_stress
            && is_tax
            && Self::module_admin_weight(module) <= Self::EMERGENCY_TAX_MAX_ADMIN_WEIGHT;
        if !emergency_tax && !self.admin_can_support(module) {
            return false;
        }
        if is_tax && self.tax_load() + Self::module_tax_load(module) > self.tax_capacity(fiscal_stress) {
            return false;
        }
        true
    }
}
