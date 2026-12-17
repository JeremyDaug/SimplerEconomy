//! Pluggable modules an institution or a government can carry.
//!
//! A module is added or removed. It is not baked into the host. A produce
//! module makes any good and may sell it. A services module attaches a
//! process; each output of that process may carry a price. Research turns
//! hired time into experience.

use serde::Deserialize;

/// How a module prices a good.
///
/// Absent on the module means free. A number is a static price. A string
/// is a dynamic label, resolved later (for example `days_needs`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Price {
    /// A fixed coin amount per unit.
    Static(f64),
    /// A label resolved later. The day treats an unresolved label as free.
    Dynamic(String),
}

impl Price {
    /// The static amount, if this price is static and positive.
    pub fn static_amount(&self) -> Option<f64> {
        match self {
            Self::Static(amount) if *amount > 0.0 => Some(*amount),
            _ => None,
        }
    }

    /// The dynamic label, if this price is one.
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Dynamic(label) => Some(label.as_str()),
            _ => None,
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
    /// Absent means free. A number is static. A string is a dynamic label.
    #[serde(default)]
    pub price: Option<Price>,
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
        /// Absent means free. A number is static. A string is a dynamic label.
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
}
