//! Personality and goals.
//!
//! A personality is two axes, each from -1 to 1.
//!
//! Aggressive (1) seeks to expand. Passive (-1) sits and accumulates.
//! Cutting-edge (1) wants variety and research. Hidebound (-1) sticks to
//! what it already does.
//!
//! A firm inherits a share of its owner's personality. A pop uses the same
//! axes, though some goals only make sense for a firm.

use rand::RngCore;

/// Two axes, each in [-1, 1].
#[derive(Debug, Clone, Copy)]
pub struct Personality {
    /// 1 is aggressive, -1 is passive.
    pub aggression: f64,
    /// 1 is cutting-edge, -1 is hidebound.
    pub novelty: f64,
}

impl Default for Personality {
    fn default() -> Self {
        Self { aggression: 0.0, novelty: 0.0 }
    }
}

impl Personality {
    pub fn clamp(self) -> Self {
        Self {
            aggression: self.aggression.clamp(-1.0, 1.0),
            novelty: self.novelty.clamp(-1.0, 1.0),
        }
    }

    /// Blend `share` of `other` into this. Used when a firm inherits from
    /// its owner.
    pub fn inherit(&self, other: &Personality, share: f64) -> Self {
        Self {
            aggression: self.aggression + share * (other.aggression - self.aggression),
            novelty: self.novelty + share * (other.novelty - self.novelty),
        }.clamp()
    }
}

/// A pop's single goal.
#[derive(Debug, Clone, PartialEq)]
pub enum PopGoal {
    Gather { good: usize, target: f64 },
    RaiseReserve { target: f64 },
    BuildSavings { days: f64 },
    ReduceConsumption { good: usize, share: f64 },
    Party { spend_share: f64 },
    Idle,
}

/// One step in a firm's plan.
#[derive(Debug, Clone, PartialEq)]
pub enum FirmStep {
    /// Set aside coin in a fund until this many days of cost are covered.
    SaveFor { days: f64 },
    AddLine { process: usize },
    DropLine { process: usize },
    Gather { good: usize, target: f64 },
    PriceTarget { good: usize, target: f64 },
    SalesTarget { good: usize, per_day: f64 },
}

/// A firm's plan: a short sequence, walked in order.
#[derive(Debug, Clone, Default)]
pub struct FirmPlan {
    pub steps: Vec<FirmStep>,
    pub current: usize,
    /// Coin set aside for the active step.
    pub fund: f64,
}

impl FirmPlan {
    pub fn active(&self) -> Option<&FirmStep> {
        self.steps.get(self.current)
    }

    pub fn advance(&mut self) {
        if self.current + 1 < self.steps.len() {
            self.current += 1;
            self.fund = 0.0;
        }
    }
}

/// How many days of savings a pop aims for, scaled by how passive it is.
/// Pick a pop goal. Aggressive pops gather or party. Passive pops save.
/// Hidebound pops do not chase new goods.
pub fn pick_pop_goal(p: &Personality, good: usize, rng: &mut impl RngCore) -> PopGoal {
    let w = pop_goal_weights(p);
    let total: f64 = w.iter().sum();
    if total <= 0.0 { return PopGoal::Idle; }
    let mut roll = (rng.next_u64() as f64) / (u64::MAX as f64) * total;
    for (i, weight) in w.iter().enumerate() {
        roll -= weight;
        if roll <= 0.0 {
            return match i {
                0 => PopGoal::Gather { good, target: ambition(p, 10.0) },
                1 => PopGoal::RaiseReserve { target: ambition(p, 0.4) },
                2 => PopGoal::BuildSavings { days: pop_savings_days(p) },
                3 => PopGoal::ReduceConsumption { good, share: ambition(p, 0.2) },
                4 => PopGoal::Party { spend_share: party_spend(p) },
                _ => PopGoal::Idle,
            };
        }
    }
    PopGoal::Idle
}

/// Pick a firm plan. Aggressive firms expand. Passive firms save. Cutting-
/// edge firms add a line. Hidebound firms secure what they already use.
pub fn pick_firm_plan(p: &Personality, process: usize, good: usize) -> FirmPlan {
    let step = if p.aggression > 0.3 {
        if p.novelty > 0.0 {
            FirmStep::AddLine { process }
        } else {
            FirmStep::Gather { good, target: 20.0 }
        }
    } else if p.aggression < -0.3 {
        FirmStep::SaveFor { days: 60.0 + 40.0 * -p.aggression }
    } else {
        FirmStep::SalesTarget { good, per_day: 10.0 }
    };
    FirmPlan { steps: vec![step], current: 0, fund: 0.0 }
}

