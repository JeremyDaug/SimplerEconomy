use std::collections::{BTreeMap, HashMap};

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::module::{AppliesTo, Module, Price, TaxKind};
use crate::game::pop::SellOffer;

/// # Nation
///
/// A Nation is the interface for players in the game. It is also the
/// government: an involuntary organization that can tax and spend.
///
/// V1 has one market and one nation. The ruler is a fixed pop (king and
/// court) that receives a share of collected taxes and does not migrate
/// on its own.
#[derive(Debug, Clone)]
pub struct Nation {
    pub id: usize,
    pub name: String,
    /// Coin and other goods held by the nation.
    pub property: BTreeMap<usize, f64>,
    /// Pluggable law and function modules (taxes, bans, etc.).
    pub modules: Vec<Module>,
    /// Pop id of the ruler (king + court). None until seeded.
    pub ruler: Option<usize>,
    /// Share of collected tax given to the ruler pop each day. `0..=1`.
    pub ruler_share: f64,
}

impl Nation {
    /// # New
    ///
    /// A nation with this id and name, holding nothing.
    pub fn new(id: usize, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            property: BTreeMap::new(),
            modules: Vec::new(),
            ruler: None,
            ruler_share: 0.1,
        }
    }

    /// # Holding
    ///
    /// Units of `good` held. A good never held is 0.
    pub fn holding(&self, good: usize) -> f64 {
        self.property.get(&good).copied().unwrap_or(0.0)
    }

    /// # Receive
    ///
    /// Adds `units` of `good`. `units` is finite and `>= 0`.
    pub fn receive(&mut self, good: usize, units: f64) {
        debug_assert!(units.is_finite() && units >= 0.0);
        if units > 0.0 {
            *self.property.entry(good).or_insert(0.0) += units;
        }
    }

    /// # Pay Out
    ///
    /// Removes up to `units` of `good`. Returns the units removed.
    pub fn pay_out(&mut self, good: usize, units: f64) -> f64 {
        debug_assert!(units.is_finite() && units >= 0.0);
        let Some(held) = self.property.get_mut(&good) else {
            return 0.0;
        };
        let take = units.min(*held).max(0.0);
        *held -= take;
        take
    }

    /// # Fill Tax Bags
    ///
    /// Walks the day's sales and adds owed tax to each seller's own bag.
    ///
    /// `sold` is `DealDay::sold`: (seller, good) -> (units, value).
    /// Only matching SalesTax modules contribute. The bag lives on the
    /// seller (pop or firm). Enforcement cost is recorded but not applied.
    /// `factuals` supplies goods so category matching can run.
    pub fn fill_tax_bags(
        &self,
        sold: &HashMap<(Actor, usize), (f64, f64)>,
        days_needs: f64,
        actors: &mut crate::game::actors::Actors,
        factuals: &Factuals,
    ) {
        for module in &self.modules {
            let Some((target, rate, kind, applies_to, _cost)) = module.sales_tax() else {
                continue;
            };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 {
                continue;
            }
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
                };
                if owed <= 0.0 {
                    continue;
                }
                match seller {
                    Actor::Pop(id) => {
                        if let Some(pop) = actors.pops.get_mut(&id) {
                            pop.pending_tax += owed;
                        }
                    }
                    Actor::Firm(id) => {
                        if let Some(firm) = actors.firms.get_mut(&id) {
                            firm.pending_tax += owed;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// # Collect Taxes
    ///
    /// Pulls coin from each seller's tax bag up to the amount in the bag.
    ///
    /// The collected coin goes into the nation's property. Partial
    /// collection is allowed (dodge hook). Returns the total coin
    /// collected. The ruler share is paid to the ruler pop when set.
    pub fn collect_taxes(&mut self, coin: usize, actors: &mut crate::game::actors::Actors) -> f64 {
        let mut collected = 0.0;
        // Collect from pops
        for pop in actors.pops.values_mut() {
            if pop.pending_tax <= 0.0 {
                continue;
            }
            let owed = pop.pending_tax;
            let paid = pop.pay_up_to(coin, owed);
            if paid > 0.0 {
                self.receive(coin, paid);
                collected += paid;
                pop.pending_tax = (owed - paid).max(0.0);
            }
        }
        // Collect from firms
        for firm in actors.firms.values_mut() {
            if firm.pending_tax <= 0.0 {
                continue;
            }
            let owed = firm.pending_tax;
            let paid = firm.release_good(coin, owed);
            if paid > 0.0 {
                self.receive(coin, paid);
                collected += paid;
                firm.pending_tax = (owed - paid).max(0.0);
            }
        }
        if let Some(ruler_id) = self.ruler {
            let cut = collected * self.ruler_share.clamp(0.0, 1.0);
            if cut > 0.0 {
                let paid = self.pay_out(coin, cut);
                if let Some(pop) = actors.pops.get_mut(&ruler_id) {
                    pop.receive_payment(coin, paid);
                }
            }
        }
        collected
    }

    /// # Early Market Day
    ///
    /// This nation's buy-first pass in `market`.
    ///
    /// `factuals` supplies the world. `offers` are the sell offers already
    /// posted. The pass is not written yet.
    pub fn early_market_day(&self, market: &Market, factuals: &Factuals, offers: &[SellOffer]) {
        let _ = (self, market, factuals, offers);
    }

    /// # Late Market Day
    ///
    /// This nation's buy-last pass in `market`.
    ///
    /// `factuals` supplies the world. `offers` are the sell offers already
    /// posted. The pass is not written yet.
    pub fn late_market_day(&self, market: &Market, factuals: &Factuals, offers: &[SellOffer]) {
        let _ = (self, market, factuals, offers);
    }
}
