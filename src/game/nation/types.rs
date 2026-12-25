//! The small value types a nation keeps and reports: the day's budget,
//! per-law statistics, law actions, decrees and law changes.

#[cfg(doc)]
use super::Nation;
use super::constants::{MIN_ADMIN_WEIGHT_FOR_EFFICIENCY};

/// One day's income and expenses for a nation.
#[derive(Debug, Clone, Default)]
pub struct NationDay {
    /// Tax coin collected.
    pub tax_collected: f64,
    /// Interest accrued on debt.
    pub interest_paid: f64,
    /// Wages to agents, soldiers, and politicos.
    pub wages_paid: f64,
    /// Firm losses covered.
    pub losses_covered: f64,
    /// Coin spent buying admin and military goods.
    pub goods_bought: f64,
    /// Coin removed from treasury to repay debt principal and interest.
    pub debt_paid: f64,
    /// Remainder surplus dividend paid to the ruler pop.
    pub ruler_dividend: f64,
    /// Tariff coin collected at the border today, see [`Nation::receive_tariff`].
    /// It is already in the treasury, and it counts toward `tax_collected`.
    pub tariff_collected: f64,
    /// Subvention coin paid to traders at the border today, see
    /// [`Nation::pay_subvention`]. It left the treasury and counts in [`Self::expenses`].
    pub subvention_paid: f64,
}

impl NationDay {
    pub fn income(&self) -> f64 { self.tax_collected }
    pub fn expenses(&self) -> f64 {
        self.interest_paid
            + self.wages_paid
            + self.losses_covered
            + self.goods_bought
            + self.debt_paid
            + self.ruler_dividend
            + self.subvention_paid
    }
}

/// Per-module daily accounting, rolling EMAs, and priority allocation state.
///
/// Kept in lockstep with [`Nation::modules`] via [`Nation::ensure_module_stats`],
/// [`Nation::push_module`], and [`Nation::remove_module`].
#[derive(Debug, Clone)]
pub struct ModuleStats {
    /// Coin revenue attributed to this module today.
    pub today_revenue: f64,
    /// Imputed admin cost plus direct spending/loss coverage for this module today.
    pub today_cost: f64,
    /// Exponential moving average of daily revenue.
    pub revenue_ema: f64,
    /// Exponential moving average of daily cost.
    pub cost_ema: f64,
    /// Share of this module's bureaucracy/enforcement need funded today (`0.0..=1.0`).
    pub effectiveness: f64,
    /// Number of days this module has been active.
    pub days_active: u64,
    /// Zero-based priority rank assigned during admin allocation (`0` = highest).
    pub priority_rank: usize,
}

impl Default for ModuleStats {
    fn default() -> Self {
        Self {
            today_revenue: 0.0,
            today_cost: 0.0,
            revenue_ema: 0.0,
            cost_ema: 0.0,
            effectiveness: 1.0,
            days_active: 0,
            priority_rank: 0,
        }
    }
}

impl ModuleStats {
    /// Rolling net daily return (`revenue_ema - cost_ema`).
    pub fn net_ema(&self) -> f64 {
        self.revenue_ema - self.cost_ema
    }

    /// Rolling net return per unit of administrative weight.
    pub fn efficiency(&self, admin_weight: f64) -> f64 {
        self.net_ema() / admin_weight.max(MIN_ADMIN_WEIGHT_FOR_EFFICIENCY)
    }
}

/// Kind of legislative action recorded in [`Nation::law_history`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LawAction {
    Implemented,
    Modified,
    Repealed,
    Defaulted,
    Decreed,
}

impl LawAction {
    /// Short display label for UI and logs.
    pub fn label(self) -> &'static str {
        match self {
            Self::Implemented => "Implemented",
            Self::Modified => "Modified",
            Self::Repealed => "Repealed",
            Self::Defaulted => "Defaulted",
            Self::Decreed => "Decreed",
        }
    }
}

