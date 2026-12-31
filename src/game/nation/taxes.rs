//! Tax bags and collection, and the load a tax law puts on the economy.
//!
//! Assessment is a set of single walks: one over the day's sales for sales
//! taxes ([`Nation::fill_tax_bags`]), one over the pops and firms for every
//! per-actor tax at once ([`Nation::fill_actor_taxes`]), and one over the firms
//! for VAT ([`Nation::fill_vat`]). Each walk visits an actor once and applies the
//! active taxes to it in module order, so no collection is swept once per tax.

use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::household::HouseholdTarget;
use crate::game::module::{AppliesTo, GoodTarget, Module, Price, TaxKind};

use super::Nation;
use super::helpers::*;
use super::constants::{
    FISCAL_STRESS_CAPACITY_MULT, GOOD_SPECIFIC_TARIFF_SCOPE, MIN_COMPLIANCE, PER_HEAD_TAX_LOAD,
    TARIFF_LOAD_SHARE, TAX_CAPACITY_AGG, TAX_CAPACITY_BASE, TAX_CAPACITY_CEN, TAX_CAPACITY_INTV,
    TAX_CAPACITY_LEGITIMACY_FLOOR, TAX_CAPACITY_LEGITIMACY_WEIGHT, TAX_CAPACITY_MAX,
    TAX_CAPACITY_MIN, UNIT_RATE_LOAD_FACTOR, WEALTH_TAX_LOAD_MULT,
};

/// An active sales tax, resolved for the day: its module index, target,
/// resolved rate, kind and scope, and the effectiveness it is scaled by.
struct SalesTaxPlan {
    idx: usize,
    target: GoodTarget,
    rate: f64,
    kind: TaxKind,
    applies_to: AppliesTo,
    eff: f64,
}

/// An active poll tax, resolved for the day.
struct PollTaxPlan {
    idx: usize,
    target: HouseholdTarget,
    rate: f64,
    eff: f64,
}

/// An active baby tax; `eff_rate` is the rate already scaled by effectiveness.
struct BabyTaxPlan {
    idx: usize,
    eff_rate: f64,
}

/// An active wealth tax, resolved for the day, with which actor kinds it hits.
struct WealthTaxPlan {
    idx: usize,
    target: GoodTarget,
    rate: f64,
    floor: f64,
    eff: f64,
    on_pops: bool,
    on_firms: bool,
}

/// An active income tax or VAT: module index, resolved rate and effectiveness.
struct RateTaxPlan {
    idx: usize,
    rate: f64,
    eff: f64,
}

impl Nation {
    /// The module index, resolved rate and effectiveness of every module that
    /// `rate_of` picks a rate from, in module order. Modules that are
    /// ineffective (effectiveness <= 0) or whose rate resolves to <= 0 are left out.
    fn active_rate_taxes(
        &self,
        days_needs: f64,
        rate_of: impl Fn(&Module) -> Option<&Price>,
    ) -> Vec<RateTaxPlan> {
        (0..self.modules.len())
            .filter_map(|idx| {
                let eff = self.module_effectiveness(idx);
                if eff <= 0.0 {
                    return None;
                }
                let rate = rate_of(&self.modules[idx])?.resolve(days_needs).unwrap_or(0.0);
                (rate > 0.0).then_some(RateTaxPlan { idx, rate, eff })
            })
            .collect()
    }

    /// Adds an assessment to an actor's pending bag and notes it against the
    /// module it came from. Nothing happens for an assessment of <= 0.
    fn book_assessment(&mut self, actor: Actor, idx: usize, owed: f64, pending: &mut f64) {
        if owed > 0.0 {
            *pending += owed;
            self.record_pending_tax(actor, idx, owed);
        }
    }

