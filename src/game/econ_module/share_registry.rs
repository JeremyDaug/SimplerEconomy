//! Share Registry economic module: keeps a firm's share register, manages its
//! public-listing stage, and buys clerical work for ongoing upkeep.
//!
//! A firm is listed on the stock exchange if and only if it holds a
//! [`ShareRegistry`] module. Dropping the module is delisting and requires the
//! two-thirds holder and premium buyout rules in [`crate::game::listing`].
//!
//! When the registry cannot meet all of its clerical work, the firm's daily
//! payouts to holders are scaled by its fulfillment; the rest stays with the
//! firm as cash. Stepping up to a higher retained stage is funded entirely by
//! the owner's own coin.
//!
//! The module's internal [`RegistryStage`] sets the minimum stake the owner
//! keeps: 80%, 60%, 40%, 20%, or 0%. At 0% the firm is a full public company
//! with no required owner, governed by the largest holder under the existing
//! control rules.

use crate::game::factuals::Factuals;
use crate::game::market::Market;

use super::bank::clerical_good;
use super::constants::{
    SHARE_REGISTRY_BASE_CLERICAL, SHARE_REGISTRY_CLERICAL_PER_HOLDER,
    SHARE_REGISTRY_OVERHEAD_PRICE_MULT, SHARE_REGISTRY_SETUP_CLERICAL,
};
use super::domestic_merchant::BuyOrder;

/// Feature key that unlocks building a Share Registry (stages 80% and 60%).
pub const SHARE_REGISTRY_FEATURE: &str = "econ_module:share_registry";

/// Feature key that unlocks the 40% and 20% Share Registry stages.
pub const SHARE_REGISTRY_STAGE40_FEATURE: &str = "share_registry:stage40";

/// Feature key that unlocks the 0% (full public company) Share Registry stage.
pub const SHARE_REGISTRY_STAGE0_FEATURE: &str = "share_registry:stage0";

/// # Registry Stage
///
/// The owner's retained stake stage inside a [`ShareRegistry`] module.
///
/// Ordered from most retained (80%) to full public company (0%). Firms move
/// one adjacent stage at a time with a cooldown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum RegistryStage {
    /// Capital drive: owner keeps 80%, firm offers 20% float.
    Retained80,
    /// Capital drive: owner keeps 60%, firm offers 40% float.
    Retained60,
    /// Publicly traded with owner keeping the largest block (40%).
    Retained40,
    /// Publicly traded with owner keeping a 20% anchor block.
    Retained20,
    /// Full public company: no required owner, largest holder(s) control it.
    Public0,
}

impl RegistryStage {
    /// Every stage from most retained (80%) to full public (0%).
    pub const ALL: [Self; 5] = [
        Self::Retained80,
        Self::Retained60,
        Self::Retained40,
        Self::Retained20,
        Self::Public0,
    ];

    /// # Retained Percent
    ///
    /// Minimum fraction of all shares kept by the owner at this stage.
    pub fn retained_percent(self) -> f64 {
        match self {
            Self::Retained80 => 0.80,
            Self::Retained60 => 0.60,
            Self::Retained40 => 0.40,
            Self::Retained20 => 0.20,
            Self::Public0 => 0.0,
        }
    }

    /// # Float Percent
    ///
    /// Target fraction of all shares released outside the owner's retained block.
    pub fn float_percent(self) -> f64 {
        (1.0 - self.retained_percent()).clamp(0.0, 1.0)
    }

    /// # Label
    ///
    /// Short percentage label for tables and summaries.
    pub fn label(self) -> &'static str {
        match self {
            Self::Retained80 => "80%",
            Self::Retained60 => "60%",
            Self::Retained40 => "40%",
            Self::Retained20 => "20%",
            Self::Public0 => "0%",
        }
    }

    /// # Feature Key
    ///
    /// Tech feature key required to enter or hold this stage.
    pub fn feature_key(self) -> &'static str {
        match self {
            Self::Retained80 | Self::Retained60 => SHARE_REGISTRY_FEATURE,
            Self::Retained40 | Self::Retained20 => SHARE_REGISTRY_STAGE40_FEATURE,
            Self::Public0 => SHARE_REGISTRY_STAGE0_FEATURE,
        }
    }

    /// # Step Index
    ///
    /// Zero-based position along the stage ladder (0 = 80%, 4 = 0%).
    pub fn step_index(self) -> usize {
        match self {
            Self::Retained80 => 0,
            Self::Retained60 => 1,
            Self::Retained40 => 2,
            Self::Retained20 => 3,
            Self::Public0 => 4,
        }
    }

    /// # Step Down
    ///
    /// Next more-public stage (lower retained stake), or `None` at 0%.
    pub fn step_down(self) -> Option<Self> {
        match self {
            Self::Retained80 => Some(Self::Retained60),
            Self::Retained60 => Some(Self::Retained40),
            Self::Retained40 => Some(Self::Retained20),
            Self::Retained20 => Some(Self::Public0),
            Self::Public0 => None,
        }
    }

    /// # Step Up
    ///
    /// Next more-retained stage (higher retained stake), or `None` at 80%.
    pub fn step_up(self) -> Option<Self> {
        match self {
            Self::Retained80 => None,
            Self::Retained60 => Some(Self::Retained80),
            Self::Retained40 => Some(Self::Retained60),
            Self::Retained20 => Some(Self::Retained40),
            Self::Public0 => Some(Self::Retained20),
        }
    }

    /// # Is Adjacent
    ///
    /// Whether `other` is exactly one step above or below `self`.
    pub fn is_adjacent(self, other: Self) -> bool {
        self.step_index().abs_diff(other.step_index()) == 1
    }

    /// # Requires Owner
    ///
    /// Whether this stage requires an owner holding a retained stake.
    /// False at 0% (a full public company).
    pub fn requires_owner(self) -> bool {
        self != Self::Public0
    }

    /// # Is Initial Stage
    ///
    /// Whether a firm may open a new Share Registry directly at this stage
    /// (the two capital-drive stages, 80% and 60%).
    pub fn is_initial_stage(self) -> bool {
        matches!(self, Self::Retained80 | Self::Retained60)
    }
}

