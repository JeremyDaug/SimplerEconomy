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
    /// Buy shares, preferring higher revenue.
    BuyShares { target_revenue: f64 },
    /// Sell low-revenue shares and buy higher ones.
    CycleShares,
    /// Sell shares in firms whose revenue is falling.
    OffloadFailing,
    Idle,
}

/// A firm's goal. One is active at a time. It has a deadline, a pace, and
/// it succeeds when it is met and held.
#[derive(Debug, Clone, PartialEq)]
pub enum FirmGoal {
    /// Fill a fund with enough coin to cover `days` of running cost.
    /// The fund is filled from surplus after a 5-day reserve floor.
    SaveFor { days: f64 },
    /// Raise the target on `process` toward a fixed aim, in whole runs,
    /// at 1.5x the daily pace from what the line actually completed.
    AddLine { process: usize },
    /// Lower the target on `process` toward a fixed aim, in whole runs.
    DropLine { process: usize },
    /// Hold `target` units of `good`. Bought or made, then kept.
    Gather { good: usize, target: f64 },
    /// Set the ask on an output to a supportable price. The floor is cost
    /// plus a margin, or under cost if the firm is aggressive and still
    /// net profitable, to take or hold market share.
    PriceTarget { good: usize, target: f64 },
    /// Correct the sales stockpile. Gently move the process target, and
    /// more aggressively move the price, until sales per day hit `per_day`.
    SalesTarget { good: usize, per_day: f64 },
    /// A net goal, not per line. Cut cost even if revenue is flat or down,
    /// so long as return on cost does not fall. First push the bid on the
    /// dearest input down. Once that bid is floored, add a line that makes
    /// the input, internalizing it.
    ReduceCost { process: usize, input: usize },
    /// Buy outstanding shares back into treasury. Instantly concentrates
    /// ownership. Only while shares are outstanding.
    Buyback,
    /// Reissue treasury shares. Instant cash with no new expense, so it
    /// leans toward accumulating firms.
    Reissue,
    /// Buy shares of `firm`, a peer in the same industry. Investor firms
    /// only. The industry gate is not wired.
    Acquire { firm: usize },
    /// Take share from peers: expand into a better alternative, buy a
    /// competitor, raise output, or undercut. Placeholder, does nothing yet.
    HorizontalIntegrate,
}

/// A firm's plan: a short sequence, walked in order.
#[derive(Debug, Clone, Default)]
pub struct FirmPlan {
    pub steps: Vec<FirmGoal>,
    pub current: usize,
    /// Coin set aside for the active step.
    pub fund: f64,
    /// Day the active step must finish by.
    pub deadline: u64,
    /// Day the active step started.
    pub started: u64,
    /// Kind of the last finished step, so a repeat is penalized.
    pub last_kind: Option<u8>,
    /// Days until the next behind-pace check.
    pub check_in: u32,
    /// Days spent on the active step.
    pub elapsed: u64,
    /// Fixed aim for the active step. Set when the step is picked.
    pub aim: f64,
    /// Consecutive days the goal has been met.
    pub held: u32,
    /// Draws so far. Each pick uses a new one so the roll moves.
    pub picks: u32,
}

impl FirmPlan {
    pub fn active(&self) -> Option<&FirmGoal> {
        self.steps.get(self.current)
    }

    pub fn advance(&mut self) {
        if self.current + 1 < self.steps.len() {
            self.current += 1;
            self.fund = 0.0;
        }
    }
}

/// Base planning horizon in days. Ambition scales it from 20 to 60.
pub const PLAN_HORIZON: f64 = 40.0;
/// Flat reserve kept before funding a goal, in days of cost.
pub const RESERVE_DAYS: f64 = 5.0;
/// Daily fund target is pace times this.
pub const PACE_BOOST: f64 = 1.5;
/// Behind-pace fail: this far through the window and this far under pace.
pub const FAIL_PROGRESS: f64 = 0.5;
pub const FAIL_BEHIND: f64 = 0.5;
/// Repeat of the same goal kind is divided by this.
pub const REPEAT_DIVISOR: f64 = 5.0;

/// Days the active step is allowed, from the personality.
pub fn plan_days(p: &Personality) -> u64 {
    ambition(p, PLAN_HORIZON).round().max(1.0) as u64
}

/// Expected fund by `elapsed` days toward `target` over `span`.
pub fn pace_at(target: f64, span: u64, elapsed: u64) -> f64 {
    if span == 0 { return target; }
    target * (elapsed as f64 / span as f64)
}

/// True when halfway through and at least 50% behind pace.
pub fn falling_behind(target: f64, span: u64, elapsed: u64, have: f64) -> bool {
    if span == 0 || elapsed * 2 < span { return false; }
    let expected = pace_at(target, span, elapsed);
    if expected <= 0.0 { return false; }
    have + 1e-9 < expected * (1.0 - FAIL_BEHIND)
}

/// Days between behind-pace checks. Far from the deadline checks less often.
pub fn check_interval(span: u64, elapsed: u64) -> u32 {
    let left = span.saturating_sub(elapsed) as f64;
    let days = if left > span as f64 * 0.5 { 7.0 } else if left > span as f64 * 0.25 { 5.0 } else { 3.0 };
    days as u32
}

