//! Bureaucracy and enforcement: what each law costs to run and how much of it
//! the nation's administration can cover.

use crate::game::market::Market;
use crate::game::module::Module;

use super::{Military, Nation};
use super::constants::{
    ADMIN_HEALTHY_COVERAGE, ADMIN_MIN_COVERAGE, ADMIN_MIN_MODULE_EFFECTIVENESS,
    ADMIN_MIN_PROJECTED_COVERAGE, ADMIN_WEIGHT_BABY_TAX, ADMIN_WEIGHT_BAN, ADMIN_WEIGHT_BORDER,
    ADMIN_WEIGHT_CHARTER, ADMIN_WEIGHT_INCOME_TAX, ADMIN_WEIGHT_POLL_TAX,
    ADMIN_WEIGHT_PUBLIC_PROVISION, ADMIN_WEIGHT_SALES_TAX, ADMIN_WEIGHT_VAT,
    ADMIN_WEIGHT_WEALTH_TAX, AUTHORITY_COMFORT, BUREAUCRACY_REFORM_BONUS,
    BUREAUCRACY_REFORM_NEED_FACTOR, COURT_BASELINE_SHARE, EMERGENCY_TAX_MAX_ADMIN_WEIGHT,
    ENFORCEMENT_FLOOR_AGG, ENFORCEMENT_FLOOR_BASE, ENFORCEMENT_FLOOR_CEN, ENFORCEMENT_FLOOR_MAX,
    ENFORCEMENT_FLOOR_MIN, ENFORCEMENT_WEIGHT_BORDER, EPS, EPS_TIGHT,
    ESTABLISHED_LAW_DAYS, HOUSEHOLDS_PER_ADMIN_UNIT, LOW_LEGITIMACY_ENFORCEMENT_EXTRA,
    MILITARY_REFORM_NEED_FACTOR, STARVED_EFFECTIVENESS, UNTESTED_TAX_SCORE,
};

impl Nation {
    /// # Bureaucracy And Enforcement
    ///
    /// Returns (bureaucracy, enforcement) the nation needs today.
    ///
    /// Base is 1 of each per 100 households. Tax complexity multiplies
    /// bureaucracy (VAT and wealth cost more than poll or baby).
    /// Enforcement starts at the base and rises as legitimacy falls.
    /// Administrative complexity weight of a single module.
    ///
    /// Single source of truth used by both [`Self::bureaucracy_needs`] and
    /// [`Self::allocate_admin_capacity`].
    pub fn module_admin_weight(module: &Module) -> f64 {
        match module {
            Module::SalesTax { .. } => ADMIN_WEIGHT_SALES_TAX,
            Module::PollTax { .. } => ADMIN_WEIGHT_POLL_TAX,
            Module::BabyTax { .. } => ADMIN_WEIGHT_BABY_TAX,
            Module::WealthTax { .. } => ADMIN_WEIGHT_WEALTH_TAX,
            Module::IncomeTax { .. } => ADMIN_WEIGHT_INCOME_TAX,
            Module::Vat { .. } => ADMIN_WEIGHT_VAT,
            Module::Ban { .. } => ADMIN_WEIGHT_BAN,
            Module::Charter { .. } | Module::MonopolyCharter { .. } => ADMIN_WEIGHT_CHARTER,
            Module::PublicProvision { .. } => ADMIN_WEIGHT_PUBLIC_PROVISION,
            Module::Tariff { .. } | Module::Subvention { .. } => ADMIN_WEIGHT_BORDER,
            _ => 0.0,
        }
    }

    /// Enforcement weight of a single module, on top of the legitimacy scale
    /// of [`Self::bureaucracy_needs`]. A tariff needs customs enforcement as
    /// well as bureaucracy; no other module adds any.
    pub fn module_enforcement_weight(module: &Module) -> f64 {
        match module {
            Module::Tariff { .. } | Module::Subvention { .. } => ENFORCEMENT_WEIGHT_BORDER,
            _ => 0.0,
        }
    }

    /// True if `module` is a provision (spending) law that pays coin out of the
    /// treasury rather than collecting it: [`Module::PublicProvision`] and
    /// [`Module::Subvention`]. It is never a revenue tax and adds nothing to
    /// [`Self::tax_load`].
    pub fn is_provision_law(module: &Module) -> bool {
        matches!(module, Module::PublicProvision { .. } | Module::Subvention { .. })
    }

