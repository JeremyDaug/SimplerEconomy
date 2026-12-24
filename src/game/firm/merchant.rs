//! Firm merchant and trader type checks.
//!
//! Split from mod.rs.

use super::Firm;

impl Firm {
    pub fn is_foreign_trader(&self) -> bool {
        self.border_merchant().is_some_and(|merchant| merchant.foreign)
    }

    /// # Is Border Merchant
    ///
    /// Whether this firm trades across the border, that is it carries a border
    /// merchant module, see [`crate::game::trade::Merchant`]. True of the
    /// foreign trader too, see [`Self::is_local_border_merchant`].
    pub fn is_border_merchant(&self) -> bool {
        self.border_merchant().is_some()
    }

    /// # Is Local Border Merchant
    ///
    /// Whether this firm carries a border merchant module and is not the
    /// transient foreign trader.
    pub fn is_local_border_merchant(&self) -> bool {
        self.border_merchant().is_some_and(|merchant| !merchant.foreign)
    }

    /// Shared reference to this firm's border merchant module, if any.
    pub fn border_merchant(&self) -> Option<&crate::game::econ_module::BorderMerchant> {
        self.econ_modules.iter().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::BorderMerchant(m) => Some(m),
            _ => None,
        })
    }

    /// Mutable reference to this firm's border merchant module, if any.
    pub fn border_merchant_mut(&mut self) -> Option<&mut crate::game::econ_module::BorderMerchant> {
        self.econ_modules.iter_mut().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::BorderMerchant(m) => Some(m),
            _ => None,
        })
    }

    /// # Is Domestic Merchant
    ///
    /// Whether this firm carries a domestic merchant module, see
    /// [`crate::game::econ_module::DomesticMerchant`].
    pub fn is_domestic_merchant(&self) -> bool {
        self.econ_modules.iter().any(|module| matches!(module, crate::game::econ_module::EconomicModule::DomesticMerchant(_)))
    }

    /// Whether this firm carries a bank economic module.
    /// Whether this firm's shares are membership-restricted (skipped by open
    /// auctions, `Acquire`, and rescue buyouts, and redeemed on member exit/death).
    pub fn is_membership_restricted(&self) -> bool {
        self.structure.is_membership_restricted() || self.max_shares_per_member > 0.0
    }

    /// Whether this firm is a member-owned group body (`Association`, `Trust`, or `Guild`).
    pub fn is_group_firm(&self) -> bool {
        self.structure.is_group()
    }
}