/// How likely a pop is to pick each goal, from its axes.
///
/// Returns weights in the order gather, reserve, savings, reduce, party.
/// A weight of 0 means the personality will not pick it.
pub fn pop_goal_weights(p: &Personality) -> [f64; 5] {
    // Every goal keeps a floor of 1. The axes add a lean, never a cutoff.
    let agg = p.aggression;
    let nov = p.novelty;
    let floor = 1.0;
    let lean = 1.0;
    [
        // Gather: leans aggressive and cutting-edge.
        floor + lean * agg.max(0.0) + lean * nov.max(0.0),
        // Raise reserve: leans to the middle.
        floor + lean * (1.0 - agg.abs()),
        // Build savings: leans passive.
        floor + lean * (-agg).max(0.0),
        // Reduce consumption: leans hidebound and passive.
        floor + lean * (-nov).max(0.0) + lean * (-agg).max(0.0),
        // Party: leans aggressive.
        floor + lean * agg.max(0.0),
    ]
}

/// How likely a firm is to pick each step kind.
///
/// Order: save, add line, drop line, gather, price, sales.
pub fn firm_step_weights(p: &Personality) -> [f64; 6] {
    let agg = p.aggression;
    let nov = p.novelty;
    let floor = 1.0;
    let lean = 1.0;
    [
        // Save: leans passive.
        floor + lean * (-agg).max(0.0),
        // Add a line: leans aggressive and cutting-edge.
        floor + lean * agg.max(0.0) + lean * nov.max(0.0),
        // Drop a line: leans passive and hidebound.
        floor + lean * (-agg).max(0.0) + lean * (-nov).max(0.0),
        // Gather: leans aggressive and hidebound.
        floor + lean * agg.max(0.0) + lean * (-nov).max(0.0),
        // Price target: leans to the middle.
        floor + lean * (1.0 - agg.abs()),
        // Sales target: leans aggressive.
        floor + lean * agg.max(0.0),
    ]
}

/// Scale a base target by aggression. Passive actors aim smaller.
pub fn ambition(p: &Personality, base: f64) -> f64 {
    base * (1.0 + 0.5 * p.aggression)
}

/// Days of savings a pop aims for. Passive aims longer.
pub fn pop_savings_days(p: &Personality) -> f64 {
    ambition(p, 20.0 + 20.0 * (1.0 - p.aggression))
}

/// Days of cost a firm saves toward. Passive saves longer.
pub fn firm_save_days(p: &Personality) -> f64 {
    ambition(p, 40.0 + 40.0 * (1.0 - p.aggression))
}

/// Share of extra savings a party spends. Aggressive spends more.
pub fn party_spend(p: &Personality) -> f64 {
    (0.2 + 0.5 * p.aggression.max(0.0)).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_favors_saving() {
        let p = Personality { aggression: -0.8, novelty: 0.0 };
        let w = pop_goal_weights(&p);
        assert!(w[2] > w[0], "passive should save more than gather");
        assert!(w[4] < w[2], "passive should not party");
    }

    #[test]
    fn aggressive_cutting_edge_gathers() {
        let p = Personality { aggression: 0.8, novelty: 0.8 };
        let w = pop_goal_weights(&p);
        assert!(w[0] > w[2], "aggressive should gather more than save");
    }

    #[test]
    fn ambition_scales_with_aggression() {
        let hot = Personality { aggression: 1.0, novelty: 0.0 };
        let cold = Personality { aggression: -1.0, novelty: 0.0 };
        assert!(ambition(&hot, 10.0) > ambition(&cold, 10.0));
    }

    #[test]
    fn inherit_blends_toward_owner() {
        let firm = Personality { aggression: 0.0, novelty: 0.0 };
        let owner = Personality { aggression: 1.0, novelty: -1.0 };
        let got = firm.inherit(&owner, 0.5);
        assert!((got.aggression - 0.5).abs() < 1e-9);
        assert!((got.novelty - -0.5).abs() < 1e-9);
    }
}