    /// True if `module` is a tax that collects coin revenue directly.
    pub fn is_revenue_tax(module: &Module) -> bool {
        matches!(
            module,
            Module::SalesTax { .. }
                | Module::PollTax { .. }
                | Module::BabyTax { .. }
                | Module::WealthTax { .. }
                | Module::IncomeTax { .. }
                | Module::Vat { .. }
                | Module::Tariff { .. }
        )
    }

    /// Minimum admin-weighted mean module effectiveness a state must hold
    /// before it may enact further (non-emergency) laws. Below this the
    /// bureaucracy is already failing to staff what it has.
    pub const ADMIN_MIN_COVERAGE: f64 = ADMIN_MIN_COVERAGE;

    /// A single admin-weighted module below this effectiveness means the
    /// bureaucracy is strained (same threshold as the
    /// `BureaucracyReform` decree trigger).
    pub const ADMIN_MIN_MODULE_EFFECTIVENESS: f64 = ADMIN_MIN_MODULE_EFFECTIVENESS;

    /// Mean effectiveness below which the marginal projection in
    /// [`Self::admin_can_support`] is applied (a fully funded state is trusted
    /// to have headroom; a partly strained one is not).
    pub const ADMIN_HEALTHY_COVERAGE: f64 = ADMIN_HEALTHY_COVERAGE;

    /// Lowest projected coverage a partly strained state tolerates after a
    /// new law's extra bureaucracy/enforcement need is added.
    pub const ADMIN_MIN_PROJECTED_COVERAGE: f64 = ADMIN_MIN_PROJECTED_COVERAGE;

    /// Heaviest admin weight an emergency (fiscal stress) revenue tax may carry
    /// to bypass the bureaucratic-strain gate.
    pub const EMERGENCY_TAX_MAX_ADMIN_WEIGHT: f64 = EMERGENCY_TAX_MAX_ADMIN_WEIGHT;

    /// Admin-weighted mean effectiveness (`0.0..=1.0`) of the modules that
    /// consume bureaucracy. `1.0` when no module carries admin weight.
    pub fn admin_coverage(&self) -> f64 {
        let mut weight = 0.0;
        let mut funded = 0.0;
        for (idx, m) in self.modules.iter().enumerate() {
            let w = Self::module_admin_weight(m);
            if w > 0.0 {
                weight += w;
                funded += w * self.module_effectiveness(idx);
            }
        }
        if weight > 0.0 { (funded / weight).clamp(0.0, 1.0) } else { 1.0 }
    }

    /// Lowest effectiveness among modules that consume bureaucracy (`1.0` if none).
    pub fn min_admin_effectiveness(&self) -> f64 {
        self.modules
            .iter()
            .enumerate()
            .filter(|(_, m)| Self::module_admin_weight(m) > 0.0)
            .map(|(idx, _)| self.module_effectiveness(idx))
            .fold(1.0, f64::min)
    }

    /// Coverage projected after adding `extra`, assuming today's funded supply
    /// stays fixed: `coverage × need_now / need_after`, taking the tighter of
    /// bureaucracy and enforcement.
    pub fn projected_admin_coverage(&self, extra: &Module) -> f64 {
        let complexity: f64 = self.modules.iter().map(Self::module_admin_weight).sum();
        let b_ratio = (1.0 + complexity) / (1.0 + complexity + Self::module_admin_weight(extra));
        let enf_scale = 1.0 + 2.0 * (1.0 - self.legitimacy.clamp(0.0, 1.0));
        let enf_c: f64 = self.modules.iter().map(Self::module_enforcement_weight).sum();
        let e_ratio = (enf_scale + enf_c) / (enf_scale + enf_c + Self::module_enforcement_weight(extra));
        self.admin_coverage() * b_ratio.min(e_ratio)
    }

