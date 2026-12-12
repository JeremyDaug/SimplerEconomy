//! Personality and goals.
//!
//! A personality is a set of weights that bias an actor toward certain
//! goals. Goals are specific targets, not general rules. Pops hold one
//! goal. Firms hold a short sequence. Selection is weighted random from
//! the personality. A default personality is used until real ones exist.

use rand::RngCore;
use rand::Rng;

/// Weights that bias goal selection. Each is 0 to 1. Higher means more
/// likely to pick a goal of that kind.
#[derive(Debug, Clone)]
pub struct Personality {
    pub save: f64,
    pub spend: f64,
    pub gather: f64,
    pub expand: f64,
    pub secure: f64,
}

impl Default for Personality {
    fn default() -> Self {
        Self { save: 0.4, spend: 0.2, gather: 0.3, expand: 0.3, secure: 0.2 }
    }
}

impl Personality {
    /// Pick an index by weight. Returns None when every weight is 0.
    pub fn pick(&self, weights: &[f64], rng: &mut impl RngCore) -> Option<usize> {
        let total: f64 = weights.iter().sum();
        if total <= 0.0 { return None; }
        let mut roll = (rng.next_u64() as f64) / (u64::MAX as f64) * total;
        for (i, w) in weights.iter().enumerate() {
            roll -= w;
            if roll <= 0.0 { return Some(i); }
        }
        Some(weights.len() - 1)
    }
}

/// A pop's single goal.
#[derive(Debug, Clone, PartialEq)]
pub enum PopGoal {
    /// Hold this much of a good.
    Gather { good: usize, target: f64 },
    /// Raise the reserve ratio to this.
    RaiseReserve { target: f64 },
    /// Build coin savings to this many days.
    BuildSavings { days: f64 },
    /// Cut consumption of this good by this share.
    ReduceConsumption { good: usize, share: f64 },
    /// Spend down extra savings. Clears when savings fall under the target.
    Party { spend_share: f64 },
    /// No goal.
    Idle,
}

/// One step in a firm's plan.
#[derive(Debug, Clone, PartialEq)]
pub enum FirmStep {
    /// Set aside coin until this many days of cost are covered.
    SaveFor { days: f64 },
    /// Open or raise this process.
    AddLine { process: usize },
    /// Close this process.
    DropLine { process: usize },
    /// Hold this much of a good.
    Gather { good: usize, target: f64 },
    /// Push the price of this good toward a target.
    PriceTarget { good: usize, target: f64 },
    /// Reach this many sales of a good per day.
    SalesTarget { good: usize, per_day: f64 },
}

/// A firm's plan: up to a few steps, in order.
#[derive(Debug, Clone, Default)]
pub struct FirmPlan {
    pub steps: Vec<FirmStep>,
    pub current: usize,
}

impl FirmPlan {
    pub fn active(&self) -> Option<&FirmStep> {
        self.steps.get(self.current)
    }

    pub fn advance(&mut self) {
        if self.current + 1 < self.steps.len() {
            self.current += 1;
        }
    }
}

/// Pick a pop goal from the personality. The good and numbers are
/// placeholders until planning fills them from the actor's state.
pub fn pick_pop_goal(personality: &Personality, rng: &mut impl RngCore) -> PopGoal {
    let weights = [personality.save, personality.spend, personality.gather, personality.save];
    match personality.pick(&weights, rng) {
        Some(0) => PopGoal::BuildSavings { days: 30.0 },
        Some(1) => PopGoal::Party { spend_share: 0.5 },
        Some(2) => PopGoal::Gather { good: 0, target: 10.0 },
        Some(3) => PopGoal::RaiseReserve { target: 0.5 },
        _ => PopGoal::Idle,
    }
}

/// Pick a short firm plan from the personality.
pub fn pick_firm_plan(personality: &Personality, rng: &mut impl RngCore) -> FirmPlan {
    let weights = [personality.save, personality.expand, personality.secure];
    let step = match personality.pick(&weights, rng) {
        Some(0) => FirmStep::SaveFor { days: 60.0 },
        Some(1) => FirmStep::AddLine { process: 0 },
        Some(2) => FirmStep::Gather { good: 0, target: 10.0 },
        _ => return FirmPlan::default(),
    };
    FirmPlan { steps: vec![step], current: 0 }
}
