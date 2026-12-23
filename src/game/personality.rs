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

/// Five axes, each in [-1, 1].
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Personality {
    /// 1 is aggressive, -1 is passive.
    pub aggression: f64,
    /// 1 is cutting-edge, -1 is hidebound.
    pub novelty: f64,
    /// 1 is centralizing, -1 is decentralizing.
    pub centralization: f64,
    /// 1 is overbearing / dirigiste, -1 is laissez-faire.
    pub intervention: f64,
    /// 1 is cooperative, -1 is hostile. Chooses whether a firm befriends or
    /// antagonizes peers and whether its special offers are generous or squeezing;
    /// aggression only scales how strongly it acts.
    #[serde(default)]
    pub cooperation: f64,
}

impl Default for Personality {
    fn default() -> Self {
        Self {
            aggression: 0.0,
            novelty: 0.0,
            centralization: 0.0,
            intervention: 0.0,
            cooperation: 0.0,
        }
    }
}

impl Personality {
    /// # Drawn
    ///
    /// A personality drawn from `seed`, each axis even across [-1, 1]. The
    /// same seed gives the same personality. Returns it.
    pub fn drawn(seed: u64) -> Self {
        let mut state = seed;
        let mut next = || {
            // SplitMix64, mapped to [-1, 1].
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            (z >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
        };
        let aggression = next();
        let novelty = next();
        let centralization = next();
        let intervention = next();
        let cooperation = next();
        Self {
            aggression,
            novelty,
            centralization,
            intervention,
            cooperation,
        }
    }

    /// # Clamp
    ///
    /// Holds each axis within [-1, 1]. Returns the result.
    pub fn clamp(self) -> Self {
        Self {
            aggression: self.aggression.clamp(-1.0, 1.0),
            novelty: self.novelty.clamp(-1.0, 1.0),
            centralization: self.centralization.clamp(-1.0, 1.0),
            intervention: self.intervention.clamp(-1.0, 1.0),
            cooperation: self.cooperation.clamp(-1.0, 1.0),
        }
    }

    /// # Inherit
    ///
    /// Blends `share` of `other` into this, each axis, then clamps. A firm
    /// takes its owner's personality this way at founding. Returns the blend.
    pub fn inherit(&self, other: &Personality, share: f64) -> Self {
        Self {
            aggression: self.aggression + share * (other.aggression - self.aggression),
            novelty: self.novelty + share * (other.novelty - self.novelty),
            centralization: self.centralization + share * (other.centralization - self.centralization),
            intervention: self.intervention + share * (other.intervention - self.intervention),
            cooperation: self.cooperation + share * (other.cooperation - self.cooperation),
        }
        .clamp()
    }

    /// Majority share of a government's daily budget allocated to the standing army.
    ///
    /// Ranges over `0.50..=0.75`, rising with `aggression` and mildly with `centralization`.
    pub fn gov_military_share(&self) -> f64 {
        let agg = (self.aggression.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let cen = (self.centralization.clamp(-1.0, 1.0) + 1.0) * 0.5;
        (0.50 + 0.20 * agg + 0.05 * cen).clamp(0.50, 0.75)
    }

    /// Share of a government's daily budget allocated to market subsidies.
    ///
    /// Ranges over `0.10..=0.35`, rising with `intervention`, and capped so
    /// `gov_military_share() + gov_subsidy_share() <= 0.90`.
    pub fn gov_subsidy_share(&self) -> f64 {
        let intv = (self.intervention.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let raw = (0.10 + 0.25 * intv).clamp(0.10, 0.35);
        raw.min((0.90 - self.gov_military_share()).max(0.05))
    }

    /// Maximum sustainable government debt expressed in days of rolling revenue.
    ///
    /// Ranges over `30.0..=90.0`, rising with `aggression` and `novelty`.
    pub fn gov_debt_cap_days(&self) -> f64 {
        let agg = (self.aggression.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let nov = (self.novelty.clamp(-1.0, 1.0) + 1.0) * 0.5;
        (30.0 + 40.0 * agg + 20.0 * nov).clamp(30.0, 90.0)
    }

    /// Target government treasury cash buffer expressed in days of rolling revenue.
    ///
    /// Ranges over `5.0..=20.0`, rising with `centralization` and lower when `aggression` is high.
    pub fn gov_buffer_days(&self) -> f64 {
        let cen = (self.centralization.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let agg = (self.aggression.clamp(-1.0, 1.0) + 1.0) * 0.5;
        (10.0 + 10.0 * cen - 5.0 * agg).clamp(5.0, 20.0)
    }

    /// Daily momentum rate at which a government's personality drifts toward its leaders.
    ///
    /// Ranges over `0.05..=0.12`, faster when `novelty` is higher and slower when hidebound.
    pub fn gov_drift_rate(&self) -> f64 {
        let nov = (self.novelty.clamp(-1.0, 1.0) + 1.0) * 0.5;
        (0.05 + 0.07 * nov).clamp(0.05, 0.12)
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
    /// Sell an output near a price. `target` is the market price when the
    /// goal was picked. The ask is set once to 5% over it, or 10% under it
    /// for an aggressive firm that made a profit, to take market share; the
    /// deal layer moves it from there. Met on a day the output sold with its
    /// ask still within 5% of the aim or over it.
    PriceTarget { good: usize, target: f64 },
    /// Sell `per_day` of `good` a day. The ask is eased once when picked,
    /// and the line that makes the good grows while sales fall short and no
    /// stock is piled up to sell first.
    SalesTarget { good: usize, per_day: f64 },
    /// A net goal, not per line. Raise return on cost: today's sales over
    /// the day's cost. The bid on `input`, the dearest input, is cut once
    /// when picked, and the deal layer moves it from there. Making the
    /// input in house is not wired.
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
    /// Grow the research budget by [`RESEARCH_GOAL_SHARE`] of the firm's
    /// average profit, once, when picked. Met at once. The budget stays
    /// after the goal ends, see
    /// [`crate::game::firm::Firm::research_budget`].
    Research,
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
    /// Where the active step started: a line's target for add and drop, the
    /// return on cost for reduce-cost. Set when the step is picked.
    pub base: f64,
    /// Draws so far. Each pick uses a new one so the roll moves.
    pub picks: u32,
    /// How the firm's goals have gone, a record only.
    pub stats: GoalStats,
}

/// # Goal Stats
///
/// A firm's record of its goals. `finished` and `abandoned` count each goal
/// kind by [`step_kind`]. `closes` and `trims` count what drop goals did to
/// their lines.
#[derive(Debug, Clone, Default)]
pub struct GoalStats {
    pub finished: [u32; 12],
    pub abandoned: [u32; 12],
    pub closes: u32,
    pub trims: u32,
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
/// Share of its owner's personality a firm takes at founding.
pub const OWNER_SHARE: f64 = 0.5;
/// A drop goal closes a later line whose return on cost is under this:
/// it takes in less than half of what it costs.
pub const DROP_CLOSE_RETURN: f64 = 0.5;
/// A drop goal closes a later line whose idle or losing streak is at least
/// this share of `firm.line_drop_days`.
pub const DROP_CLOSE_STREAK: f64 = 0.5;
/// Daily fund target is pace times this.
pub const PACE_BOOST: f64 = 1.5;
/// Behind-pace fail: this far through the window and this far under pace.
pub const FAIL_PROGRESS: f64 = 0.5;
pub const FAIL_BEHIND: f64 = 0.5;
/// Repeat of the same goal kind is divided by this.
pub const REPEAT_DIVISOR: f64 = 5.0;
/// Share of its average profit a research goal adds to a firm's research
/// budget.
pub const RESEARCH_GOAL_SHARE: f64 = 0.2;
/// Lean of the research goal toward aggressive. It has no floor.
pub const RESEARCH_LEAN_AGGRESSION: f64 = 0.25;
/// Lean of the research goal toward cutting-edge. It has no floor.
pub const RESEARCH_LEAN_NOVELTY: f64 = 1.0;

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

/// # Fund Share
///
/// Coin a save goal sets aside today: [`PACE_BOOST`] times the daily
/// `pace`, held to the `surplus` above the firm's reserve, and never below
/// 0. Returns that.
pub fn fund_share(surplus: f64, pace: f64) -> f64 {
    (pace * PACE_BOOST).min(surplus).max(0.0)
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
        FirmGoal::Research => 10,
        FirmGoal::HorizontalIntegrate => 11,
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
    FirmPlan { steps: vec![step], current: 0, fund: 0.0, deadline: 0, started: 0, last_kind: None, check_in: 0, elapsed: 0, aim: 0.0, held: 0, base: 0.0, picks: 0, stats: GoalStats::default() }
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
/// Order: save, add line, drop line, gather, price, sales, reduce cost,
/// buyback, reissue, acquire, research.
///
/// Every goal but research keeps a floor of 1 and the axes add a lean.
/// Research has no floor: [`RESEARCH_LEAN_AGGRESSION`] times aggression
/// plus [`RESEARCH_LEAN_NOVELTY`] times cutting-edge, each from 0 up. So a
/// passive, hidebound firm never picks it, and it stays rare beside the
/// floored goals for any firm.
pub fn firm_step_weights(p: &Personality) -> [f64; 11] {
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
        // Research: no floor, a little aggressive and mostly cutting-edge.
        RESEARCH_LEAN_AGGRESSION * agg.max(0.0) + RESEARCH_LEAN_NOVELTY * nov.max(0.0),
    ]
}

/// Lean the base weights by the firm's state.
///
/// `all_profitable` raises add-line and sales. `any_weak` raises drop,
/// price, sales, and reduce-cost. `repeat` is the kind just finished; its
/// weight is divided by [`REPEAT_DIVISOR`].
pub fn leaned_weights(base: [f64; 11], all_profitable: bool, any_weak: bool, repeat: Option<u8>) -> [f64; 11] {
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
        let p = Personality { aggression: -0.8, novelty: 0.0, ..Personality::default() };
        let w = pop_goal_weights(&p);
        assert!(w[2] > w[0], "passive should save more than gather");
        assert!(w[4] < w[2], "passive should not party");
    }

    #[test]
    fn aggressive_cutting_edge_gathers() {
        let p = Personality { aggression: 0.8, novelty: 0.8, ..Personality::default() };
        let w = pop_goal_weights(&p);
        assert!(w[0] > w[2], "aggressive should gather more than save");
    }

    #[test]
    fn ambition_scales_with_aggression() {
        let hot = Personality { aggression: 1.0, novelty: 0.0, ..Personality::default() };
        let cold = Personality { aggression: -1.0, novelty: 0.0, ..Personality::default() };
        assert!(ambition(&hot, 10.0) > ambition(&cold, 10.0));
    }

    #[test]
    fn behind_only_after_halfway() {
        assert!(!falling_behind(100.0, 40, 10, 0.0));
        assert!(falling_behind(100.0, 40, 20, 20.0));
        assert!(!falling_behind(100.0, 40, 20, 60.0));
    }

    #[test]
    fn fund_only_from_surplus_at_one_and_a_half_pace() {
        assert!((fund_share(100.0, 10.0) - 15.0).abs() < 1e-9, "1.5x pace");
        assert!((fund_share(4.0, 10.0) - 4.0).abs() < 1e-9, "held to the surplus");
        assert_eq!(fund_share(-20.0, 10.0), 0.0, "no surplus funds nothing");
    }

    #[test]
    fn a_drawn_personality_is_in_range_and_repeats() {
        let a = Personality::drawn(7);
        let b = Personality::drawn(7);
        assert_eq!((a.aggression, a.novelty), (b.aggression, b.novelty));
        for seed in 0..200 {
            let p = Personality::drawn(seed);
            assert!((-1.0..=1.0).contains(&p.aggression) && (-1.0..=1.0).contains(&p.novelty));
        }
        assert!((0..200).any(|seed| Personality::drawn(seed).aggression > 0.3), "aggressive branch reachable");
    }

    #[test]
    fn research_weight_has_no_floor_and_leans_cutting_edge_over_aggressive() {
        let weight = |aggression: f64, novelty: f64| firm_step_weights(&Personality { aggression, novelty, ..Personality::default() })[10];
        // No floor: a passive or hidebound firm, or a middling one, never picks it.
        assert_eq!(weight(0.0, 0.0), 0.0);
        assert_eq!(weight(-1.0, -1.0), 0.0);
        // It rises with both axes, more with cutting-edge than aggressive.
        assert!(weight(0.5, 0.0) > 0.0 && weight(0.0, 0.5) > 0.0);
        assert!(weight(0.0, 1.0) > weight(1.0, 0.0));
        assert!((weight(1.0, 0.0) - RESEARCH_LEAN_AGGRESSION).abs() < 1e-12);
        assert!((weight(1.0, 1.0) - RESEARCH_LEAN_AGGRESSION - RESEARCH_LEAN_NOVELTY).abs() < 1e-12);
        // Every other goal keeps its floor of 1.
        let all = firm_step_weights(&Personality { aggression: 0.0, novelty: 0.0, ..Personality::default() });
        assert!(all[..10].iter().all(|&w| w >= 1.0));
        // A finished research goal is divided by the repeat penalty, like any other.
        let leaned = leaned_weights(firm_step_weights(&Personality { aggression: 0.0, novelty: 1.0, ..Personality::default() }), false, false, Some(10));
        assert!((leaned[10] - RESEARCH_LEAN_NOVELTY / REPEAT_DIVISOR).abs() < 1e-12);
    }

    #[test]
    fn inherit_blends_toward_owner() {
        let firm = Personality { aggression: 0.0, novelty: 0.0, ..Personality::default() };
        let owner = Personality { aggression: 1.0, novelty: -1.0, ..Personality::default() };
        let got = firm.inherit(&owner, 0.5);
        assert!((got.aggression - 0.5).abs() < 1e-9);
        assert!((got.novelty - -0.5).abs() < 1e-9);
    }

    #[test]
    fn personality_four_axes_and_gov_effect_reads() {
        let drawn = Personality::drawn(42);
        for v in [drawn.aggression, drawn.novelty, drawn.centralization, drawn.intervention] {
            assert!((-1.0..=1.0).contains(&v), "drawn axis out of bounds: {v}");
        }
        let clamped = Personality {
            aggression: 2.0,
            novelty: -2.0,
            centralization: 3.0,
            intervention: -5.0,
            cooperation: 0.0,
        }
        .clamp();
        assert_eq!(clamped.aggression, 1.0);
        assert_eq!(clamped.novelty, -1.0);
        assert_eq!(clamped.centralization, 1.0);
        assert_eq!(clamped.intervention, -1.0);

        let base = Personality::default();
        let blended = base.inherit(&clamped, 0.5);
        assert!((blended.centralization - 0.5).abs() < 1e-9);
        assert!((blended.intervention + 0.5).abs() < 1e-9);

        let hawk = Personality {
            aggression: 1.0,
            novelty: 1.0,
            centralization: 1.0,
            intervention: 1.0,
            cooperation: 0.0,
        };
        let dove = Personality {
            aggression: -1.0,
            novelty: -1.0,
            centralization: -1.0,
            intervention: -1.0,
            cooperation: 0.0,
        };
        assert!(hawk.gov_military_share() > dove.gov_military_share());
        assert!((0.50..=0.75).contains(&hawk.gov_military_share()));
        assert!((0.50..=0.75).contains(&dove.gov_military_share()));
        assert!(hawk.gov_military_share() + hawk.gov_subsidy_share() <= 0.90 + 1e-9);
        assert!(dove.gov_military_share() + dove.gov_subsidy_share() <= 0.90 + 1e-9);
        assert!(hawk.gov_debt_cap_days() > dove.gov_debt_cap_days());
        assert!(hawk.gov_drift_rate() > dove.gov_drift_rate());
        assert!((5.0..=20.0).contains(&hawk.gov_buffer_days()));
        assert!((5.0..=20.0).contains(&dove.gov_buffer_days()));
    }
}
