//! Property rows, the demographic row, and the pop's records.

use crate::game::household::Household;

/// Demographic breakdown of a pop (one row for now).
#[derive(Debug, Clone, Copy)]
pub struct DemoRow {
    /// Living household block (count, average composition, sex, labor, partnership).
    pub household: Household,
    /// Species ID. `0` is the default human.
    pub species: usize,
    /// Culture ID. `0` means none.
    pub culture: usize,
}

/// # Pop Property Row
/// 
/// Per-good property ledger for a pop.
/// 
/// Covers general property information.
/// Does not include currency savings, which are tracked separately and are removed from here
/// once they are saved.
#[derive(Debug, Clone, Copy, Default)]
pub struct PopPRow {
    // Budgeting values
    /// Total amount currently owned.
    pub quantity: f64,
    /// Units earmarked for today's uses.
    pub reserved: f64,

    // Desire Values
    /// Fresh units inside `quantity`.
    ///
    /// [`crate::game::pop::Pop::decay_goods`] leaves this portion in place.
    /// [`crate::game::pop::Pop::record_keeping`] clears it after that.
    pub fresh: f64,
    /// Units lost to rot tonight.
    ///
    /// [`crate::game::pop::Pop::decay_goods`] writes this.
    /// [`crate::game::pop::Pop::record_keeping`] clears it.
    pub lost: f64,
    /// Consumed today. Removed from `quantity` when recorded.
    pub consumed: f64,

    // Process values
    /// Units a process put out today.
    pub produced: f64,
    /// Units sold today.
    ///
    /// A completed sale adds to this. [`crate::game::pop::Pop::record_keeping`]
    /// leaves it so planning can read the day. The next market day clears
    /// it before the new sales.
    pub sold: f64,
    /// Units a process destroyed today. Capital set aside is `used`, not this.
    ///
    /// [`crate::game::pop::Pop::record_keeping`] clears it.
    pub spent: f64,
    /// Used and not destroyed. Returned to `quantity` at day end, then decayed.
    pub used: f64,
    /// Units subsistence made today. Also counted in `produced`.
    ///
    /// [`crate::game::pop::Pop::record_keeping`] clears it.
    pub subsisted: f64,
    /// Units worn off capital and used goods tonight. Also counted in `lost`.
    ///
    /// [`crate::game::pop::Pop::decay_goods`] writes this.
    /// [`crate::game::pop::Pop::record_keeping`] clears it.
    pub worn: f64,

    // Realized values
    /// Average units a day sold or put to use: `consumed`, `spent` and
    /// `worn`.
    ///
    /// `None` until [`crate::game::pop::Pop::record_keeping`] records a
    /// day.
    pub use_trend: Option<f64>,
    /// Average units a day lost to rot, the part of `lost` not `worn`.
    ///
    /// `None` until [`crate::game::pop::Pop::record_keeping`] records a
    /// day.
    pub rot_trend: Option<f64>,
}

/// Records kept on a pop.
///
/// `satisfaction` is the sum of desire satisfaction. `owner_pay` is what
/// the pop's firm shares paid it on the last market day.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PopRecords {
    /// The total satisfaction for the pop.
    ///
    /// This value should never be negative, but may be +inf.
    ///
    /// If it is +inf, then the pop has no desires and is always satisfied.
    pub satisfaction: f64,
    /// Abstract value received as owner wage and dividend on the last
    /// market day. [`crate::game::market::Market::pay_owners`] writes it.
    pub owner_pay: f64,
    /// Rolling profit per hour of owner time, for the leisure comparison.
    ///
    /// [`crate::game::market::Market::pay_owners`] moves it toward today's
    /// owner pay per hour of time, so one fat day does not reprice leisure.
    pub leisure_rate: f64,
    /// Households gained, or lost if negative, to births and deaths in the
    /// last [`crate::game::pop::Pop::growth_phase`].
    ///
    /// [`crate::game::pop::Pop::rescale`] overwrites the stored pre-growth
    /// population, so this is the record the visualizer reads.
    /// [`crate::game::pop::Pop::split_off`] shares it by household share.
    pub growth_households: f64,
    /// Value of the savings target the last shop walk was working toward, in
    /// the principal currency: days of basic desires times what a day costs.
    ///
    /// [`crate::game::pop::Pop`]'s shop walk writes it each time it checks a
    /// savings phase, so it holds the last phase the walk reached. It is 0
    /// when the walk stopped before any savings phase. It is a record only;
    /// no decision reads it. The visualizer shows it beside coin held.
    pub save_target: f64,
}