/// # Share Registry
///
/// Economic module that keeps a firm's share register, tracks its public
/// stage and float, and buys clerical work for setup and ongoing upkeep.
#[derive(Debug, Clone)]
pub struct ShareRegistry {
    /// Current retained-stake stage.
    pub stage: RegistryStage,
    /// Day the module was built.
    pub listed_day: u64,
    /// First day the stage may change again.
    pub cooldown_until: u64,
    /// Treasury shares offered for sale as float.
    pub float_shares: f64,
    /// Number of outside holders with at least one share, refreshed daily.
    pub holder_count: usize,
    /// Remaining one-time setup clerical work to build the register.
    pub setup_clerical_remaining: f64,
    /// Fractional clerical work carried over between days.
    pub clerical_credit: f64,
    /// Coin spent on clerical work in today's market phase.
    pub overhead_paid_today: f64,
    /// Coin spent on clerical work on the last settled day.
    pub last_upkeep_coin: f64,
    /// Lifetime coin spent on registry clerical upkeep.
    pub total_upkeep_spent: f64,
    /// Share of today's clerical need that was met, in `[0, 1]`.
    pub fulfillment: f64,
}

impl ShareRegistry {
    /// # New
    ///
    /// Creates a Share Registry at `stage`, opened on `listed_day`, with its
    /// next stage change locked until `cooldown_until`.
    pub fn new(
        stage: RegistryStage,
        listed_day: u64,
        cooldown_until: u64,
        float_shares: f64,
        holder_count: usize,
        setup_clerical_remaining: f64,
    ) -> Self {
        Self {
            stage,
            listed_day,
            cooldown_until,
            float_shares: float_shares.max(0.0),
            holder_count,
            setup_clerical_remaining: setup_clerical_remaining.max(0.0),
            clerical_credit: 0.0,
            overhead_paid_today: 0.0,
            last_upkeep_coin: 0.0,
            total_upkeep_spent: 0.0,
            fulfillment: 1.0,
        }
    }

    /// # Default New
    ///
    /// A Share Registry starting at 80% retained on day 0 with default setup
    /// clerical cost.
    pub fn default_new() -> Self {
        Self::new(
            RegistryStage::Retained80,
            0,
            0,
            0.0,
            1,
            SHARE_REGISTRY_SETUP_CLERICAL,
        )
    }

    /// # Clerical For Holders
    ///
    /// Daily ongoing clerical work (units) needed for `holders` outside
    /// shareholders: base overhead plus a per-holder term.
    pub fn clerical_for_holders(holders: usize) -> f64 {
        SHARE_REGISTRY_BASE_CLERICAL + SHARE_REGISTRY_CLERICAL_PER_HOLDER * (holders as f64)
    }

