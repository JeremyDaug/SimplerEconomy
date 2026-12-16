
use std::collections::BTreeMap;

use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::pop::SellOffer;

/// # Nation
///
/// A Nation is the interface for players in the game.
#[derive(Debug, Clone)]
pub struct Nation {
    pub id: usize,
    pub name: String,
    /// Coin and other goods held by the nation.
    pub property: BTreeMap<usize, f64>,
}

impl Nation {
    /// # New
    ///
    /// A nation with this id and name, holding nothing.
    pub fn new(id: usize, name: impl Into<String>) -> Self {
        Self { id, name: name.into(), property: BTreeMap::new() }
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