impl DemoRow {
    /// # Total Population
    ///
    /// People in this row, from [`Household::total_count`].
    pub fn total_population(&self) -> f64 {
        self.household.total_count()
    }

    /// # Adult Pop
    ///
    /// Adults in this row, from [`Household::total_adults`].
    pub fn adult_pop(&self) -> f64 {
        self.household.total_adults()
    }

    /// # Elder Pop
    ///
    /// Elders in this row, from [`Household::total_elders`].
    pub fn elder_pop(&self) -> f64 {
        self.household.total_elders()
    }

    /// # Children Pop
    ///
    /// Children in this row, from [`Household::total_children`].
    pub fn children_pop(&self) -> f64 {
        self.household.total_children()
    }

    /// # Labor
    ///
    /// Labor in this row, from [`Household::total_labor`].
    pub fn labor(&self) -> f64 {
        self.household.total_labor()
    }
}

/// # Add Trends
///
/// Sum of two daily averages, either of which may not have started.
///
/// Two `None` stay `None`. Otherwise a missing side counts as 0. Returns
/// that sum.
fn add_trends(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
    }
}

impl PopPRow {
    /// # New
    ///
    /// A row with this quantity and every other ledger at 0.
    pub fn new(quantity: f64) -> Self {
        Self {
            quantity,
            ..Self::default()
        }
    }

    /// # Holding
    ///
    /// Units held in this row: `quantity` plus capital tied up in `used`.
    /// Returns that sum.
    pub fn holding(&self) -> f64 {
        self.quantity + self.used
    }

    /// # Absorb
    ///
    /// Adds every field of `other` onto this row.
    ///
    /// Stock, earmarks, fresh units, capital in use, and today's records
    /// all add, so the day's flows stay on the books.
    pub fn absorb(&mut self, other: &PopPRow) {
        self.quantity += other.quantity;
        self.reserved += other.reserved;
        self.fresh += other.fresh;
        self.lost += other.lost;
        self.consumed += other.consumed;
        self.produced += other.produced;
        self.sold += other.sold;
        self.spent += other.spent;
        self.used += other.used;
        self.subsisted += other.subsisted;
        self.worn += other.worn;
        self.use_trend = add_trends(self.use_trend, other.use_trend);
        self.rot_trend = add_trends(self.rot_trend, other.rot_trend);
    }

    /// # Realized Share
    ///
    /// Share of this good's units that leave as a sale or a use rather than
    /// rot.
    ///
    /// [`Self::use_trend`] over it plus [`Self::rot_trend`]. Units still in
    /// stock are in neither, so they count once they sell, are used, or
    /// rot. A row with no units leaving yet returns 1. Returns that share,
    /// from 0 to 1.
    pub fn realized_share(&self) -> f64 {
        let realized = self.use_trend.unwrap_or(0.0);
        let rotted = self.rot_trend.unwrap_or(0.0);
        debug_assert!(realized.is_finite() && realized >= 0.0);
        debug_assert!(rotted.is_finite() && rotted >= 0.0);
        let total = realized + rotted;
        if total <= 1e-12 {
            return 1.0;
        }
        (realized / total).clamp(0.0, 1.0)
    }

    /// # With Reserve
    ///
    /// Sets units earmarked and returns this row.
    pub fn with_reserve(mut self, reserve: f64) -> Self {
        self.reserved = reserve;
        self
    }

