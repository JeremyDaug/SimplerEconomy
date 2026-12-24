//! Firm property: holding, receive, release, and day records.
//!
//! Split from mod.rs.

use super::Firm;
use super::FirmPRow;

impl Firm {
    pub fn holding(&self, good: usize) -> f64 {
        self.property.get(&good).map(FirmPRow::holding).unwrap_or(0.0)
    }

    /// # Reset Day
    ///
    /// Clears yesterday's fresh marker and yesterday's production record.
    ///
    /// `fresh` and `produced` on every property row are set to 0. Quantity
    /// stays, so those units can rot on the coming night.
    pub fn reset_day(&mut self) {
        for row in self.property.values_mut() {
            row.fresh = 0.0;
            row.produced = 0.0;
        }
    }

    /// # Clear Property Records
    ///
    /// Zeros today's consumed counter. Leaves stock, `fresh`, and `produced`.
    pub fn clear_property_records(&mut self) {
        for row in self.property.values_mut() {
            row.consumed = 0.0;
        }
    }

    /// # Receive Good
    ///
    /// Adds `units` of `good` that this firm was given, such as research
    /// from an institution.
    ///
    /// `quantity` gains `units`. `fresh` and `produced` stay put, because
    /// this firm did not make the units. `units` is finite and `>= 0`.
    pub fn receive_good(&mut self, good: usize, units: f64) {
        debug_assert!(units.is_finite() && units >= 0.0);
        if units <= 0.0 {
            return;
        }
        self.property.entry(good).or_default().quantity += units;
    }

    /// # Release Good
    ///
    /// Removes up to `units` of `good` from on-hand stock.
    ///
    /// Old units go before fresh. `reserve` falls by the units that left,
    /// and not below 0. A missing good releases nothing. Returns the units
    /// removed.
    pub fn release_good(&mut self, good: usize, units: f64) -> f64 {
        debug_assert!(units.is_finite() && units >= 0.0);
        if units <= 0.0 {
            return 0.0;
        }
        let Some(row) = self.property.get_mut(&good) else {
            return 0.0;
        };
        let take = units.min(row.quantity).max(0.0);
        if take == 0.0 {
            return 0.0;
        }
        row.spend_aged_first(take);
        row.quantity -= take;
        row.reserve = (row.reserve - take).max(0.0);
        take
    }

    /// # Take Good
    ///
    /// Removes this good's row and returns the on-hand quantity.
    ///
    /// `fresh` is a portion of that quantity, so it is not added again.
    /// A missing good returns 0.
    pub fn take_good(&mut self, good: usize) -> f64 {
        self.property
            .remove(&good)
            .map(|row| row.quantity)
            .unwrap_or(0.0)
    }

    /// # Clear Sold
    ///
    /// Sets every property row's `sold` back to 0.
    ///
    /// The market day calls this before the new offers are posted.
    pub(crate) fn clear_sold(&mut self) {
        self.day_offered.clear();
        self.day_sought.clear();
        self.day_bought.clear();
        for row in self.property.values_mut() {
            row.sold = 0.0;
        }
    }

    /// # Note Sought
    ///
    /// Adds `amount` to today's bid for `good`.
    pub(crate) fn note_sought(&mut self, good: usize, amount: f64) {
        if amount > 0.0 {
            *self.day_sought.entry(good).or_insert(0.0) += amount;
        }
    }

    /// # Note Bought
    ///
    /// Adds `amount` to today's purchases of `good`.
    pub(crate) fn note_bought(&mut self, good: usize, amount: f64) {
        if amount > 0.0 {
            *self.day_bought.entry(good).or_insert(0.0) += amount;
        }
    }

}
