//! Border laws: tariffs, subventions, sales bans and monopoly charters.

#[cfg(doc)]
use crate::game::module::Module;

use super::Nation;
#[cfg(doc)]
use super::NationDay;
use super::constants::{MAX_BORDER_RATE, MIN_LAW_EFFECTIVENESS};

impl Nation {
    /// # Tariff Rates
    ///
    /// The shares of external value the border takes on `good`, as
    /// `(import, export)`.
    ///
    /// Each [`Module::Tariff`] that covers `good` (its own good, or every
    /// tradeable good) adds its rate, scaled by the module's administrative
    /// effectiveness, to the directions it hits. A module below 25%
    /// effectiveness collects nothing, as a ban or charter does. `categories`
    /// is unused for now and kept for category targets. Each direction is held
    /// to 0.9. Returns the two shares.
    pub fn tariff_rates(&self, good: usize, categories: &[String]) -> (f64, f64) {
        let _ = categories;
        let mut import = 0.0;
        let mut export = 0.0;
        for (idx, module) in self.modules.iter().enumerate() {
            let Some((target, rate, imports, exports)) = module.tariff() else {
                continue;
            };
            if target.is_some_and(|g| g != good) {
                continue;
            }
            let eff = self.module_effectiveness(idx);
            if eff < MIN_LAW_EFFECTIVENESS || rate <= 0.0 {
                continue;
            }
            if imports {
                import += rate * eff;
            }
            if exports {
                export += rate * eff;
            }
        }
        (import.min(MAX_BORDER_RATE), export.min(MAX_BORDER_RATE))
    }

    /// # Receive Tariff
    ///
    /// Takes `amount` coin of tariff paid on `good` into the treasury.
    ///
    /// The coin is added to the treasury and to
    /// [`NationDay::tariff_collected`]. Revenue is split over the tariff
    /// modules that cover the good and the direction, by their effective
    /// rates, onto each module's `today_revenue`, so the nation's EMAs and
    /// admin allocation see what a tariff earns. Nothing is done for an
    /// amount that is not above 0.
    pub fn receive_tariff(&mut self, coin: usize, good: usize, categories: &[String], import: bool, amount: f64) {
        let _ = categories;
        if !(amount > 0.0) {
            return;
        }
        self.ensure_module_stats();
        self.receive(coin, amount);
        self.last_day.tariff_collected += amount;
        let mut shares: Vec<(usize, f64)> = Vec::new();
        for (idx, module) in self.modules.iter().enumerate() {
            let Some((target, rate, imports, exports)) = module.tariff() else {
                continue;
            };
            if target.is_some_and(|g| g != good) || !(if import { imports } else { exports }) {
                continue;
            }
            let weight = rate * self.module_effectiveness(idx);
            if weight > 0.0 {
                shares.push((idx, weight));
            }
        }
        let total: f64 = shares.iter().map(|(_, w)| w).sum();
        if total > 0.0 {
            for (idx, weight) in shares {
                self.module_stats[idx].today_revenue += amount * weight / total;
            }
        }
    }

    /// # Subvention Rates
    ///
    /// The shares of external value the treasury pays on `good`, as
    /// `(import, export)`: the mirror of [`Self::tariff_rates`].
    ///
    /// Each [`Module::Subvention`] that covers `good` adds its rate, scaled by the
    /// module's administrative effectiveness, to the directions it pays. A
    /// module below 25% effectiveness pays nothing. Each direction is held to
    /// 0.9, so a landed cost can never go below a tenth of the external price.
    pub fn subvention_rates(&self, good: usize, categories: &[String]) -> (f64, f64) {
        let _ = categories;
        let mut import = 0.0;
        let mut export = 0.0;
        for (idx, module) in self.modules.iter().enumerate() {
            let Some((target, rate, imports, exports)) = module.subvention() else {
                continue;
            };
            if target.is_some_and(|g| g != good) {
                continue;
            }
            let eff = self.module_effectiveness(idx);
            if eff < MIN_LAW_EFFECTIVENESS || rate <= 0.0 {
                continue;
            }
            if imports {
                import += rate * eff;
            }
            if exports {
                export += rate * eff;
            }
        }
        (import.min(MAX_BORDER_RATE), export.min(MAX_BORDER_RATE))
    }

