//! Storage services: a service good that cuts the nightly decay of the goods
//! its holder keeps.
//!
//! A storage service, such as `warehousing`, is an ordinary service good made by
//! an ordinary process and bought on the open market. It does one thing, at
//! night: a holder with some of it, and goods in the classes it protects, sees
//! the decay of that stock cut. The rule is data, see
//! [`crate::game::good::StorageRule`], so a second tier (cold storage, a granary)
//! is one more good with its own classes, capacity and multiplier, and no code.
//!
//! # The nightly rule
//!
//! Each service unit covers [`StorageRule::capacity`] units of protected stock
//! for the night. A covered unit decays at its rate times
//! [`StorageRule::decay_multiplier`]. Cover goes to the goods with the most
//! value at risk first, `decay rate * price * (1 - multiplier)` a unit, so a
//! short supply of storage protects the stock that would cost the most to
//! lose. A lot the service only part covers is covered in proportion: with
//! cover for 60% of it, 60% decays at the reduced rate and 40% at the full
//! rate. Only service units that cover something are used, and the rest are
//! left to decay on their own at the service's own rate.
//!
//! [`plan_cover`] is pure: it reads the stock and the services and returns a
//! [`CoverPlan`]. The actor's decay step, see
//! [`crate::game::firm::Firm::decay_goods`], applies it. [`value_curve`] is the
//! same ordering run forward, for a buyer that wants to know what the next unit
//! of a service is worth to it.

use std::collections::BTreeMap;

use crate::game::factuals::Factuals;
use crate::game::good::{GoodTag, StorageRule};

/// Smallest cover, in goods units, worth recording. Keeps float dust out of
/// the plan.
const EPS: f64 = 1e-12;

/// # Cover Plan
///
/// Which stock a night's storage covers, and how many service units it takes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoverPlan {
    /// Covered units of each good as `(units, decay multiplier)` stretches, one
    /// per service that covers some of it.
    pub covered: BTreeMap<usize, Vec<(f64, f64)>>,
    /// Service units used tonight, by service good.
    pub used: BTreeMap<usize, f64>,
}

impl CoverPlan {
    /// # Is Empty
    ///
    /// Whether nothing is covered tonight.
    pub fn is_empty(&self) -> bool {
        self.covered.is_empty()
    }

    /// # Covered Units
    ///
    /// Units of `good` some service covers tonight.
    pub fn covered_units(&self, good: usize) -> f64 {
        self.covered.get(&good).map_or(0.0, |rows| rows.iter().map(|row| row.0).sum())
    }

    /// # Rot
    ///
    /// Units of `good` that rot tonight out of `aging` units at `rate`: the
    /// covered stretches at their reduced rate and the rest at the full rate.
    pub fn rot(&self, good: usize, aging: f64, rate: f64) -> f64 {
        let covered = self.covered_units(good).min(aging);
        let reduced: f64 = self.covered.get(&good).map_or(0.0, |rows| rows.iter().map(|row| row.0 * row.1).sum());
        let scale = if self.covered_units(good) > covered && self.covered_units(good) > 0.0 {
            covered / self.covered_units(good)
        } else {
            1.0
        };
        (aging - covered).max(0.0) * rate + reduced * scale * rate
    }

    /// # Saved
    ///
    /// Units of `good` the cover saves tonight: the rot with no cover less the
    /// rot with it.
    pub fn saved(&self, good: usize, aging: f64, rate: f64) -> f64 {
        (aging * rate - self.rot(good, aging, rate)).max(0.0)
    }
}

/// # Night Log
///
/// What one night's storage did for one actor's stock.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NightLog {
    /// Units of stock some service covered.
    pub covered_units: f64,
    /// Service units used, across every service.
    pub service_used: f64,
    /// Units of stock the cover saved from rot.
    pub saved_units: f64,
    /// Coin value of those units at the price the night was ranked by.
    pub saved_value: f64,
}

/// One good's claim on cover: its place in the value-at-risk order.
#[derive(Debug, Clone, Copy)]
struct Claim {
    good: usize,
    risk: f64,
    left: f64,
}

/// Goods `rule` protects among `aging`, most value at risk first, ties by good id.
fn claims(
    aging: &[(usize, f64)], service: usize, rule: &StorageRule, factuals: &Factuals, price: &dyn Fn(usize) -> f64,
) -> Vec<Claim> {
    let mut out = Vec::new();
    for &(good, units) in aging {
        if good == service || units <= EPS {
            continue;
        }
        let Some(row) = factuals.get_good(good) else { continue };
        if row.decay_rate <= 0.0 || row.tags.contains(&GoodTag::Exposure) || !row.is_stored_in(&rule.protects) {
            continue;
        }
        let risk = row.decay_rate * price(good).max(0.0) * (1.0 - rule.decay_multiplier);
        out.push(Claim { good, risk, left: units });
    }
    out.sort_by(|a, b| b.risk.total_cmp(&a.risk).then(a.good.cmp(&b.good)));
    out
}

