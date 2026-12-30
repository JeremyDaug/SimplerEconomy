//! The border merchant: a trader across the border, as an economic module.
//!
//! A border merchant has no production line. It spends its coin on port
//! handling, crew, tariffs and the goods themselves, and the day's border
//! trade is run for every merchant at once by
//! [`crate::game::trade::run_trade_phase`], ahead of the shops. That phase
//! needs the external market, the docks, the tariff and the coin ledger together,
//! so the module does not trade through the domestic market phase, see
//! [`super::EconomicModule::trades_on_market`]. What the module owns is the
//! merchant's *books* and its life: lifetime units moved, the idle streak, and
//! the rule that winds the merchant up, see [`BorderMerchant::should_close`].
//!
//! The transient foreign trader carries a [`BorderMerchant`] with
//! [`BorderMerchant::foreign`] set. It has no owners and works on coin paid in
//! from the border, so it never closes and needs no reserve.
//!
//! # Founding
//!
//! A border merchant is scored beside the processes and the other modules,
//! see [`BorderMerchant::founding_terms`]: it needs trade on, a profitable
//! opportunity and a first batch to fund, and there are never more live local
//! merchants than opportunities, at most [`MAX_MERCHANTS`].

use super::domestic_merchant::FoundingTerms;
use crate::game::market::Market;

/// Most local border merchants alive at once, however many opportunities the
/// day shows.
pub const MAX_MERCHANTS: usize = 6;

/// # Border Merchant
///
/// What marks a [`crate::game::firm::Firm`] as a trader across the border, and
/// the books it keeps. Also exported as [`crate::game::trade::Merchant`].
///
/// A merchant has no production line. It spends its coin on port handling,
/// crew, tariffs and the goods themselves, see
/// [`crate::game::trade::run_trade_phase`].
#[derive(Debug, Clone, PartialEq)]
pub struct BorderMerchant {
    /// True for the transient foreign trader, which has no owners and works
    /// on coin paid in from the border.
    pub foreign: bool,
    /// Whether this border merchant trades today.
    pub enabled: bool,
    /// Optional per-trade coin budget cap. `None` uses the firm's available cash.
    pub capital_budget: Option<f64>,
    /// Optional whitelist of good ids this merchant may trade. Empty allows all.
    pub allowed_goods: Vec<usize>,
    /// Units imported on the most recent trade phase.
    pub day_imported: f64,
    /// Units exported on the most recent trade phase.
    pub day_exported: f64,
    /// Days in a row this merchant traded nothing and held no stock.
    pub idle_days: u32,
    /// Idle days after which this merchant winds up. 0 means never. The trade
    /// phase sets it each day from `external_market.merchant_idle_days`, and a
    /// merchant founded in a market with trade on starts with it.
    pub idle_limit: u32,
    /// Units this merchant has imported, over its life.
    pub imported: f64,
    /// Units this merchant has exported, over its life.
    pub exported: f64,
}

impl Default for BorderMerchant {
    fn default() -> Self {
        Self {
            foreign: false,
            enabled: true,
            capital_budget: None,
            allowed_goods: Vec::new(),
            day_imported: 0.0,
            day_exported: 0.0,
            idle_days: 0,
            idle_limit: 0,
            imported: 0.0,
            exported: 0.0,
        }
    }
}

impl BorderMerchant {
    /// # New
    ///
    /// A local border merchant with no history that winds up after
    /// `idle_limit` idle days, 0 for never.
    pub fn new(idle_limit: u32) -> Self {
        Self { idle_limit, ..Self::default() }
    }

    /// # New Foreign
    ///
    /// The foreign trader's merchant mark, with no history.
    pub fn new_foreign() -> Self {
        Self { foreign: true, ..Self::default() }
    }

    /// # Traded
    ///
    /// Units this merchant has moved over its life, imported plus exported.
    pub fn traded(&self) -> f64 {
        self.imported + self.exported
    }

    /// # Should Close
    ///
    /// Whether the merchant has been idle, with nothing traded and no stock
    /// held, for its whole [`Self::idle_limit`]. The foreign trader and a
    /// merchant with no limit never close. The trade phase keeps the streak
    /// and skips a port dry spell.
    pub fn should_close(&self) -> bool {
        !self.foreign && self.idle_limit > 0 && self.idle_days >= self.idle_limit
    }

    /// # Reserve Need
    ///
    /// Working capital the host holds back from its owners for the merchant.
    /// None: a border merchant's coin is spent on each day's trade, and it has
    /// never held back more than the firm's own reserve, so its owners are paid
    /// as for any firm.
    pub fn reserve_need(&self) -> f64 {
        0.0
    }

    /// # Summary
    ///
    /// One line on the merchant's state, for logs and the visualizer.
    pub fn summary(&self) -> String {
        if self.foreign {
            return format!("foreign trader, imported {:.0}, exported {:.0}", self.imported, self.exported);
        }
        format!(
            "imported {:.0}, exported {:.0}, idle {}d of {}",
            self.imported, self.exported, self.idle_days, self.idle_limit,
        )
    }

    /// # Founding Terms
    ///
    /// The border merchant as a founding candidate, if trade is on and pays.
    ///
    /// Needs a principal currency, an external market with at least one
    /// opportunity, a positive
    /// [`trade_potential`](crate::game::trade::ExternalMarket::trade_potential)
    /// and a first batch to fund, see
    /// [`crate::game::trade::ExternalMarket::first_batch_cost`]. The profit and
    /// spend a day are those of every profitable opportunity, see
    /// [`crate::game::trade::ExternalMarket::trade_terms`], so the return on
    /// cost is the potential, as a process's is its margin over its spend.
    /// Its salability is the middle, see [`FoundingTerms::select_terms`], with no
    /// demand gap and no pressure.
    /// `opportunities` is the number of opportunities, for the cap on live
    /// merchants.
    pub fn founding_terms(market: &Market) -> Option<FoundingTerms> {
        market.principal()?;
        let ext = market.external.as_ref()?;
        if ext.opportunities.is_empty() {
            return None;
        }
        let potential = ext.trade_potential(market.time_price);
        let batch = ext.first_batch_cost(market.time_price);
        if !(potential > 0.0 && batch > 0.0) {
            return None;
        }
        let (profit, spend) = ext.trade_terms(market.time_price);
        Some(FoundingTerms { profit, spend, batch, opportunities: ext.opportunities.len() })
    }

    /// # Founding Capital Days
    ///
    /// Days of basic needs a border merchant founder puts in, from the
    /// external market. 0 with no external market.
    pub fn founding_capital_days(market: &Market) -> f64 {
        market.external.as_ref().map_or(0.0, |ext| ext.merchant_capital_days)
    }

    /// # Founding Cap
    ///
    /// The most live local merchants a market with `opportunities` may carry.
    pub fn founding_cap(opportunities: usize) -> usize {
        opportunities.min(MAX_MERCHANTS)
    }
}
