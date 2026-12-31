//! Firm good decay and byproduct handling.
//!
//! Split from mod.rs.

use super::Firm;
use crate::game::factuals::Factuals;
use crate::game::good::GoodTag;
use crate::game::util::HashMap;

impl Firm {
    pub fn decay_goods(&mut self, factuals: &Factuals) {
        self.decay_goods_priced(factuals, &|_| 1.0);
    }

    /// # Decay Goods Priced
    ///
    /// End-of-day decay for this firm's stock.
    ///
    /// `factuals` supplies each good and `price` values one, to rank storage
    /// cover. `used` returns to `quantity`, less
    /// the good's [`crate::game::good::Good::working_decay`] of it, its wear,
    /// or its decay rate when it has no wear, and none for an Exposure good
    /// with no wear. Then the aging part of
    /// `quantity` that was not used today decays by the good's rate, so a
    /// used unit wears and does not also rot. [`FirmPRow::fresh`]
    /// stays. [`GoodTag::Exposure`] skips decay while the good is owned.
    ///
    /// Storage comes first: any storage service good the firm holds, see
    /// [`crate::game::storage`], covers the aging stock it protects, most value
    /// at risk first, and a covered unit rots at the reduced rate. The cover is
    /// written to [`Self::storage_log`]. The service units themselves decay at
    /// their own rate like any other good.
    ///
    /// Byproducts are credited into `quantity`. [`FirmPRow::lost`] is the
    /// units that wore or rotted.
    pub fn decay_goods_priced(&mut self, factuals: &Factuals, price: &dyn Fn(usize) -> f64) {
        // First pass: units used today come back, and each good's aging pile is found.
        let mut nights: Vec<(usize, f64, f64)> = Vec::with_capacity(self.property.len());
        // Storage services on hand tonight: every held unit gives cover, the
        // fresh and the just bought alike. Only the rot of the service itself
        // spares the units made today.
        let mut services: Vec<(usize, f64)> = Vec::new();
        for (&good_id, row) in self.property.iter_mut() {
            debug_assert!(row.used.is_finite() && row.used >= 0.0);
            let good = factuals.find_good(good_id);
            // Units used today wear instead of rotting.
            let worn = row.used * good.working_decay();
            let returned = row.used - worn;
            if row.used > 0.0 {
                row.quantity += returned;
                row.used = 0.0;
            }

            debug_assert!(row.quantity.is_finite() && row.quantity >= 0.0);
            row.keep_fresh_inside();
            debug_assert!(row.fresh.is_finite() && row.fresh >= 0.0);
            debug_assert!(row.fresh <= row.quantity);
            // Fresh stock stays whole. Only the older pile rots.
            let aging = (row.quantity - row.fresh - returned).max(0.0);
            nights.push((good_id, worn, aging));
            if row.quantity > 0.0 && good.storage_rule().is_some() {
                services.push((good_id, row.quantity));
            }
        }
        // Storage cover, from any storage service held.
        let plan = if services.is_empty() {
            crate::game::storage::CoverPlan::default()
        } else {
            let aging: Vec<(usize, f64)> = nights.iter().map(|n| (n.0, n.2)).collect();
            crate::game::storage::plan_cover(&aging, &services, factuals, price)
        };
        let mut log = crate::game::storage::NightLog::default();
        let mut gains: HashMap<usize, f64> = HashMap::default();
        for (good_id, worn, aging) in nights {
            let Some(row) = self.property.get_mut(&good_id) else { continue };
            let good = factuals.find_good(good_id);
            let exposure = good.tags.contains(&GoodTag::Exposure);
            debug_assert!(good.decay_rate.is_finite() && good.decay_rate >= 0.0);
            let mut lost = worn;
            if !exposure && good.decay_rate > 0.0 && aging > 0.0 {
                let rotted = plan.rot(good_id, aging, good.decay_rate);
                row.quantity -= rotted;
                lost += rotted;
                let saved = plan.saved(good_id, aging, good.decay_rate);
                if saved > 0.0 {
                    log.saved_units += saved;
                    log.saved_value += saved * price(good_id).max(0.0);
                }
            }
            if lost > 0.0 {
                for (&byproduct, &ratio) in &good.decay_result {
                    debug_assert!(ratio.is_finite() && ratio >= 0.0);
                    if ratio > 0.0 && lost > 0.0 {
                        *gains.entry(byproduct).or_insert(0.0) += lost * ratio;
                    }
                }
            }
            row.lost = lost;
        }
        log.covered_units = plan.covered.keys().map(|&good| plan.covered_units(good)).sum();
        log.service_used = plan.used.values().sum();
        self.storage_log = log;

        for (good_id, amount) in gains {
            if amount == 0.0 {
                continue;
            }
            self.property.entry(good_id).or_default().quantity += amount;
        }
    }

}