    /// Bureaucratic-strain gate: can the state's administration absorb `extra`?
    ///
    /// - refuses when admin-weighted mean effectiveness is below
    ///   [`Self::ADMIN_MIN_COVERAGE`] (0.85) or any admin module is below
    ///   [`Self::ADMIN_MIN_MODULE_EFFECTIVENESS`] (0.70);
    /// - when mean effectiveness is under [`Self::ADMIN_HEALTHY_COVERAGE`]
    ///   (0.98), also refuses if [`Self::projected_admin_coverage`] would drop
    ///   below [`Self::ADMIN_MIN_PROJECTED_COVERAGE`] (0.60).
    pub fn admin_can_support(&self, extra: &Module) -> bool {
        let coverage = self.admin_coverage();
        if coverage < Self::ADMIN_MIN_COVERAGE
            || self.min_admin_effectiveness() < Self::ADMIN_MIN_MODULE_EFFECTIVENESS
        {
            return false;
        }
        if coverage < Self::ADMIN_HEALTHY_COVERAGE
            && self.projected_admin_coverage(extra) < Self::ADMIN_MIN_PROJECTED_COVERAGE
        {
            return false;
        }
        true
    }

    pub fn bureaucracy_needs(&self, households: f64) -> (f64, f64) {
        let base = (households / HOUSEHOLDS_PER_ADMIN_UNIT).max(0.0);
        let complexity: f64 = self.modules.iter().map(Self::module_admin_weight).sum();
        let mut bureaucracy = base * (1.0 + complexity);
        if self.has_bureaucracy_reform() {
            bureaucracy *= BUREAUCRACY_REFORM_NEED_FACTOR;
        }
        // Enforcement rises as legitimacy falls. At 1.0 legitimacy it's
        // just the base; at 0.0 it's 3× base.
        let enforce_scale = 1.0 + LOW_LEGITIMACY_ENFORCEMENT_EXTRA * (1.0 - self.legitimacy.clamp(0.0, 1.0));
        let enforcement_complexity: f64 = self.modules.iter().map(Self::module_enforcement_weight).sum();
        let mut enforcement = base * (enforce_scale + enforcement_complexity);
        if self.has_military_reform() {
            enforcement *= MILITARY_REFORM_NEED_FACTOR;
        }
        (bureaucracy, enforcement)
    }

