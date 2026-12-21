//! Free helper functions shared by the nation's submodules.

use crate::game::factuals::Factuals;
use crate::game::module::{Module, Price, TaxKind};
use super::constants::{
    EPS, RATE_BOUNDS_BORDER, RATE_BOUNDS_PERCENT_TAX, RATE_BOUNDS_PER_HEAD_TAX,
    RATE_BOUNDS_WEALTH_TAX,
};

/// Picks a process in `factuals` that produces `good`.
/// Prefers non-subsistence, non-institution, non-labor processes (highest
/// complexity first, lowest id tie-breaker), falling back to the lowest-id
/// process outputting `good`. Returns `None` when no process outputs `good`.
pub(super) fn pick_provision_process(factuals: &Factuals, good: usize) -> Option<usize> {
    let industrial = factuals
        .processes
        .values()
        .filter(|p| {
            !p.is_subsistence()
                && !p.is_institution()
                && !p.is_labor()
                && p.outputs.iter().any(|o| o.good == good)
        })
        .max_by(|a, b| {
            a.complexity
                .partial_cmp(&b.complexity)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.id.cmp(&a.id))
        })
        .map(|p| p.id);
    if industrial.is_some() {
        return industrial;
    }
    factuals
        .processes
        .values()
        .filter(|p| p.outputs.iter().any(|o| o.good == good))
        .map(|p| p.id)
        .min()
}

pub(super) fn targeted_people(h: &crate::game::household::Household, target: crate::game::household::HouseholdTarget) -> f64 {
    use crate::game::household::HouseholdTarget;
    if target.contains(HouseholdTarget::HOUSEHOLD) {
        return h.count.max(0.0);
    }
    let ages = if target.intersects(HouseholdTarget::ANY_AGE) {
        target & HouseholdTarget::ANY_AGE
    } else {
        HouseholdTarget::ANY_AGE
    };
    let sexes = if target.intersects(HouseholdTarget::ANY_SEX) {
        target & HouseholdTarget::ANY_SEX
    } else {
        HouseholdTarget::ANY_SEX
    };
    let mut total = 0.0;
    let bands = [
        (HouseholdTarget::CHILD, h.child, h.child_mf),
        (HouseholdTarget::ADULT, h.adult, h.adult_mf),
        (HouseholdTarget::ELDER, h.elder, h.elder_mf),
    ];
    for (age, count, mf) in bands {
        if !ages.contains(age) { continue; }
        let male = count * (1.0 - mf);
        let female = count * mf;
        if sexes.contains(HouseholdTarget::MALE) { total += male; }
        if sexes.contains(HouseholdTarget::FEMALE) { total += female; }
    }
    total * h.count.max(0.0)
}