/// A rule that can do something: it covers units and it cuts decay.
fn usable(rule: &StorageRule) -> bool {
    rule.capacity.is_finite()
        && rule.capacity > 0.0
        && rule.decay_multiplier.is_finite()
        && (0.0..1.0).contains(&rule.decay_multiplier)
}

/// # Plan Cover
///
/// Tonight's cover.
///
/// `aging` is the units of each good that can rot tonight (a unit made today
/// does not), `services` the units held of each storage service good, and
/// `price` values a good. Services go best first (lowest multiplier, then
/// lowest id), each covering the goods it protects by value at risk, see the
/// module docs. A good already covered is not covered twice, and a service is
/// never spent on stock past what it covers. Returns the plan, which changes
/// nothing.
pub fn plan_cover(
    aging: &[(usize, f64)], services: &[(usize, f64)], factuals: &Factuals, price: &dyn Fn(usize) -> f64,
) -> CoverPlan {
    let mut plan = CoverPlan::default();
    let mut rules: Vec<(usize, f64, StorageRule)> = Vec::new();
    for &(service, units) in services {
        if units <= EPS {
            continue;
        }
        if let Some(rule) = factuals.get_good(service).and_then(|row| row.storage_rule()).filter(|rule| usable(rule)) {
            rules.push((service, units, rule.clone()));
        }
    }
    rules.sort_by(|a, b| a.2.decay_multiplier.total_cmp(&b.2.decay_multiplier).then(a.0.cmp(&b.0)));
    let mut left: BTreeMap<usize, f64> = aging.iter().map(|&(good, units)| (good, units)).collect();
    for (service, units, rule) in rules {
        let remaining: Vec<(usize, f64)> = left.iter().map(|(&good, &units)| (good, units)).collect();
        let mut room = units * rule.capacity;
        for claim in claims(&remaining, service, &rule, factuals, price) {
            if room <= EPS {
                break;
            }
            let take = claim.left.min(room);
            if take <= EPS {
                continue;
            }
            room -= take;
            *left.entry(claim.good).or_insert(0.0) -= take;
            plan.covered.entry(claim.good).or_default().push((take, rule.decay_multiplier));
            *plan.used.entry(service).or_insert(0.0) += take / rule.capacity;
        }
    }
    plan
}

/// One stretch of a buyer's stock and what a unit of service is worth on it,
/// see [`value_curve`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tier {
    /// The good the stretch is of.
    pub good: usize,
    /// Service units it takes to cover the whole stretch.
    pub units: f64,
    /// Coin of rot one service unit saves on this stretch.
    pub value: f64,
}

/// # Value Curve
///
/// What each next unit of a storage service is worth to a holder of `stock`.
///
/// `stock` is the units of each good that will sit through the night, and
/// `price` values a good. Returns one [`Tier`] per protected good, dearest
/// first: the same order cover is handed out in, see [`plan_cover`], so the
/// first tier is the stock with the most value at risk. A service unit's
/// value is the coin of rot it saves, `capacity * decay * price * (1 - multiplier)`.
/// A rule that does nothing has no tiers.
pub fn value_curve(
    stock: &[(usize, f64)], service: usize, factuals: &Factuals, price: &dyn Fn(usize) -> f64,
) -> Vec<Tier> {
    let Some(rule) = factuals.get_good(service).and_then(|row| row.storage_rule()).filter(|rule| usable(rule)) else {
        return Vec::new();
    };
    claims(stock, service, rule, factuals, price)
        .into_iter()
        .filter(|claim| claim.risk > 0.0)
        .map(|claim| Tier { good: claim.good, units: claim.left / rule.capacity, value: claim.risk * rule.capacity })
        .collect()
}

/// # Storage Services
///
/// The storage service goods `factuals` knows, best cover first (lowest
/// decay multiplier, then lowest id). Returns their ids.
pub fn storage_services(factuals: &Factuals) -> Vec<usize> {
    let mut rows: Vec<(f64, usize)> = factuals
        .goods
        .iter()
        .filter_map(|(&id, good)| good.storage_rule().filter(|rule| usable(rule)).map(|rule| (rule.decay_multiplier, id)))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    rows.into_iter().map(|row| row.1).collect()
}

#[cfg(test)]
mod tests;