    /// Priority-based allocation of held bureaucracy (111) and enforcement (112)
    /// across active modules.
    ///
    /// Established positive-return revenue taxes are funded first (sorted by
    /// `net_ema / admin_weight` descending), so a newly enacted, bureaucracy-heavy
    /// low-return law cannot starve an established efficient tax line.
    pub fn allocate_admin_capacity(&mut self, households: f64, market: &Market) {
        self.ensure_module_stats();
        let len = self.modules.len();
        if len == 0 {
            return;
        }
        let base = (households / HOUSEHOLDS_PER_ADMIN_UNIT).max(0.0);
        let (_, total_enf_need) = self.bureaucracy_needs(households);
        let weights: Vec<f64> = self.modules.iter().map(Self::module_admin_weight).collect();
        let total_weight: f64 = weights.iter().copied().sum();
        let intv01 = (self.personality.intervention.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let revenue_tax_count = self.modules.iter().filter(|m| Self::is_revenue_tax(m)).count();
        let in_crisis = self.in_budgetary_crisis();

        // Build deterministic priority order: (tier, score, idx).
        // Higher tier and higher score come first; ties break by lower module index.
        //   Tier 4: established positive-return revenue taxes, or the nation's sole revenue tax
        //   Tier 3: untested revenue taxes (<10 days) or previously starved taxes (eff <= 0.10)
        //   Tier 2: non-revenue modules (PublicProvision, Ban, Charter) — lowered to tier 1 if
        //           sole revenue tax or budgetary crisis so spending never starves tax collection
        //   Tier 1: established revenue taxes that actually ran (eff > 0.10) and still lost money
        let mut order: Vec<(u8, f64, usize)> = (0..len)
            .map(|idx| {
                let w = weights[idx];
                if w <= 0.0 {
                    return (0u8, 0.0, idx);
                }
                let m = &self.modules[idx];
                let st = &self.module_stats[idx];
                if Self::is_revenue_tax(m) {
                    if revenue_tax_count == 1 {
                        (4u8, st.efficiency(w), idx)
                    } else if st.days_active >= ESTABLISHED_LAW_DAYS {
                        if st.net_ema() >= 0.0 {
                            (4u8, st.efficiency(w), idx)
                        } else if st.effectiveness <= STARVED_EFFECTIVENESS {
                            // Previously starved tax: keep above non-revenue modules so it can recover.
                            (3u8, UNTESTED_TAX_SCORE, idx)
                        } else {
                            // Actually ran (>10% effective) and still lost money: demote below non-revenue.
                            (1u8, st.efficiency(w), idx)
                        }
                    } else {
                        (3u8, UNTESTED_TAX_SCORE, idx)
                    }
                } else if revenue_tax_count == 1 || in_crisis {
                    (1u8, intv01, idx)
                } else {
                    (2u8, intv01, idx)
                }
            })
            .collect();
        order.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| a.2.cmp(&b.2))
        });

        // The ruler's informal court supplies a minimal baseline (0.25 * base)
        // when no formal bureaucracy/enforcement is held yet, preventing Day-1
        // bootstrap deadlock while never double-counting held admin goods.
        let mut held_b = self.holding(crate::game::good::BUREAUCRACY).max(0.0);
        let mut held_e = self.holding(crate::game::good::ENFORCEMENT).max(0.0);
        let mut rem_b = held_b.max(base * COURT_BASELINE_SHARE);
        let mut rem_e = held_e.max(base * COURT_BASELINE_SHARE);
        let b_price = market.price(crate::game::good::BUREAUCRACY).max(0.0);
        let e_price = market.price(crate::game::good::ENFORCEMENT).max(0.0);

        for (rank, &(_, _, idx)) in order.iter().enumerate() {
            let w = weights[idx];
            let need_b = base * w;
            let need_e = if total_weight > 0.0 {
                total_enf_need * (w / total_weight)
            } else {
                0.0
            };
            let b_alloc = need_b.min(rem_b).max(0.0);
            let e_alloc = need_e.min(rem_e).max(0.0);
            rem_b = (rem_b - b_alloc).max(0.0);
            rem_e = (rem_e - e_alloc).max(0.0);

            let paid_b = b_alloc.min(held_b);
            let paid_e = e_alloc.min(held_e);
            held_b = (held_b - paid_b).max(0.0);
            held_e = (held_e - paid_e).max(0.0);

            let b_ratio = if need_b > EPS_TIGHT { (b_alloc / need_b).clamp(0.0, 1.0) } else { 1.0 };
            let e_ratio = if need_e > EPS_TIGHT { (e_alloc / need_e).clamp(0.0, 1.0) } else { 1.0 };
            let reform_bonus = if w > 0.0 && self.has_bureaucracy_reform() { BUREAUCRACY_REFORM_BONUS } else { 0.0 };
            let stats = &mut self.module_stats[idx];
            stats.priority_rank = rank;
            stats.effectiveness = (b_ratio.min(e_ratio) + reform_bonus).clamp(0.0, 1.0);
            stats.today_cost += paid_b * b_price + paid_e * e_price;
        }
    }

    /// Smoothly dials [`Military::enforcement_share`] toward the nation's
    /// policing need by at most `±Military::MAX_ENFORCEMENT_STEP` (2%) per day.
    pub fn adjust_enforcement_share(&mut self, households: f64) {
        let held = self.holding(crate::game::good::ENFORCEMENT).max(0.0);
        let (_, enforcement_need) = self.bureaucracy_needs(households);
        let total_need = (enforcement_need + self.enforcement_pressure).max(0.0);

        let agg01 = (self.personality.aggression.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let cen01 = (self.personality.centralization.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let floor = (ENFORCEMENT_FLOOR_BASE - ENFORCEMENT_FLOOR_AGG * agg01 + ENFORCEMENT_FLOOR_CEN * cen01).clamp(ENFORCEMENT_FLOOR_MIN, ENFORCEMENT_FLOOR_MAX);

        let enf_shortfall = if total_need > EPS {
            ((total_need - held) / total_need).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let auth_shortfall = ((AUTHORITY_COMFORT - self.authority.clamp(0.0, 1.0)) / AUTHORITY_COMFORT).clamp(0.0, 1.0);
        let pressure = enf_shortfall.max(auth_shortfall);
        let target = if pressure > 0.0 {
            (floor + (1.0 - floor) * pressure).clamp(floor, 1.0)
        } else {
            floor
        };

        let cur = self.military.enforcement_share.clamp(0.0, 1.0);
        let delta = (target - cur).clamp(-Military::MAX_ENFORCEMENT_STEP, Military::MAX_ENFORCEMENT_STEP);
        self.military.enforcement_share = (cur + delta).clamp(0.0, 1.0);
    }
}