    /// # Payout Scale
    ///
    /// The fraction of its daily payouts a listed firm pays to its holders:
    /// its clerical fulfillment clamped to 0..=1, with no floor. A non-finite
    /// fulfillment pays nothing. Returns that fraction.
    pub fn payout_scale(&self) -> f64 {
        if self.fulfillment.is_finite() {
            self.fulfillment.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// # Daily Clerical Need
    ///
    /// Ongoing daily clerical work (units) for the current holder count,
    /// excluding one-time setup work.
    pub fn daily_clerical_need(&self) -> f64 {
        Self::clerical_for_holders(self.holder_count)
    }

    /// # Overhead Need
    ///
    /// Total clerical work (units) needed today: ongoing upkeep plus any
    /// remaining one-time setup clerical work.
    pub fn overhead_need(&self) -> f64 {
        self.daily_clerical_need() + self.setup_clerical_remaining.max(0.0)
    }

    /// # Estimated Daily Upkeep Coin
    ///
    /// Market-price estimate of ongoing daily clerical upkeep in coin.
    /// Returns 0 when the world does not define `clerical_work`.
    pub fn estimated_daily_upkeep_coin(&self, market: &Market, factuals: &Factuals) -> f64 {
        let Some(good) = clerical_good(factuals) else { return 0.0 };
        let price = market.price(good);
        if !(price.is_finite() && price > 0.0) {
            return 0.0;
        }
        self.daily_clerical_need() * price
    }

    /// # Estimated Build Cost Coin
    ///
    /// Market-price estimate of the one-time clerical setup cost in coin.
    /// Returns 0 when the world does not define `clerical_work`.
    pub fn estimated_build_cost_coin(market: &Market, factuals: &Factuals) -> f64 {
        let Some(good) = clerical_good(factuals) else { return 0.0 };
        let price = market.price(good);
        if !(price.is_finite() && price > 0.0) {
            return 0.0;
        }
        SHARE_REGISTRY_SETUP_CLERICAL * price
    }

    /// # Overhead Orders
    ///
    /// Buy orders for clerical work in the market phase, whole units short of
    /// what the firm holds and the module's credit, up to half the firm's cash.
    pub fn overhead_orders(
        &self,
        cash: f64,
        market: &Market,
        factuals: &Factuals,
        held: &dyn Fn(usize) -> f64,
    ) -> Vec<BuyOrder> {
        let Some(good) = clerical_good(factuals) else { return Vec::new() };
        let max_price = market.price(good) * SHARE_REGISTRY_OVERHEAD_PRICE_MULT;
        if !(max_price.is_finite() && max_price > 0.0) {
            return Vec::new();
        }
        let budget = (cash * 0.5).max(0.0);
        let need = self.overhead_need();
        let have = held(good) + self.clerical_credit;
        let short = (need - have).max(0.0).ceil();
        let units = short.min((budget / max_price).floor());
        if units < 1.0 {
            return Vec::new();
        }
        vec![BuyOrder { good, max_price, units }]
    }

    /// # Record Overhead Buy
    ///
    /// Books coin paid for clerical work in today's market phase.
    pub fn record_overhead_buy(&mut self, paid: f64) {
        if paid.is_finite() && paid > 0.0 {
            self.overhead_paid_today += paid;
        }
    }

    /// # Settle Overhead
    ///
    /// Consumes clerical work from `supplied` plus carried credit to pay down
    /// setup work and today's ongoing upkeep, and updates fulfillment and coin
    /// spend books.
    pub fn settle_overhead(&mut self, supplied: f64) {
        let paid = std::mem::take(&mut self.overhead_paid_today);
        self.last_upkeep_coin = paid;
        self.total_upkeep_spent += paid;

        let mut pool = self.clerical_credit + supplied.max(0.0);
        if self.setup_clerical_remaining > 0.0 {
            let used = pool.min(self.setup_clerical_remaining);
            self.setup_clerical_remaining = (self.setup_clerical_remaining - used).max(0.0);
            pool -= used;
        }
        let daily = self.daily_clerical_need();
        if daily > 1e-9 {
            let used = pool.min(daily);
            self.fulfillment = (used / daily).clamp(0.0, 1.0);
            pool -= used;
        } else {
            self.fulfillment = 1.0;
        }
        self.clerical_credit = pool.max(0.0);
    }

    /// # Summary
    ///
    /// One-line status summary for logs and UI.
    pub fn summary(&self) -> String {
        format!(
            "stage {} (float {:.0}, holders {}, upkeep {:.2}/day, clerical {:.2}/day, next change d{})",
            self.stage.label(),
            self.float_shares,
            self.holder_count,
            self.last_upkeep_coin,
            self.daily_clerical_need(),
            self.cooldown_until,
        )
    }

    /// # Should Close
    ///
    /// A Share Registry never auto-closes in `review_econ_modules`; dropping
    /// it is delisting and goes through the buyout gate.
    pub fn should_close(&self) -> bool {
        false
    }

    /// # Reserve Need
    ///
    /// Working capital held back for registry clerical upkeep (3 days of
    /// estimated upkeep plus any remaining setup cost).
    pub fn reserve_need(&self, cash: f64, market: &Market, factuals: &Factuals) -> f64 {
        let Some(good) = clerical_good(factuals) else { return 0.0 };
        let price = market.price(good);
        if !(price.is_finite() && price > 0.0) {
            return 0.0;
        }
        let need = (self.daily_clerical_need() * 3.0 + self.setup_clerical_remaining) * price;
        need.max(0.0).min(cash.max(0.0))
    }
}