    /// # Fill Tax Bags
    ///
    /// Walks the day's sales once and adds owed tax to each seller's own bag.
    ///
    /// `sold` is `DealDay::sold`: (seller, good) -> (units, value).
    /// Only matching SalesTax modules contribute; each sale is checked against
    /// every active sales tax in module order. The bag lives on the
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
        let plans: Vec<SalesTaxPlan> = (0..self.modules.len())
            .filter_map(|idx| {
                let eff = self.module_effectiveness(idx);
                if eff <= 0.0 {
                    return None;
                }
                let (target, rate, kind, applies_to, _cost) = self.modules[idx].sales_tax()?;
                let rate = rate.resolve(days_needs).unwrap_or(0.0);
                (rate > 0.0).then(|| SalesTaxPlan {
                    idx,
                    target: target.clone(),
                    rate,
                    kind,
                    applies_to,
                    eff,
                })
            })
            .collect();
        if plans.is_empty() {
            return;
        }
        for (&(seller, sale_good), &(units, value)) in sold {
            let categories = factuals
                .goods
                .get(&sale_good)
                .map(|g| g.categories.as_slice())
                .unwrap_or(&[]);
            for plan in &plans {
                if !plan.target.matches(sale_good, categories) {
                    continue;
                }
                let matches = match plan.applies_to {
                    AppliesTo::Both => true,
                    AppliesTo::Pops => matches!(seller, Actor::Pop(_)),
                    AppliesTo::Firms => matches!(seller, Actor::Firm(_)),
                };
                if !matches {
                    continue;
                }
                let owed = match plan.kind {
                    TaxKind::Percent => value * plan.rate,
                    TaxKind::Flat => units * plan.rate,
                } * plan.eff;
                match seller {
                    Actor::Pop(id) => {
                        if let Some(pop) = actors.pops.get_mut(&id) {
                            self.book_assessment(Actor::Pop(id), plan.idx, owed, &mut pop.pending_tax);
                        }
                    }
                    Actor::Firm(id) => {
                        if let Some(firm) = actors.firms.get_mut(&id) {
                            self.book_assessment(Actor::Firm(id), plan.idx, owed, &mut firm.pending_tax);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// # Fill Actor Taxes
    ///
    /// Assesses every per-actor tax in one walk over the pops and one over
    /// the firms: poll, baby, wealth and income tax.
    ///
    /// Each actor is visited once and the active taxes are applied to it in a
    /// fixed order: poll tax, baby tax, wealth tax, income tax, each kind in
    /// module order. Every assessment is added to the actor's bag and noted
    /// against its module, so each module's revenue is still tracked on its
    /// own. Assessment never looks at cash, so no tax depends on another's
    /// result; what an actor can actually pay is settled later, once, by
    /// [`Self::collect_taxes`].
    ///
    /// - **Poll tax:** rate × people in the targeted age and sex bands, on pops.
    /// - **Baby tax:** rate × live births × household count on every pop, and
    ///   the pop's live births are then cleared so they are not taxed twice.
    /// - **Wealth tax:** rate × max(0, property value - floor) on each
    ///   matching actor. Value is holdings at market price. The floor keeps
    ///   actors from being taxed into nothing; for pops it is per household.
    /// - **Income tax:** rate × wages received (`pop.records.owner_pay`),
    ///   the owner wage and dividend paid that day. Firms are not charged.
    pub fn fill_actor_taxes(
        &mut self,
        actors: &mut crate::game::actors::Actors,
        market: &crate::game::market::Market,
        factuals: &Factuals,
        days_needs: f64,
    ) {
        self.ensure_module_stats();
        let mut poll: Vec<PollTaxPlan> = Vec::new();
        let mut baby: Vec<BabyTaxPlan> = Vec::new();
        let mut wealth: Vec<WealthTaxPlan> = Vec::new();
        let mut income: Vec<RateTaxPlan> = Vec::new();
        for idx in 0..self.modules.len() {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 {
                continue;
            }
            let module = &self.modules[idx];
            if let Some((target, rate, applies_to)) = module.poll_tax() {
                if !matches!(applies_to, AppliesTo::Both | AppliesTo::Pops) {
                    continue;
                }
                let rate = rate.resolve(days_needs).unwrap_or(0.0);
                if rate > 0.0 {
                    poll.push(PollTaxPlan { idx, target, rate, eff });
                }
            } else if let Some(rate) = module.baby_tax() {
                if let Some(rate) = rate.resolve(days_needs) {
                    if rate > 0.0 {
                        baby.push(BabyTaxPlan { idx, eff_rate: rate * eff });
                    }
                }
            } else if let Some((target, rate, floor, applies_to)) = module.wealth_tax() {
                let rate = rate.resolve(days_needs).unwrap_or(0.0);
                if rate > 0.0 {
                    wealth.push(WealthTaxPlan {
                        idx,
                        target: target.clone(),
                        rate,
                        floor,
                        eff,
                        on_pops: matches!(applies_to, AppliesTo::Both | AppliesTo::Pops),
                        on_firms: matches!(applies_to, AppliesTo::Both | AppliesTo::Firms),
                    });
                }
            } else if let Some(rate) = module.income_tax() {
                let rate = rate.resolve(days_needs).unwrap_or(0.0);
                if rate > 0.0 {
                    income.push(RateTaxPlan { idx, rate, eff });
                }
            }
        }
        if !poll.is_empty() || !baby.is_empty() || wealth.iter().any(|w| w.on_pops) || !income.is_empty() {
            for (&pop_id, pop) in actors.pops.iter_mut() {
                let actor = Actor::Pop(pop_id);
                for plan in &poll {
                    let count = targeted_people(&pop.demographics.household, plan.target);
                    let owed = count * plan.rate * plan.eff;
                    self.book_assessment(actor, plan.idx, owed, &mut pop.pending_tax);
                }
                if !baby.is_empty() {
                    let live = pop.demographics.household.live_births;
                    if live > 0.0 {
                        let births = live * pop.demographics.household.count.max(0.0);
                        if births > 0.0 {
                            for plan in &baby {
                                let owed = births * plan.eff_rate;
                                self.book_assessment(actor, plan.idx, owed, &mut pop.pending_tax);
                            }
                        }
                        pop.demographics.household.live_births = 0.0;
                    }
                }
                for plan in wealth.iter().filter(|w| w.on_pops) {
                    let value = pop_wealth(pop, market, &plan.target, factuals);
                    let exempt = plan.floor * pop.demographics.household.count.max(0.0);
                    let taxable = (value - exempt).max(0.0);
                    let owed = taxable * plan.rate * plan.eff;
                    self.book_assessment(actor, plan.idx, owed, &mut pop.pending_tax);
                }
                for plan in &income {
                    let owed = pop.records.owner_pay * plan.rate * plan.eff;
                    self.book_assessment(actor, plan.idx, owed, &mut pop.pending_tax);
                }
            }
        }
        if wealth.iter().any(|w| w.on_firms) {
            for (&firm_id, firm) in actors.firms.iter_mut() {
                let actor = Actor::Firm(firm_id);
                for plan in wealth.iter().filter(|w| w.on_firms) {
                    let value = firm_wealth(firm, market, &plan.target, factuals);
                    let taxable = (value - plan.floor).max(0.0);
                    let owed = taxable * plan.rate * plan.eff;
                    self.book_assessment(actor, plan.idx, owed, &mut firm.pending_tax);
                }
            }
        }
    }

    /// # Fill VAT
    ///
    /// Charges rate × max(0, output_value − input_cost) on each firm, in one
    /// walk over the firms that applies every active VAT module in order.
    /// Production value, already scaled by the runs done. Not sales.
    pub fn fill_vat(
        &mut self,
        actors: &mut crate::game::actors::Actors,
        days_needs: f64,
    ) {
        self.ensure_module_stats();
        let plans = self.active_rate_taxes(days_needs, Module::vat);
        if plans.is_empty() {
            return;
        }
        for (&firm_id, firm) in actors.firms.iter_mut() {
            let added = (firm.budget.output_value - firm.budget.input_cost).max(0.0);
            for plan in &plans {
                let owed = added * plan.rate * plan.eff;
                self.book_assessment(Actor::Firm(firm_id), plan.idx, owed, &mut firm.pending_tax);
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
        let compliance = self.legitimacy.clamp(MIN_COMPLIANCE, 1.0);
        let mut collected = 0.0;
        let pending_map = std::mem::take(&mut self.pending_by_module);
        // Collect from pops. Dodged and unpaid portions do not carry over.
        for (&pop_id, pop) in actors.pops.iter_mut() {
            if pop.pending_tax <= 0.0 {
                continue;
            }
            let owed = pop.pending_tax * compliance;
            let paid = pop.pay_up_to(coin, owed);
            collected += self.bank_payment(coin, paid, pending_map.get(&Actor::Pop(pop_id)));
            pop.pending_tax = 0.0;
        }
        // Collect from firms. Dodged and unpaid portions do not carry over.
        for (&firm_id, firm) in actors.firms.iter_mut() {
            if firm.pending_tax <= 0.0 {
                continue;
            }
            let owed = firm.pending_tax * compliance;
            let paid = firm.release_good(coin, owed);
            firm.budget.tax_paid += paid;
            collected += self.bank_payment(coin, paid, pending_map.get(&Actor::Firm(firm_id)));
            firm.pending_tax = 0.0;
        }
        collected
    }

    /// Takes one actor's payment into the treasury and credits it to the
    /// modules that assessed it, in proportion to what each assessed.
    ///
    /// The assessed entries are the actor's (module index, owed) pairs. Returns
    /// the amount banked, 0 when nothing was paid.
    fn bank_payment(&mut self, coin: usize, paid: f64, assessed: Option<&Vec<(usize, f64)>>) -> f64 {
        if paid <= 0.0 {
            return 0.0;
        }
        self.receive(coin, paid);
        if let Some(entries) = assessed {
            let sum: f64 = entries.iter().map(|(_, v)| *v).sum();
            if sum > 0.0 {
                for &(idx, part) in entries {
                    if let Some(stats) = self.module_stats.get_mut(idx) {
                        stats.today_revenue += paid * (part / sum);
                    }
                }
            }
        }
        paid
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
            Price::Unit { amount, .. } => (amount * UNIT_RATE_LOAD_FACTOR).max(0.0),
        };
        match module {
            Module::SalesTax { rate, kind: TaxKind::Percent, .. } => rate_of(rate),
            Module::SalesTax { .. } | Module::PollTax { .. } | Module::BabyTax { .. } => PER_HEAD_TAX_LOAD,
            Module::Vat { rate } | Module::IncomeTax { rate } => rate_of(rate),
            Module::WealthTax { rate, .. } => WEALTH_TAX_LOAD_MULT * rate_of(rate),
            Module::Tariff { good, rate, import, export } => {
                let dirs = (*import as u8 + *export as u8).max(1) as f64;
                let scope = if good.is_some() { GOOD_SPECIFIC_TARIFF_SCOPE } else { 1.0 };
                TARIFF_LOAD_SHARE * rate.max(0.0) * dirs * scope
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
        let base = (TAX_CAPACITY_BASE + TAX_CAPACITY_CEN * cen + TAX_CAPACITY_INTV * intv + TAX_CAPACITY_AGG * agg).clamp(TAX_CAPACITY_MIN, TAX_CAPACITY_MAX);
        let stress = if fiscal_stress { FISCAL_STRESS_CAPACITY_MULT } else { 1.0 };
        base * (TAX_CAPACITY_LEGITIMACY_FLOOR + TAX_CAPACITY_LEGITIMACY_WEIGHT * self.legitimacy.clamp(0.0, 1.0)) * stress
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
