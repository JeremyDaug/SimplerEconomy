//! Price and AMV helpers for a market.
//!
//! Extracted so the main market file stays smaller. Methods live in a
//! separate `impl Market`.

use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
use crate::game::good::TIME;
use crate::game::market::{opening_price, time_cost, Market};

impl Market {
    pub fn stored_amv(&self, good: usize) -> Option<f64> {
        let amv = self.amv.get(&good).copied()?;
        debug_assert!(amv.is_finite() && amv > 0.0, "amv must be > 0");
        Some(amv)
    }

    /// # Set Amv
    ///
    /// Stores `amv` as the abstract market value of one unit of `good`.
    ///
    /// `amv` must be finite and above 0.
    pub fn set_amv(&mut self, good: usize, amv: f64) {
        debug_assert!(amv.is_finite() && amv > 0.0, "amv must be > 0");
        self.amv.insert(good, amv);
    }

    /// # Priced Goods
    ///
    /// Goods with a stored abstract market value, lowest id first.
    ///
    /// Returns those ids.
    pub fn priced_goods(&self) -> Vec<usize> {
        let mut ids: Vec<usize> = self.amv.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// # Is Currency
    ///
    /// Whether `good` is a currency here.
    ///
    /// A currency is tagged money in `factuals` and is on this market's
    /// currency list. A money good the market does not take is traded like
    /// any other good. Returns that check.
    pub fn is_currency(&self, factuals: &Factuals, good: usize) -> bool {
        factuals.is_money(good) && self.currencies.contains(&good)
    }

    /// # Price
    ///
    /// The abstract market value of one unit of `good`.
    ///
    /// The principal currency costs 1. Time costs [`Self::time_price`]. A
    /// stored value is that value. Any other good costs one unit of time.
    /// Returns that value.
    pub fn price(&self, good: usize) -> f64 {
        self.live_price(good)
    }

    /// # Subsistence Price
    ///
    /// The price subsistence values `good` at: its slow index,
    /// [`crate::game::market::MarketGood::subsistence_price`], or its
    /// [`Self::price`] before the index has a value. The principal
    /// currency and time take their price. Returns that.
    pub fn subsistence_price(&self, good: usize) -> f64 {
        if self.principal() == Some(good) || good == TIME {
            return self.live_price(good);
        }
        self.goods
            .get(&good)
            .map(|row| row.subsistence_price)
            .filter(|price| price.is_finite() && *price > 0.0)
            .unwrap_or_else(|| self.live_price(good))
    }

    /// # Live Price
    ///
    /// The body of [`Self::price`].
    fn live_price(&self, good: usize) -> f64 {
        if self.principal() == Some(good) {
            return 1.0;
        }
        if good == TIME {
            return self.time_price;
        }
        self.stored_amv(good).unwrap_or(self.time_price)
    }

    /// # Reference Price
    ///
    /// The value to budget a good's purchases at.
    ///
    /// The higher of [`Self::price`] and the good's
    /// [`MarketGood::recent_price`], so a price that is falling does not
    /// shrink a budget at once. The principal currency, time, and a good with
    /// no recent price read [`Self::price`]. Returns that value.
    pub fn reference_price(&self, good: usize) -> f64 {
        let price = self.price(good);
        if self.principal() == Some(good) || good == TIME {
            return price;
        }
        self.goods.get(&good).map_or(price, |row| price.max(row.recent_price))
    }

    /// # Principal
    ///
    /// The currency every price on this market is counted in.
    ///
    /// The first tender good is the principal. Its value is fixed at 1.
    /// Returns that good, or `None` when the market has no tender.
    pub fn principal(&self) -> Option<usize> {
        self.currencies.first().copied()
    }

    /// # Anchor Prices
    ///
    /// Counts this market's prices in its principal currency, once.
    ///
    /// `factuals` supplies the processes. A market with no principal, or
    /// whose principal already has a stored value, is left as it is. The
    /// principal's cost in time is [`time_cost`], and its value in time is
    /// [`opening_price`] of that cost. [`Self::time_price`] becomes 1 over
    /// that value, and every stored value is multiplied by it. A principal
    /// that no process makes leaves time at 1. The principal's stored value
    /// becomes 1.
    pub fn anchor_prices(&mut self, factuals: &Factuals) {
        let Some(principal) = self.principal() else {
            return;
        };
        if self.stored_amv(principal).is_some() {
            return;
        }
        let mut visiting = Vec::new();
        let worth = opening_price(
            time_cost(self, factuals, principal, &mut visiting),
            1.0,
            factuals.config.market.cost_margin,
        );
        debug_assert!(worth.is_finite() && worth > 0.0);
        self.time_price = 1.0 / worth;
        for amv in self.amv.values_mut() {
            *amv = (*amv * self.time_price).max(MIN_PRICE);
        }
        self.amv.insert(principal, 1.0);
    }
}