/// Split today's surplus. Five days of cost stay as reserve, then 1.5x pace
/// goes to the fund, the rest stays reserve, and anything past the reserve
/// target is excess to distribute.
pub fn split_surplus(surplus: f64, day_cost: f64, pace: f64, reserve_target: f64, reserve_now: f64) -> (f64, f64, f64) {
    let floor = day_cost * RESERVE_DAYS;
    let to_reserve = (floor - reserve_now).max(0.0).min(surplus);
    let left = surplus - to_reserve;
    let to_fund = (pace * PACE_BOOST).min(left);
    let left = left - to_fund;
    let reserve_room = (reserve_target - reserve_now - to_reserve).max(0.0);
    let to_reserve = to_reserve + left.min(reserve_room);
    let excess = surplus - to_reserve - to_fund;
    (to_reserve, to_fund, excess.max(0.0))
}

/// Kind tag for the repeat penalty.
pub fn step_kind(step: &FirmGoal) -> u8 {
    match step {
        FirmGoal::SaveFor { .. } => 0,
        FirmGoal::AddLine { .. } => 1,
        FirmGoal::DropLine { .. } => 2,
        FirmGoal::Gather { .. } => 3,
        FirmGoal::PriceTarget { .. } => 4,
        FirmGoal::SalesTarget { .. } => 5,
        FirmGoal::ReduceCost { .. } => 6,
        FirmGoal::Buyback => 7,
        FirmGoal::Reissue => 8,
        FirmGoal::Acquire { .. } => 9,
        FirmGoal::HorizontalIntegrate => 10,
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
            FirmGoal::AddLine { process }
        } else {
            FirmGoal::Gather { good, target: 20.0 }
        }
    } else if p.aggression < -0.3 {
        FirmGoal::SaveFor { days: 60.0 + 40.0 * -p.aggression }
    } else {
        FirmGoal::SalesTarget { good, per_day: 10.0 }
    };
    FirmPlan { steps: vec![step], current: 0, fund: 0.0, deadline: 0, started: 0, last_kind: None, check_in: 0, elapsed: 0, aim: 0.0, held: 0, picks: 0 }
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
pub fn firm_step_weights(p: &Personality) -> [f64; 10] {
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
        // Reduce cost: leans hidebound (fix what you have).
        floor + lean * (-nov).max(0.0),
        // Buyback: leans aggressive.
        floor + lean * agg.max(0.0),
        // Reissue: accumulating, leans passive.
        floor + lean * (-agg).max(0.0),
        // Acquire: leans aggressive.
        floor + lean * agg.max(0.0),
    ]
}

/// Lean the base weights by the firm's state.
///
/// `all_profitable` raises add-line and sales. `any_weak` raises drop,
/// price, sales, and reduce-cost. `repeat` is the kind just finished; its
/// weight is divided by [`REPEAT_DIVISOR`].
pub fn leaned_weights(base: [f64; 10], all_profitable: bool, any_weak: bool, repeat: Option<u8>) -> [f64; 10] {
    let mut w = base;
    if all_profitable {
        w[1] += 1.0; // add line
        w[5] += 1.0; // sales
    }
    if any_weak {
        w[2] += 1.0; // drop
        w[4] += 1.0; // price
        w[5] += 1.0; // sales
        w[6] += 1.0; // reduce cost
    }
    if let Some(k) = repeat {
        if (k as usize) < w.len() {
            w[k as usize] /= REPEAT_DIVISOR;
        }
    }
    w
}

/// Pop share-goal weights: buy, cycle, offload.
///
/// Buy leans aggressive. Cycle leans cutting-edge. Offload leans passive.
/// All keep a floor.
pub fn pop_share_weights(p: &Personality) -> [f64; 3] {
    let floor = 1.0;
    let lean = 1.0;
    [
        floor + lean * p.aggression.max(0.0),
        floor + lean * p.novelty.max(0.0),
        floor + lean * (-p.aggression).max(0.0),
    ]
}

/// Firm share-goal weights: buyback, reissue, acquire.
///
/// Buyback and acquire lean aggressive. Reissue leans passive. Investor
/// firms are the only ones that should draw these; that gate is not wired.
pub fn firm_share_weights(p: &Personality) -> [f64; 3] {
    let floor = 1.0;
    let lean = 1.0;
    [
        floor + lean * p.aggression.max(0.0),
        floor + lean * (-p.aggression).max(0.0),
        floor + lean * p.aggression.max(0.0) + lean * p.novelty.max(0.0),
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
    fn behind_only_after_halfway() {
        assert!(!falling_behind(100.0, 40, 10, 0.0));
        assert!(falling_behind(100.0, 40, 20, 20.0));
        assert!(!falling_behind(100.0, 40, 20, 60.0));
    }

    #[test]
    fn surplus_funds_after_reserve_floor() {
        let (reserve, fund, excess) = split_surplus(100.0, 2.0, 10.0, 50.0, 0.0);
        assert!((reserve - 50.0).abs() < 1e-9, "fills to the reserve target");
        assert!((fund - 15.0).abs() < 1e-9, "1.5x pace");
        assert!((excess - 35.0).abs() < 1e-9);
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