    /// # Pay Subvention
    ///
    /// Pays up to `amount` coin of subvention on `good` out of the treasury.
    ///
    /// Only the coin the treasury holds is paid: nothing is printed and the
    /// treasury never goes below 0. The coin leaves the treasury, goes onto
    /// [`NationDay::subvention_paid`], and is charged to the subvention modules that
    /// cover the good and the direction, split by their effective rates, onto
    /// each module's `today_cost`. Returns the coin paid, which the caller hands
    /// to the trader.
    pub fn pay_subvention(&mut self, coin: usize, good: usize, categories: &[String], import: bool, amount: f64) -> f64 {
        let _ = categories;
        if !(amount > 0.0) {
            return 0.0;
        }
        self.ensure_module_stats();
        let paid = self.pay_out(coin, amount);
        if !(paid > 0.0) {
            return 0.0;
        }
        self.last_day.subvention_paid += paid;
        let mut shares: Vec<(usize, f64)> = Vec::new();
        for (idx, module) in self.modules.iter().enumerate() {
            let Some((target, rate, imports, exports)) = module.subvention() else {
                continue;
            };
            if target.is_some_and(|g| g != good) || !(if import { imports } else { exports }) {
                continue;
            }
            let weight = rate * self.module_effectiveness(idx);
            if weight > 0.0 {
                shares.push((idx, weight));
            }
        }
        let total: f64 = shares.iter().map(|(_, w)| w).sum();
        if total > 0.0 {
            for (idx, weight) in shares {
                self.module_stats[idx].today_cost += paid * weight / total;
            }
        }
        paid
    }

    /// # May Sell
    ///
    /// Whether `seller` is allowed to sell `good`.
    ///
    /// True if no charter or monopoly covers the good, or if the seller
    /// holds the charter / is the monopoly holder. False otherwise.
    pub fn may_sell(&self, seller: crate::game::actor::Actor, good: usize, categories: &[String]) -> bool {
        self.may_sell_with_ownership(seller, good, categories, None)
    }

    /// Like may_sell, but a charter or monopoly charter held by a firm also covers
    /// that firm's child/subfirm descendants and, for an Association, Guild, or
    /// Trust, its member firms and their children (see
    /// OwnershipGraph::charter_covered_firms).
    pub fn may_sell_with_ownership(
        &self,
        seller: crate::game::actor::Actor,
        good: usize,
        categories: &[String],
        graph: Option<&crate::game::ownership_graph::OwnershipGraph>,
    ) -> bool {
        let covered = |holder: crate::game::actor::Actor| {
            holder == seller || graph.is_some_and(|g| g.charter_covers(holder, seller))
        };
        for (idx, module) in self.modules.iter().enumerate() {
            if self.module_effectiveness(idx) < MIN_LAW_EFFECTIVENESS {
                continue;
            }
            if let Some((target, holders)) = module.charter() {
                if target.matches(good, categories) && !holders.iter().any(|&h| covered(h)) {
                    return false;
                }
            }
            if let Some((target, holder)) = module.monopoly_charter() {
                if target.matches(good, categories) && !covered(holder) {
                    return false;
                }
            }
        }
        true
    }

    /// # Is Chartered
    ///
    /// Whether any Charter or MonopolyCharter module on this nation covers
    /// `good` with the given categories. Used when evaluating whether an
    /// unchartered new firm may be founded for that good.
    pub fn is_chartered(&self, good: usize, categories: &[String]) -> bool {
        self.modules.iter().any(|module| {
            module.charter().is_some_and(|(target, _)| target.matches(good, categories))
                || module.monopoly_charter().is_some_and(|(target, _)| target.matches(good, categories))
        })
    }

    /// # Is Banned
    ///
    /// Whether any Ban module on this nation matches `good` with the given
    /// categories. Used to drop offers before they reach the open market.
    pub fn is_banned(&self, good: usize, categories: &[String]) -> bool {
        self.modules.iter().enumerate().any(|(idx, module)| {
            self.module_effectiveness(idx) >= MIN_LAW_EFFECTIVENESS
                && module.ban().is_some_and(|(target, _)| target.matches(good, categories))
        })
    }
}