pub(super) fn pop_wealth(pop: &crate::game::pop::Pop, market: &crate::game::market::Market, target: &crate::game::module::GoodTarget, factuals: &crate::game::factuals::Factuals) -> f64 {
    let mut value = 0.0;
    for (&good, row) in &pop.property {
        if good == crate::game::good::TIME || row.quantity == 0.0 { continue; }
        let categories = factuals.goods.get(&good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
        if !target.matches(good, categories) { continue; }
        value += row.quantity * market.price(good);
    }
    for (&good, &qty) in pop.savings() {
        if good == crate::game::good::TIME || qty <= 0.0 { continue; }
        let categories = factuals.goods.get(&good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
        if !target.matches(good, categories) { continue; }
        value += qty * market.price(good);
    }
    value
}

pub(super) fn firm_wealth(firm: &crate::game::firm::Firm, market: &crate::game::market::Market, target: &crate::game::module::GoodTarget, factuals: &crate::game::factuals::Factuals) -> f64 {
    let mut value = 0.0;
    for (&good, row) in &firm.property {
        if good == crate::game::good::TIME || row.quantity == 0.0 { continue; }
        let categories = factuals.goods.get(&good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
        if !target.matches(good, categories) { continue; }
        value += row.quantity * market.price(good);
    }
    value
}

pub(super) fn good_label(factuals: &Factuals, good: usize) -> String {
    factuals
        .goods
        .get(&good)
        .map(|g| g.name.clone())
        .unwrap_or_else(|| format!("good #{good}"))
}

pub(super) fn describe_module(module: &Module, factuals: &Factuals) -> String {
    match module {
        Module::SalesTax { target, rate, kind, .. } => {
            let scope = if !target.goods.is_empty() {
                target.goods.iter().map(|&g| good_label(factuals, g)).collect::<Vec<_>>().join(", ")
            } else if !target.categories.is_empty() {
                target.categories.join(", ")
            } else {
                "all goods".to_string()
            };
            let rate_str = match (rate, kind) {
                (Price::Static(v), TaxKind::Percent) => format!("{:.1}%", v * 100.0),
                (Price::Static(v), TaxKind::Flat) => format!("{v:.2}/u"),
                _ => "unit".to_string(),
            };
            format!("SalesTax ({scope}, {rate_str})")
        }
        Module::Vat { rate } => match rate {
            Price::Static(v) => format!("VAT ({:.1}%)", v * 100.0),
            _ => "VAT".to_string(),
        },
        Module::IncomeTax { rate } => match rate {
            Price::Static(v) => format!("IncomeTax ({:.1}%)", v * 100.0),
            _ => "IncomeTax".to_string(),
        },
        Module::WealthTax { rate, floor, .. } => match rate {
            Price::Static(v) => format!("WealthTax ({:.2}%, floor {floor:.0})", v * 100.0),
            _ => "WealthTax".to_string(),
        },
        Module::PollTax { rate, .. } => match rate {
            Price::Static(v) => format!("PollTax ({v:.2}/head)"),
            _ => "PollTax".to_string(),
        },
        Module::BabyTax { rate } => match rate {
            Price::Static(v) => format!("BabyTax ({v:.2}/birth)"),
            _ => "BabyTax".to_string(),
        },
        Module::PublicProvision { good, .. } => {
            format!("PublicProvision ({})", good_label(factuals, *good))
        }
        Module::Ban { target, .. } => {
            let scope = if !target.goods.is_empty() {
                target.goods.iter().map(|&g| good_label(factuals, g)).collect::<Vec<_>>().join(", ")
            } else if !target.categories.is_empty() {
                target.categories.join(", ")
            } else {
                "all goods".to_string()
            };
            format!("Ban ({scope})")
        }
        Module::Charter { .. } => "Charter".to_string(),
        Module::MonopolyCharter { .. } => "MonopolyCharter".to_string(),
        Module::Tariff { good, rate, import, export } => {
            let scope = good.map_or("all goods".to_string(), |g| good_label(factuals, g));
            let dir = match (import, export) {
                (true, true) => "import & export",
                (true, false) => "import",
                (false, true) => "export",
                (false, false) => "none",
            };
            format!("Tariff ({scope}, {dir}, {:.1}%)", rate * 100.0)
        }
        Module::Subvention { good, rate, import, export } => {
            let scope = good.map_or("all goods".to_string(), |g| good_label(factuals, g));
            let dir = match (import, export) {
                (true, true) => "import & export",
                (true, false) => "import",
                (false, true) => "export",
                (false, false) => "none",
            };
            format!("Subvention ({scope}, {dir}, {:.1}%)", rate * 100.0)
        }
        _ => "Module".to_string(),
    }
}

/// Whether two modules cannot stand together at the border.
///
/// A tariff takes coin on a good crossing the line and a subvention pays coin
/// on it, so a specific tariff and a specific subvention conflict when, and
/// only when, they name the same good and both hit the same direction, import
/// or export. An import tariff on bread bars an import subvention on bread but
/// not an export tariff or subvention on it. A blanket module (`good: None`)
/// conflicts with nothing, nor does any other pair of modules. Symmetric.
pub fn conflicts_with_trade_module(a: &Module, b: &Module) -> bool {
    let pair = |tariff: &Module, subvention: &Module| -> bool {
        let (Some((Some(g1), _, i1, e1)), Some((Some(g2), _, i2, e2))) = (tariff.tariff(), subvention.subvention()) else {
            return false;
        };
        g1 == g2 && ((i1 && i2) || (e1 && e2))
    };
    pair(a, b) || pair(b, a)
}

pub(super) fn tax_static_rate(module: &Module) -> Option<f64> {
    match module {
        Module::SalesTax { rate: Price::Static(v), .. }
        | Module::Vat { rate: Price::Static(v) }
        | Module::IncomeTax { rate: Price::Static(v) }
        | Module::WealthTax { rate: Price::Static(v), .. }
        | Module::PollTax { rate: Price::Static(v), .. }
        | Module::BabyTax { rate: Price::Static(v) } => Some(*v),
        Module::Tariff { rate, .. } | Module::Subvention { rate, .. } => Some(*rate),
        _ => None,
    }
}

pub(super) fn tax_rate_bounds(module: &Module) -> Option<(f64, f64, f64)> {
    // Returns (min_rate, max_rate, step).
    match module {
        Module::SalesTax { kind: TaxKind::Percent, .. }
        | Module::Vat { .. }
        | Module::IncomeTax { .. } => Some(RATE_BOUNDS_PERCENT_TAX),
        Module::WealthTax { .. } => Some(RATE_BOUNDS_WEALTH_TAX),
        Module::PollTax { .. } | Module::BabyTax { .. } => Some(RATE_BOUNDS_PER_HEAD_TAX),
        Module::Tariff { .. } | Module::Subvention { .. } => Some(RATE_BOUNDS_BORDER),
        _ => None,
    }
}

pub(super) fn tax_rate_can_step(module: &Module, up: bool) -> bool {
    // A subvention is spending, not a tax: the review never nudges it with the
    // tax rates (raising it under stress or lowering it to ease a burden would
    // both be wrong). It is enacted and repealed whole.
    if matches!(module, Module::Subvention { .. }) {
        return false;
    }
    let Some(cur) = tax_static_rate(module) else { return false; };
    let Some((min_r, max_r, _)) = tax_rate_bounds(module) else { return false; };
    if up { cur + EPS < max_r } else { cur - EPS > min_r }
}

pub(super) fn step_tax_rate(module: &mut Module, up: bool, factuals: &Factuals) -> Option<String> {
    let (min_r, max_r, step) = tax_rate_bounds(module)?;
    let rate_slot = match module {
        Module::Tariff { rate, .. } | Module::Subvention { rate, .. } => rate,
        Module::SalesTax { rate: Price::Static(v), .. }
        | Module::Vat { rate: Price::Static(v) }
        | Module::IncomeTax { rate: Price::Static(v) }
        | Module::WealthTax { rate: Price::Static(v), .. }
        | Module::PollTax { rate: Price::Static(v), .. }
        | Module::BabyTax { rate: Price::Static(v) } => v,
        _ => return None,
    };
    let old = *rate_slot;
    let next = if up { (old + step).min(max_r) } else { (old - step).max(min_r) };
    if (next - old).abs() < EPS {
        return None;
    }
    *rate_slot = next;
    Some(describe_module(module, factuals))
}
