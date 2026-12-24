//! Firm organizational structures for inverted and mutual firm forms.
//!
//! Every firm remains a standard `Firm` entity on the same share graph; its
//! `FirmStructure` tag controls membership-restricted share trading, parent
//! oversight exemptions, off-market supply ties, and group price drift pressure.

use serde::{Deserialize, Serialize};

use crate::game::config::MutualConfig;

/// Organizational structure of a firm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FirmStructure {
    /// Ordinary investor-owned firm (private, holding company, or subsidiary).
    #[default]
    Standard,
    /// Worker-owned firm: majority owned by pops producing a labor good used by the firm.
    Cooperative,
    /// Firm participating in a high mutual-ownership partnership with another firm.
    Partnership,
    /// Loose mutual organization owned by multiple same-industry member firms.
    Association,
    /// Tight mutual organization with higher mutual ownership across same-industry firms.
    Trust,
    /// Hybrid industry body with high ownership by craftsmen pops and member firms in the same craft/industry.
    Guild,
}

impl FirmStructure {
    /// Whether this firm is a member-owned group body (`Association`, `Trust`, or `Guild`).
    ///
    /// Group firms are exempt from corporate parent oversight complexity,
    /// controlling-parent status, integrated bailouts, and parent-collapse loss sharing.
    pub fn is_group(self) -> bool {
        matches!(self, Self::Association | Self::Trust | Self::Guild)
    }

    /// Whether this firm's shares are membership-restricted (kept off open
    /// auctions, skipped by `Acquire` and rescue buyouts, and redeemed to
    /// treasury when a member exits or dies).
    pub fn is_membership_restricted(self) -> bool {
        matches!(
            self,
            Self::Cooperative | Self::Association | Self::Trust | Self::Guild
        )
    }

    /// Whether member firms holding shares in this firm are exempt from paying
    /// corporate parent `oversight_complexity` and collapse liability on it.
    pub fn exempt_from_parent_oversight(self) -> bool {
        self.is_group()
    }

    /// Daily price drift pressure rate toward this group's own price, read from
    /// `MutualConfig`. Weaker for `Association` and `Guild`, stronger for `Trust`.
    pub fn price_drift_rate(self, cfg: &MutualConfig) -> f64 {
        match self {
            Self::Association => cfg.association_price_drift.clamp(0.0, 1.0),
            Self::Guild => cfg.guild_price_drift.clamp(0.0, 1.0),
            Self::Trust => cfg.trust_price_drift.clamp(0.0, 1.0),
            _ => 0.0,
        }
    }
}
