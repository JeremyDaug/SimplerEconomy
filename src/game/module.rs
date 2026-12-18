//! Pluggable modules an institution or a government can carry.
//!
//! A module is added or removed. It is not baked into the host. A produce
//! module makes any good and may sell it. A services module attaches a
//! process; each output of that process may carry a price. Research turns
//! hired time into experience.

use serde::Deserialize;

/// A unit a price can be counted in.
///
/// The final price is the amount times the value of the unit.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceUnit {
    /// The coin cost of one day's basic needs, see [`crate::game::pop::Pop::day_savings`].
    DaysNeeds,
}

/// How a module prices a good.
///
/// Absent on the module means free. A number is a static price. A table is
/// an amount times a unit: `{ amount = 0.5, unit = "days_needs" }`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Price {
    /// A fixed coin amount per unit.
    Static(f64),
    /// An amount times a unit. `amount` defaults to 1.
    Unit {
        #[serde(default = "one")]
        amount: f64,
        unit: PriceUnit,
    },
}

impl Price {
    /// The coin price, given the value of one day's needs.
    ///
    /// A static price returns itself. A unit price is `amount` times the
    /// unit's value. A non-positive result is `None`.
    pub fn resolve(&self, days_needs: f64) -> Option<f64> {
        let price = match self {
            Self::Static(amount) => *amount,
            Self::Unit { amount, unit: PriceUnit::DaysNeeds } => amount * days_needs,
        };
        if price > 0.0 && price.is_finite() {
            Some(price)
        } else {
            None
        }
    }
}

/// One output of a services process and the price it sells at, if any.
///
/// No price means the output is given free.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PricedOutput {
    /// The good.
    pub good: usize,
    /// Absent means free. A number is static. A table is an amount times a unit.
    #[serde(default)]
    pub price: Option<Price>,
}

/// Who a tax or ban applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppliesTo {
    #[default]
    Both,
    Pops,
    Firms,
}

/// Whether a sales tax is a flat amount or a percent of the sale value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaxKind {
    #[default]
    Percent,
    Flat,
}

/// A piece an institution or a government can carry.
///
/// Add one to give the host that function. Remove it to take the function
/// away. A host with none of these does none of them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Module {
    /// Produces any good and may sell it.
    ///
    /// `charity` is the old name and still loads.
    #[serde(alias = "charity")]
    Produce {
        /// The good made.
        good: usize,
        /// Absent means free. A number is static. A table is an amount times a unit.
        #[serde(default)]
        price: Option<Price>,
        /// Coin per household the buyer keeps before it spends on a priced good.
        #[serde(default = "ten")]
        wealth_per_household: f64,
    },
    /// A process the host runs. Each output may carry a price, like produce.
    Services {
        /// An [`crate::game::process::ProcessTag::Institution`] process.
        process: usize,
        /// Prices for the process outputs. An output with no row is free.
        #[serde(default)]
        outputs: Vec<PricedOutput>,
        /// Units aimed for each day per household, when the process does not say.
        #[serde(default = "one")]
        per_household: f64,
    },
    /// Turns hired time into unfocused research.
    Research {
        /// Experience one unit of hired time makes. Finite and `>= 0`.
        #[serde(default = "research_rate")]
        per_time: f64,
    },
    /// Pays out coin above a reserve so the host does not pool wealth.
    /// Absent means no festival.
    Festival {
        /// Coin per believer household the host keeps. Finite and `>= 0`.
        #[serde(default = "ten")]
        reserve_per_household: f64,
        /// Coin paid per recipient household when the festival fires.
        #[serde(default = "ten")]
        per_household: f64,
    },
    /// A targeted sales tax on one good.
    ///
    /// Collected from sellers after the market day into a tax bag.
    /// Enforcement cost is stubbed for later (bureaucracy + legitimacy).
    SalesTax {
        /// The good taxed.
        good: usize,
        /// Rate. For Percent this is a share (0.1 = 10%). For Flat this is
        /// coin per unit sold. Resolved via [`Price::resolve`] when a unit
        /// price is used.
        rate: Price,
        /// Flat amount per unit or percent of sale value.
        ///
        /// The module tag is already `kind`, so the tax form serializes as `tax_kind`.
        #[serde(default, rename = "tax_kind")]
        kind: TaxKind,
        /// Who pays: pops, firms, or both.
        #[serde(default)]
        applies_to: AppliesTo,
        /// Stub: bureaucracy / enforcement cost in time or coin. Currently
        /// recorded but not applied. Later scaled by legitimacy/stability.
        #[serde(default)]
        bureaucracy_cost: f64,
    },
    /// Bans a good from being sold or bought. Stub for now: matching may
    /// refuse it later. Enforcement cost stubbed.
    Ban {
        /// The good banned.
        good: usize,
        /// Stub enforcement cost.
        #[serde(default)]
        bureaucracy_cost: f64,
    },
}

fn one() -> f64 {
    1.0
}
fn ten() -> f64 {
    10.0
}
fn research_rate() -> f64 {
    0.05
}

impl Module {
    /// The produce module, if this is one: good, price, wealth line.
    pub fn produce(&self) -> Option<(usize, Option<&Price>, f64)> {
        match self {
            Self::Produce { good, price, wealth_per_household } => {
                Some((*good, price.as_ref(), *wealth_per_household))
            }
            _ => None,
        }
    }

    /// The services module, if this is one: process, output prices, per household.
    pub fn services(&self) -> Option<(usize, &[PricedOutput], f64)> {
        match self {
            Self::Services { process, outputs, per_household } => {
                Some((*process, outputs.as_slice(), *per_household))
            }
            _ => None,
        }
    }

    /// The research module, if this is one.
    pub fn research(&self) -> Option<f64> {
        match self {
            Self::Research { per_time } => Some(*per_time),
            _ => None,
        }
    }

    /// The festival module, if this is one: reserve per household, pay per household.
    pub fn festival(&self) -> Option<(f64, f64)> {
        match self {
            Self::Festival { reserve_per_household, per_household } => {
                Some((*reserve_per_household, *per_household))
            }
            _ => None,
        }
    }

    /// The sales tax module, if this is one.
    pub fn sales_tax(&self) -> Option<(&Price, TaxKind, AppliesTo, f64)> {
        match self {
            Self::SalesTax { rate, kind, applies_to, bureaucracy_cost, .. } => {
                Some((rate, *kind, *applies_to, *bureaucracy_cost))
            }
            _ => None,
        }
    }

    /// The ban module, if this is one.
    pub fn ban(&self) -> Option<(usize, f64)> {
        match self {
            Self::Ban { good, bureaucracy_cost } => Some((*good, *bureaucracy_cost)),
            _ => None,
        }
    }
}