    /// # With Fresh
    ///
    /// Sets fresh units and returns this row.
    pub fn with_fresh(mut self, fresh: f64) -> Self {
        self.fresh = fresh;
        self
    }

    /// # With Lost
    ///
    /// Sets units lost and returns this row.
    pub fn with_lost(mut self, lost: f64) -> Self {
        self.lost = lost;
        self
    }

    /// # With Consumed
    ///
    /// Sets units consumed and returns this row.
    pub fn with_consumed(mut self, consumed: f64) -> Self {
        self.consumed = consumed;
        self
    }

    /// # With Produced
    ///
    /// Sets units produced and returns this row.
    pub fn with_produced(mut self, produced: f64) -> Self {
        self.produced = produced;
        self
    }

    /// # With Sold
    ///
    /// Sets units sold and returns this row.
    pub fn with_sold(mut self, sold: f64) -> Self {
        self.sold = sold;
        self
    }

    /// # With Spent
    ///
    /// Sets units spent and returns this row.
    pub fn with_spent(mut self, spent: f64) -> Self {
        self.spent = spent;
        self
    }

    /// # With Used
    ///
    /// Sets units used and returns this row.
    pub fn with_used(mut self, used: f64) -> Self {
        self.used = used;
        self
    }

    /// # Available
    ///
    /// On-hand units not earmarked.
    ///
    /// `quantity` and `reserved` are finite, and `quantity` is at least
    /// `reserved`. A deficit under `1e-6` is treated as nothing left.
    pub fn available(&self) -> f64 {
        debug_assert!(self.quantity.is_finite() && self.reserved.is_finite());
        let left = self.quantity - self.reserved;
        if left < 0.0 {
            debug_assert!(
                left > -1e-6,
                "quantity {} reserved {}",
                self.quantity,
                self.reserved
            );
            return 0.0;
        }
        left
    }

    /// # Spend Aged First
    ///
    /// Consumes our goods, spending old before fresh.
    ///
    /// A zero amount changes nothing. `fresh` is a portion of `quantity`,
    /// and `units` is no greater than `quantity`.
    pub fn spend_aged_first(&mut self, units: f64) {
        debug_assert!(units.is_finite() && units >= 0.0);
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite());
        self.keep_fresh_inside();
        debug_assert!(self.fresh >= 0.0);
        debug_assert!(self.fresh <= self.quantity);
        debug_assert!(units <= self.quantity);
        if units == 0.0 {
            return;
        }
        let aged = self.quantity - self.fresh;
        let from_fresh = (units - aged).max(0.0);
        self.fresh -= from_fresh;
        self.keep_fresh_inside();
    }

    /// # Keep Fresh Inside
    ///
    /// Pulls `fresh` back into `0..=quantity` when it sits a scrap outside.
    ///
    /// A spend can leave `fresh` just under 0, or just over `quantity` once
    /// the units have left the pile. A gap of `1e-6` or more is left in
    /// place. A smaller gap is stored on the bound it crossed.
    pub fn keep_fresh_inside(&mut self) {
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite());
        if self.fresh < 0.0 {
            debug_assert!(
                self.fresh > -1e-6,
                "fresh {} quantity {}",
                self.fresh,
                self.quantity
            );
            self.fresh = 0.0;
        } else if self.fresh > self.quantity {
            debug_assert!(
                self.fresh - self.quantity < 1e-6,
                "fresh {} quantity {}",
                self.fresh,
                self.quantity
            );
            self.fresh = self.quantity;
        }
    }

    /// # Fresh Share
    ///
    /// Fraction of `quantity` that is fresh.
    ///
    /// `fresh` is a portion of `quantity`. Returns `0` when `quantity` is `0`.
    pub fn fresh_share(&self) -> f64 {
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite() && self.fresh >= 0.0);
        debug_assert!(self.fresh <= self.quantity);
        if self.quantity == 0.0 {
            return 0.0;
        }
        self.fresh / self.quantity
    }
}
