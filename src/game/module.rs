//! Pluggable modules an institution or a government can carry.
//!
//! A module is added or removed. It is not baked into the host. Charity,
//! services, and research are the first three. Prices live on the module,
//! not on the good and not on the host.

use serde::Deserialize;

/// A piece an institution or a government can carry.
///
/// Add one to give the host that function. Remove it to take the function
/// away. A host with none of these does none of them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Module {
    /// Sells a good at a fixed price to those who can afford it.
    Charity {
        /// The good sold.
        good: usize,
        /// Coin per unit. Flat for now; may later track a day's needs.
        price: f64,
        /// Coin per household the buyer keeps before it spends. Finite and `>= 0`.
        #[serde(default = "ten")]
        wealth_per_household: f64,
    },
    /// Makes a good from hired time and gives or sells it.
    Services {
        /// The good made.
        good: usize,
        /// Coin per unit. `0` gives them free. Flat for now.
        #[serde(default)]
        price: f64,
        /// Units aimed for each day per household. Finite and `>= 0`.
        #[serde(default = "one")]
        per_household: f64,
        /// Units one unit of time makes, when no process is named. Finite and `> 0`.
        #[serde(default = "one")]
        per_time: f64,
        /// An [`crate::game::process::ProcessTag::Institution`] process that
        /// outputs `good`, if the host runs one.
        #[serde(default)]
        process: Option<usize>,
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
    /// The charity module, if this is one.
    pub fn charity(&self) -> Option<(usize, f64, f64)> {
        match self {
            Self::Charity { good, price, wealth_per_household } => {
                Some((*good, *price, *wealth_per_household))
            }
            _ => None,
        }
    }

    /// The services module, if this is one.
    pub fn services(&self) -> Option<(usize, f64, f64, f64, Option<usize>)> {
        match self {
            Self::Services { good, price, per_household, per_time, process } => {
                Some((*good, *price, *per_household, *per_time, *process))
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
