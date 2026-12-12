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
fn savings_days(p: &Personality) -> f64 {
    15.0 + 30.0 * (1.0 - p.aggression)
}

/// Pick a pop goal. Aggressive pops gather or party. Passive pops save.
/// Hidebound pops do not chase new goods.
pub fn pick_pop_goal(p: &Personality, good: usize) -> PopGoal {
    if p.aggression > 0.3 {
        if p.novelty > 0.0 {
            PopGoal::Gather { good, target: 10.0 }
        } else {
            PopGoal::Party { spend_share: 0.3 + 0.4 * p.aggression }
        }
    } else if p.aggression < -0.3 {
        PopGoal::BuildSavings { days: savings_days(p) }
    } else {
        PopGoal::RaiseReserve { target: 0.3 + 0.2 * (1.0 - p.aggression) }
    }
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