/// Instant or short-duration temporary decrees a government can issue as a
/// tactical tool or holding-pattern buffer between structural law changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DecreeKind {
    /// Short-duration temporary surcharge on household coin reserves.
    SpecialTax { rate: f64 },
    /// One-shot payout of a slice of surplus treasury reserves to households.
    GoodwillDisbursement,
    /// Temporary administrative reform reducing bureaucracy needs and boosting
    /// admin effectiveness.
    BureaucracyReform,
    /// Temporary military reform boosting effective readiness and easing
    /// enforcement pressure.
    MilitaryReform,
}

impl DecreeKind {
    /// # Feature Key
    ///
    /// The stable feature key this decree requires to be open.
    ///
    /// Checked against the tech tree with
    /// [`crate::game::techtree::TechTree::is_feature_open`]. The root tech
    /// lists the ones that are open from day 1. Returns the key.
    pub fn feature_key(self) -> &'static str {
        match self {
            Self::SpecialTax { .. } => "law:special_tax",
            Self::GoodwillDisbursement => "law:goodwill",
            Self::BureaucracyReform => "law:bureaucracy_reform",
            Self::MilitaryReform => "law:military_reform",
        }
    }

    /// Stable anti-spam lockout key for this decree kind.
    pub fn lockout_key(self) -> &'static str {
        match self {
            Self::SpecialTax { .. } => "SpecialTax",
            Self::GoodwillDisbursement => "GoodwillDisbursement",
            Self::BureaucracyReform => "BureaucracyReform",
            Self::MilitaryReform => "MilitaryReform",
        }
    }

    /// Human-readable summary for [`Nation::law_history`].
    pub fn label(self) -> String {
        match self {
            Self::SpecialTax { rate } => format!("Special Tax ({:.0}%)", rate * 100.0),
            Self::GoodwillDisbursement => "Goodwill Disbursement".to_string(),
            Self::BureaucracyReform => "Bureaucracy Reform".to_string(),
            Self::MilitaryReform => "Military Reform".to_string(),
        }
    }
}

/// An active temporary decree currently in effect on a [`Nation`].
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveDecree {
    pub kind: DecreeKind,
    pub enacted_day: u64,
    pub days_remaining: u64,
}

/// Permanent record of a single law change on a [`Nation`].
#[derive(Debug, Clone)]
pub struct LawChange {
    pub day: u64,
    pub action: LawAction,
    pub summary: String,
    pub authority_cost: f64,
    pub reason: String,
}

/// A domestic government bond held by an actor (typically a bank firm).
#[derive(Debug, Clone, PartialEq)]
pub struct BondHolding {
    /// Actor holding this sovereign bond.
    pub holder: crate::game::actor::Actor,
    /// Outstanding principal owed by the nation.
    pub principal: f64,
    /// Daily coupon interest rate.
    pub rate: f64,
}

/// Breakdown of how a government shortfall was financed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BorrowOutcome {
    /// Coin borrowed from domestic bank(s) via government bonds (domestic transfer).
    pub from_banks: f64,
    /// Coin borrowed from foreign lenders (books `border_in` on `LedgerDay`).
    pub from_foreign: f64,
    /// Coin printed as last-resort fiat debt (books `minted` on `LedgerDay`).
    pub minted: f64,
}

impl BorrowOutcome {
    /// Total coin raised across all funding sources.
    pub fn total(self) -> f64 {
        self.from_banks + self.from_foreign + self.minted
    }

    /// Accumulates another borrowing outcome into this one.
    pub fn add(&mut self, other: Self) {
        self.from_banks += other.from_banks;
        self.from_foreign += other.from_foreign;
        self.minted += other.minted;
    }
}

/// Breakdown of daily debt service payments from the treasury.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DebtServiceOutcome {
    /// Coin paid to domestic bondholders (domestic transfer).
    pub bonds_paid: f64,
    /// Coin paid to foreign lenders (books `border_out` on `LedgerDay`).
    pub foreign_paid: f64,
    /// Coin paid to retire printed fiat debt (books `destroyed` on `LedgerDay`).
    pub printed_destroyed: f64,
}

impl DebtServiceOutcome {
    /// Total coin paid out of the treasury for debt service.
    pub fn total(self) -> f64 {
        self.bonds_paid + self.foreign_paid + self.printed_destroyed
    }
}
