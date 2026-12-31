//! Ownership and control graph across pops, firms, and nations.
//!
//! Ownership is represented by live share units (with `market.ownership` rows
//! as fallback when no share units exist). Control on each `(parent -> child)`
//! firm link is the parent's integration preference (from `centralization`)
//! capped by its direct stake fraction.
//!
//! Look-through (ultimate) ownership resolves indirect holdings via the
//! cycle-safe Leontief power series `U = (I - S)^-1 * D`, so mutual
//! cross-holdings, partnerships, associations, and trusts never loop or panic.

use std::collections::{BTreeMap, BTreeSet};
use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::firm::Firm;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::personality::Personality;
use crate::game::pop::Pop;
use crate::game::share::share_id;

/// Minimum stake at which an owning firm gains any operational control.
pub const CONTROL_MIN_STAKE: f64 = 0.20;
/// Majority stake threshold where control cap reaches 0.50.
pub const CONTROL_MAJORITY_STAKE: f64 = 0.50;
/// Supermajority stake threshold where control cap reaches 1.00.
pub const CONTROL_SUPERMAJORITY_STAKE: f64 = 0.67;
/// Minimum effective control to be considered a firm's controlling parent.
pub const CONTROLLING_PARENT_THRESHOLD: f64 = 0.50;

/// Maximum Leontief iterations for look-through ownership convergence.
const LEONTIEF_MAX_ITERS: usize = 64;
/// Convergence tolerance for Leontief look-through iteration.
const LEONTIEF_EPS: f64 = 1e-10;

/// Maximum operational control allowed by a direct ownership stake in `[0, 1]`.
///
/// - `< 0.20` -> `0.0`
/// - `0.20..0.50` -> linear `0.0..0.5`
/// - `0.50..0.67` -> linear `0.5..1.0`
/// - `>= 0.67` -> `1.0`
pub fn control_cap(stake: f64) -> f64 {
    if !stake.is_finite() || stake < CONTROL_MIN_STAKE {
        0.0
    } else if stake < CONTROL_MAJORITY_STAKE {
        ((stake - CONTROL_MIN_STAKE) / (CONTROL_MAJORITY_STAKE - CONTROL_MIN_STAKE)) * 0.5
    } else if stake < CONTROL_SUPERMAJORITY_STAKE {
        0.5 + ((stake - CONTROL_MAJORITY_STAKE) / (CONTROL_SUPERMAJORITY_STAKE - CONTROL_MAJORITY_STAKE)) * 0.5
    } else {
        1.0
    }
}

/// Parent firm's desired integration level in `[0, 1]`, derived from its
/// `centralization` personality axis `[-1, 1]`.
pub fn desired_integration(personality: &Personality) -> f64 {
    ((personality.centralization.clamp(-1.0, 1.0) + 1.0) * 0.5).clamp(0.0, 1.0)
}

/// Effective control on a `(parent -> child)` link: `control_cap(stake) * desired_integration(parent)`.
pub fn compute_effective_control(stake: f64, parent_personality: &Personality) -> f64 {
    (control_cap(stake) * desired_integration(parent_personality)).clamp(0.0, 1.0)
}

/// Deterministic daily snapshot of direct stakes, effective control,
/// controlling parents, and cycle-safe ultimate (look-through) ownership.
#[derive(Debug, Clone, Default)]
pub struct OwnershipGraph {
    /// `child_firm_id -> (holder_actor -> direct stake fraction)`.
    pub direct: BTreeMap<usize, BTreeMap<Actor, f64>>,
    /// `parent_firm_id -> (child_firm_id -> direct stake fraction)`.
    pub firm_children: BTreeMap<usize, BTreeMap<usize, f64>>,
    /// `(parent_firm_id, child_firm_id) -> effective_control in [0, 1]`.
    pub effective_control: BTreeMap<(usize, usize), f64>,
    /// `child_firm_id -> controlling_parent_firm_id` (highest effective_control >= 0.5, ties to lowest id).
    pub controlling_parent: BTreeMap<usize, usize>,
    /// `firm_id -> (terminal_actor -> ultimate look-through stake)`.
    /// Terminal actors are non-firm holders (`Pop`, `Nation`, `Institution`).
    pub ultimate: BTreeMap<usize, BTreeMap<Actor, f64>>,
    /// Live group firms (`Association`, `Trust`, `Guild`) exempt from parent oversight & control.
    pub group_firms: BTreeSet<usize>,
    /// Live firms with membership-restricted shares.
    pub restricted_firms: BTreeSet<usize>,
}

impl OwnershipGraph {
    /// Builds the graph from slice views (as used inside `Market::market_day`).
    pub fn build_from_slices(market: &Market, pops: &[Pop], firms: &[Firm]) -> Self {
        let mut live_firms: BTreeMap<usize, &Firm> = BTreeMap::new();
        for firm in firms {
            if !firm.is_dead() && !firm.is_foreign_trader() {
                live_firms.insert(firm.id, firm);
            }
        }
        let mut pop_map: BTreeMap<usize, &Pop> = BTreeMap::new();
        for pop in pops {
            pop_map.insert(pop.id, pop);
        }
        Self::build_inner(market, &pop_map, &live_firms)
    }

    /// Builds the graph from actor maps (as used inside `PlayState`).
    pub fn build_from_maps(
        market: &Market,
        pops: &HashMap<usize, Pop>,
        firms: &HashMap<usize, Firm>,
    ) -> Self {
        let mut live_firms: BTreeMap<usize, &Firm> = BTreeMap::new();
        for (&id, firm) in firms {
            if !firm.is_dead() && !firm.is_foreign_trader() {
                live_firms.insert(id, firm);
            }
        }
        let mut pop_map: BTreeMap<usize, &Pop> = BTreeMap::new();
        for (&id, pop) in pops {
            pop_map.insert(id, pop);
        }
        Self::build_inner(market, &pop_map, &live_firms)
    }

    fn build_inner(
        market: &Market,
        pops: &BTreeMap<usize, &Pop>,
        firms: &BTreeMap<usize, &Firm>,
    ) -> Self {
        let mut graph = Self::default();

        // 0. Record group firms and membership-restricted firms.
        for (&firm_id, firm) in firms {
            if firm.is_group_firm() {
                graph.group_firms.insert(firm_id);
            }
            if firm.is_membership_restricted() {
                graph.restricted_firms.insert(firm_id);
            }
        }

        // 1. Direct stakes from live share units, falling back to market.ownership rows.
        for (&firm_id, _firm) in firms {
            let share = share_id(firm_id);
            let mut raw: BTreeMap<Actor, f64> = BTreeMap::new();

            for (&pop_id, pop) in pops {
                let held = pop.holding(share);
                if held > 1e-9 {
                    raw.insert(Actor::Pop(pop_id), held);
                }
            }
            for (&other_id, other) in firms {
                if other_id == firm_id {
                    continue;
                }
                let held = other.holding(share);
                if held > 1e-9 {
                    raw.insert(Actor::Firm(other_id), held);
                }
            }

            // Fallback to ownership rows when no share units exist for this firm.
            if raw.is_empty() {
                for row in &market.ownership {
                    if row.subject == OwnershipSubject::Firm(firm_id) && row.fraction > 1e-9 {
                        match row.holder {
                            Actor::Pop(pid) if pops.contains_key(&pid) => {
                                *raw.entry(Actor::Pop(pid)).or_insert(0.0) += row.fraction;
                            }
                            Actor::Firm(fid) if fid != firm_id && firms.contains_key(&fid) => {
                                *raw.entry(Actor::Firm(fid)).or_insert(0.0) += row.fraction;
                            }
                            Actor::Nation(nid) => {
                                *raw.entry(Actor::Nation(nid)).or_insert(0.0) += row.fraction;
                            }
                            _ => {}
                        }
                    }
                }
            }

            let total: f64 = raw.values().sum();
            if total > 1e-9 {
                let mut stakes = BTreeMap::new();
                for (actor, units) in raw {
                    let frac = units / total;
                    if frac > 1e-12 {
                        stakes.insert(actor, frac);
                        if let Actor::Firm(parent_id) = actor {
                            graph
                                .firm_children
                                .entry(parent_id)
                                .or_default()
                                .insert(firm_id, frac);
                        }
                    }
                }
                graph.direct.insert(firm_id, stakes);
            }
        }

        // 2. Effective control on each (parent -> child) firm link.
        for (&parent_id, children) in &graph.firm_children {
            let Some(parent) = firms.get(&parent_id) else {
                continue;
            };
            for (&child_id, &stake) in children {
                let ctrl = compute_effective_control(stake, &parent.personality);
                graph.effective_control.insert((parent_id, child_id), ctrl);
            }
        }

        // 3. Controlling parent per child: highest effective_control >= 0.5, ties to lowest parent id.
        // Group firms (Association, Trust, Guild) are exempt from controlling-parent status.
        for &child_id in firms.keys() {
            if graph.group_firms.contains(&child_id) {
                continue;
            }
            let mut best: Option<(usize, f64)> = None;
            for (&parent_id, children) in &graph.firm_children {
                if !children.contains_key(&child_id) {
                    continue;
                }
                let ctrl = graph.effective_control_of(parent_id, child_id);
                if ctrl + 1e-12 >= CONTROLLING_PARENT_THRESHOLD {
                    let better = match best {
                        None => true,
                        Some((best_id, best_ctrl)) => {
                            ctrl > best_ctrl + 1e-12
                                || ((ctrl - best_ctrl).abs() <= 1e-12 && parent_id < best_id)
                        }
                    };
                    if better {
                        best = Some((parent_id, ctrl));
                    }
                }
            }
            if let Some((parent_id, _)) = best {
                graph.controlling_parent.insert(child_id, parent_id);
            }
        }

        // 4. Cycle-safe Leontief look-through: U = (I - S)^-1 * D_terminal.
        //    Iterates U^(k+1)[child] = D_terminal[child] + sum_{parent} S[child][parent] * U^(k)[parent].
        let mut terminal_direct: BTreeMap<usize, BTreeMap<Actor, f64>> = BTreeMap::new();
        let mut firm_parents: BTreeMap<usize, Vec<(usize, f64)>> = BTreeMap::new();
        for (&child_id, holders) in &graph.direct {
            let mut term = BTreeMap::new();
            let mut parents = Vec::new();
            for (&actor, &frac) in holders {
                match actor {
                    Actor::Firm(pid) => parents.push((pid, frac)),
                    other => {
                        *term.entry(other).or_insert(0.0) += frac;
                    }
                }
            }
            terminal_direct.insert(child_id, term);
            if !parents.is_empty() {
                firm_parents.insert(child_id, parents);
            }
        }

        let mut u = terminal_direct.clone();
        for _ in 0..LEONTIEF_MAX_ITERS {
            let mut next: BTreeMap<usize, BTreeMap<Actor, f64>> = BTreeMap::new();
            let mut max_diff = 0.0_f64;

            for (&child_id, base) in &terminal_direct {
                let mut acc = base.clone();
                if let Some(parents) = firm_parents.get(&child_id) {
                    for &(parent_id, stake) in parents {
                        if let Some(parent_u) = u.get(&parent_id) {
                            for (&actor, &val) in parent_u {
                                *acc.entry(actor).or_insert(0.0) += stake * val;
                            }
                        }
                    }
                }
                // Check convergence against previous u[child_id].
                let prev = u.get(&child_id);
                for (&actor, &val) in &acc {
                    let old = prev.and_then(|m| m.get(&actor)).copied().unwrap_or(0.0);
                    max_diff = max_diff.max((val - old).abs());
                }
                if let Some(prev_map) = prev {
                    for (&actor, &old) in prev_map {
                        if !acc.contains_key(&actor) {
                            max_diff = max_diff.max(old.abs());
                        }
                    }
                }
                next.insert(child_id, acc);
            }

            u = next;
            if max_diff < LEONTIEF_EPS {
                break;
            }
        }

        // Clamp minor floating-point overshoot above 1.0.
        for map in u.values_mut() {
            let sum: f64 = map.values().sum();
            if sum > 1.0 + 1e-12 {
                for v in map.values_mut() {
                    *v /= sum;
                }
            }
        }
        graph.ultimate = u;

        graph
    }

    /// Direct holders of `firm_id` and their normalized stake fractions.
    pub fn direct_holders(&self, firm_id: usize) -> Option<&BTreeMap<Actor, f64>> {
        self.direct.get(&firm_id)
    }

    /// Direct stake fraction that `owner` holds in `firm_id`.
    pub fn stake(&self, owner: Actor, firm_id: usize) -> f64 {
        self.direct
            .get(&firm_id)
            .and_then(|m| m.get(&owner))
            .copied()
            .unwrap_or(0.0)
    }

    /// Effective control `parent_id` exercises over `child_id` in `[0, 1]`.
    pub fn effective_control_of(&self, parent_id: usize, child_id: usize) -> f64 {
        self.effective_control
            .get(&(parent_id, child_id))
            .copied()
            .unwrap_or(0.0)
    }

    /// Controlling parent firm id of `child_id`, if any firm has `effective_control >= 0.5`.
    /// Firms covered by a charter or monopoly charter held by holder.
    ///
    /// Includes holder itself, every direct and transitive child/subfirm whose
    /// controlling parent chain leads to it, and, when a covered firm is a group
    /// firm (Association, Guild, Trust), its member firms (firm holders of the
    /// group that do not themselves control it) and their children. Traversal is
    /// cycle-safe via a visited set and only ever walks downward, so coverage
    /// never leaks from a member upward to its owners or sideways to non-members.
    pub fn charter_covered_firms(&self, holder: usize) -> BTreeSet<usize> {
        let mut visited: BTreeSet<usize> = BTreeSet::new();
        let mut stack = vec![holder];
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            // Controlled children.
            for (&child, &parent) in &self.controlling_parent {
                if parent == id && !visited.contains(&child) {
                    stack.push(child);
                }
            }
            // Group members: firm holders of a group firm, excluding any firm that
            // controls the group (an owner above it, not a member).
            if self.group_firms.contains(&id) {
                if let Some(holders) = self.direct.get(&id) {
                    for (actor, &stake) in holders {
                        if let Actor::Firm(member) = *actor {
                            if stake <= 0.0 || member == id || visited.contains(&member) {
                                continue;
                            }
                            let controls_group = self.effective_control_of(member, id) + 1e-12
                                >= CONTROLLING_PARENT_THRESHOLD;
                            if !controls_group {
                                stack.push(member);
                            }
                        }
                    }
                }
            }
        }
        visited
    }

    /// Whether seller is covered by a charter held by holder (itself, a
    /// descendant, or a member of a covered group and its descendants).
    pub fn charter_covers(&self, holder: Actor, seller: Actor) -> bool {
        if holder == seller {
            return true;
        }
        match (holder, seller) {
            (Actor::Firm(h), Actor::Firm(s)) => self.charter_covered_firms(h).contains(&s),
            _ => false,
        }
    }

    pub fn controlling_parent_of(&self, child_id: usize) -> Option<usize> {
        self.controlling_parent.get(&child_id).copied()
    }

    /// Children of `parent_id` as `(child_id, stake, effective_control)` in ascending `child_id` order.
    pub fn children_of(&self, parent_id: usize) -> Vec<(usize, f64, f64)> {
        let Some(children) = self.firm_children.get(&parent_id) else {
            return Vec::new();
        };
        children
            .iter()
            .map(|(&child_id, &stake)| (child_id, stake, self.effective_control_of(parent_id, child_id)))
            .collect()
    }

    /// Firm parents of `child_id` as `(parent_id, stake, effective_control)` in ascending `parent_id` order.
    pub fn parents_of(&self, child_id: usize) -> Vec<(usize, f64, f64)> {
        let Some(holders) = self.direct.get(&child_id) else {
            return Vec::new();
        };
        holders
            .iter()
            .filter_map(|(&actor, &stake)| match actor {
                Actor::Firm(parent_id) => {
                    Some((parent_id, stake, self.effective_control_of(parent_id, child_id)))
                }
                _ => None,
            })
            .collect()
    }

    /// Ultimate (look-through) terminal holders of `firm_id`.
    pub fn ultimate_holders(&self, firm_id: usize) -> Option<&BTreeMap<Actor, f64>> {
        self.ultimate.get(&firm_id)
    }

    /// Primary pop owner of `firm_id`: largest direct pop holder, falling back
    /// to largest ultimate pop holder (ties to lowest pop id).
    pub fn primary_pop_owner(&self, firm_id: usize) -> Option<usize> {
        let best_in = |map: &BTreeMap<Actor, f64>| -> Option<usize> {
            let mut best: Option<(usize, f64)> = None;
            for (&actor, &frac) in map {
                if let Actor::Pop(pid) = actor {
                    if frac > 1e-12 {
                        let better = match best {
                            None => true,
                            Some((bid, bf)) => frac > bf + 1e-12 || ((frac - bf).abs() <= 1e-12 && pid < bid),
                        };
                        if better {
                            best = Some((pid, frac));
                        }
                    }
                }
            }
            best.map(|(pid, _)| pid)
        };
        self.direct
            .get(&firm_id)
            .and_then(best_in)
            .or_else(|| self.ultimate.get(&firm_id).and_then(best_in))
    }

    /// Whether `pop_id` directly holds shares in any live firm in the graph.
    pub fn pop_owns_live_firm(&self, pop_id: usize) -> bool {
        let actor = Actor::Pop(pop_id);
        self.direct
            .values()
            .any(|holders| holders.get(&actor).copied().unwrap_or(0.0) > 1e-12)
    }

    /// Whether the firm-to-firm ownership subgraph contains any cycle.
    pub fn has_cycle(&self) -> bool {
        // Standard 3-color DFS over firm_children.
        let mut color: BTreeMap<usize, u8> = BTreeMap::new(); // 0=unvisited, 1=visiting, 2=done
        let nodes: BTreeSet<usize> = self.firm_children.keys().copied().collect();
        for start in nodes {
            if color.get(&start).copied().unwrap_or(0) != 0 {
                continue;
            }
            if self.dfs_cycle(start, &mut color) {
                return true;
            }
        }
        false
    }

    fn dfs_cycle(&self, u: usize, color: &mut BTreeMap<usize, u8>) -> bool {
        color.insert(u, 1);
        if let Some(children) = self.firm_children.get(&u) {
            for &v in children.keys() {
                let c = color.get(&v).copied().unwrap_or(0);
                if c == 1 || (c == 0 && self.dfs_cycle(v, color)) {
                    return true;
                }
            }
        }
        color.insert(u, 2);
        false
    }
}


/// Drifts every live firm's personality 1 step toward its direct holders
/// (pops and owning firms), using a start-of-step snapshot so parent drift
/// does not cascade into children on the same day and cycles cannot feed back.
///
/// An owning firm's weight is `stake * effective_control(parent, child)`, so
/// passive stakes below the control threshold impart zero personality drift.
pub fn drift_firms_one_step(
    graph: &OwnershipGraph,
    pops: &HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
    inherit_rate: f64,
) {
    let snapshot: BTreeMap<usize, Personality> = firms
        .iter()
        .filter(|(_, f)| !f.is_dead())
        .map(|(&id, f)| (id, f.personality))
        .collect();
    for &fid in snapshot.keys() {
        let Some(holders) = graph.direct_holders(fid) else {
            continue;
        };
        let owners: Vec<(Personality, f64)> = holders
            .iter()
            .filter_map(|(&actor, &stake)| match actor {
                Actor::Pop(pid) => pops.get(&pid).map(|p| (p.personality, stake)),
                Actor::Firm(parent_id) => {
                    let ctrl = graph.effective_control_of(parent_id, fid);
                    let eff_weight = stake * ctrl;
                    if eff_weight > 1e-12 {
                        snapshot.get(&parent_id).map(|&p| (p, eff_weight))
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .collect();
        if let Some(firm) = firms.get_mut(&fid) {
            firm.drift_personality(&owners, inherit_rate);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::firm::FirmPRow;
    use crate::game::pop_property::PopPRow;

    #[test]
    fn control_cap_matches_piecewise_schedule() {
        assert_eq!(control_cap(0.0), 0.0);
        assert_eq!(control_cap(0.19), 0.0);
        assert!((control_cap(0.20) - 0.0).abs() < 1e-12);
        assert!((control_cap(0.35) - 0.25).abs() < 1e-12);
        assert!((control_cap(0.50) - 0.50).abs() < 1e-12);
        assert!((control_cap(0.585) - 0.75).abs() < 1e-12);
        assert!((control_cap(0.67) - 1.0).abs() < 1e-12);
        assert_eq!(control_cap(1.0), 1.0);
    }

    #[test]
    fn effective_control_and_controlling_parent_respect_centralization_and_tiebreak() {
        let market = Market::new(1);
        let mut pop1 = Pop::new(1);
        pop1.property.insert(share_id(1), PopPRow::new(10.0));
        pop1.property.insert(share_id(2), PopPRow::new(10.0));

        let mut p1 = Firm::new(1, "Parent1".into());
        p1.personality.centralization = 1.0; // desired_integration = 1.0
        p1.property.insert(share_id(3), FirmPRow::new().with_quantity(5.0));

        let mut p2 = Firm::new(2, "Parent2".into());
        p2.personality.centralization = 1.0; // desired_integration = 1.0
        p2.property.insert(share_id(3), FirmPRow::new().with_quantity(5.0));

        let child = Firm::new(3, "Child".into());

        let g = OwnershipGraph::build_from_slices(&market, &[pop1], &[p1, p2, child]);
        // Both parents hold 50% stake -> cap = 0.5, integration = 1.0 -> ctrl = 0.5.
        assert!((g.effective_control_of(1, 3) - 0.5).abs() < 1e-9);
        assert!((g.effective_control_of(2, 3) - 0.5).abs() < 1e-9);
        // Tie goes to lowest firm id (1).
        assert_eq!(g.controlling_parent_of(3), Some(1));
    }

    #[test]
    fn leontief_lookthrough_handles_chains_and_cycles_safely() {
        let market = Market::new(1);
        // Pop 1 holds 50% of Firm 1; Firm 2 holds 50% of Firm 1.
        // Pop 2 holds 50% of Firm 2; Firm 1 holds 50% of Firm 2.
        // Analytic solution: U[1] = 0.5*P1 + 0.5*(0.5*P2 + 0.5*U[1]) => 0.75*U[1] = 0.5*P1 + 0.25*P2
        // => U[1] = (2/3 P1, 1/3 P2), U[2] = (1/3 P1, 2/3 P2).
        let mut pop1 = Pop::new(1);
        pop1.property.insert(share_id(1), PopPRow::new(5.0));
        let mut pop2 = Pop::new(2);
        pop2.property.insert(share_id(2), PopPRow::new(5.0));

        let mut f1 = Firm::new(1, "F1".into());
        f1.property.insert(share_id(2), FirmPRow::new().with_quantity(5.0));
        let mut f2 = Firm::new(2, "F2".into());
        f2.property.insert(share_id(1), FirmPRow::new().with_quantity(5.0));

        let g = OwnershipGraph::build_from_slices(&market, &[pop1, pop2], &[f1, f2]);
        assert!(g.has_cycle());

        let u1 = g.ultimate_holders(1).expect("u1");
        assert!((u1[&Actor::Pop(1)] - 2.0 / 3.0).abs() < 1e-7);
        assert!((u1[&Actor::Pop(2)] - 1.0 / 3.0).abs() < 1e-7);

        let u2 = g.ultimate_holders(2).expect("u2");
        assert!((u2[&Actor::Pop(1)] - 1.0 / 3.0).abs() < 1e-7);
        assert!((u2[&Actor::Pop(2)] - 2.0 / 3.0).abs() < 1e-7);
    }

    #[test]
    fn pure_firm_cycle_without_pop_does_not_nan_or_panic() {
        let market = Market::new(1);
        let mut f1 = Firm::new(1, "F1".into());
        f1.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));
        let mut f2 = Firm::new(2, "F2".into());
        f2.property.insert(share_id(1), FirmPRow::new().with_quantity(10.0));

        let g = OwnershipGraph::build_from_slices(&market, &[], &[f1, f2]);
        assert!(g.has_cycle());
        assert!(g.ultimate_holders(1).is_some_and(|m| m.is_empty()));
        assert!(g.ultimate_holders(2).is_some_and(|m| m.is_empty()));
    }

    #[test]
    fn personality_drift_is_strictly_one_step_per_day() {
        let market = Market::new(1);
        let mut pop = Pop::new(1);
        pop.personality.aggression = 1.0;
        pop.property.insert(share_id(1), PopPRow::new(10.0));

        let mut parent = Firm::new(1, "Parent".into());
        parent.personality.aggression = 0.0;
        parent.personality.centralization = 1.0; // full control over child
        parent.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));

        let mut child = Firm::new(2, "Child".into());
        child.personality.aggression = -1.0;

        let pops: HashMap<usize, Pop> = [(1, pop)].into_iter().collect();
        let mut firms: HashMap<usize, Firm> = [(1, parent), (2, child)].into_iter().collect();
        let g = OwnershipGraph::build_from_maps(&market, &pops, &firms);

        drift_firms_one_step(&g, &pops, &mut firms, 0.1);
        // Pop (1.0) pulls parent (0.0) 10% -> 0.1.
        assert!((firms[&1].personality.aggression - 0.1).abs() < 1e-9);
        // Child (-1.0) sees parent's START-OF-DAY aggression (0.0), NOT 0.1 -> -0.9.
        assert!((firms[&2].personality.aggression - (-0.9)).abs() < 1e-9);
    }

    fn charter_firm(id: usize, structure: crate::game::firm_structure::FirmStructure) -> Firm {
        let mut f = Firm::new(id, format!("F{id}"));
        f.personality.centralization = 1.0;
        f.structure = structure;
        f
    }

    fn charter_nation(holder: usize, monopoly: bool) -> crate::game::nation::Nation {
        let mut nation = crate::game::nation::Nation::new(1, "N");
        let target = crate::game::module::GoodTarget { goods: vec![50], ..Default::default() };
        if monopoly {
            nation.modules.push(crate::game::module::Module::MonopolyCharter { target, holder: Actor::Firm(holder) });
        } else {
            nation.modules.push(crate::game::module::Module::Charter { target, holders: vec![Actor::Firm(holder)] });
        }
        nation
    }

    #[test]
    fn charter_and_monopoly_cover_child_and_grandchild_subfirms() {
        use crate::game::firm_structure::FirmStructure::Standard;
        let market = Market::new(1);
        let mut pop = Pop::new(1);
        pop.property.insert(share_id(1), PopPRow::new(10.0));
        let mut parent = charter_firm(1, Standard);
        parent.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));
        let mut child = charter_firm(2, Standard);
        child.property.insert(share_id(3), FirmPRow::new().with_quantity(10.0));
        let grandchild = charter_firm(3, Standard);
        let outsider = charter_firm(4, Standard);
        let firms = [parent, child, grandchild, outsider];
        let g = OwnershipGraph::build_from_slices(&market, &[pop], &firms);
        assert_eq!(g.controlling_parent_of(2), Some(1));
        assert_eq!(g.controlling_parent_of(3), Some(2));
        for monopoly in [false, true] {
            let nation = charter_nation(1, monopoly);
            for id in [1usize, 2, 3] {
                assert!(nation.may_sell_with_ownership(Actor::Firm(id), 50, &[], Some(&g)), "firm {id} covered, monopoly={monopoly}");
            }
            assert!(!nation.may_sell_with_ownership(Actor::Firm(4), 50, &[], Some(&g)), "outsider blocked");
            assert!(!nation.may_sell(Actor::Firm(2), 50, &[]), "without ownership only the holder itself is covered");
        }
        // A child's charter does not leak upward to its parent.
        let nation = charter_nation(3, true);
        assert!(!nation.may_sell_with_ownership(Actor::Firm(1), 50, &[], Some(&g)));
    }

    #[test]
    fn group_monopoly_charter_covers_members_and_their_children_but_not_outsiders_or_owners() {
        use crate::game::firm_structure::FirmStructure::{Association, Guild, Standard, Trust};
        for group_kind in [Association, Guild, Trust] {
            let market = Market::new(1);
            let group = charter_firm(10, group_kind);
            // Members hold the group's membership shares; an outside holding firm controls nothing else.
            let mut m1 = charter_firm(1, Standard);
            m1.property.insert(share_id(10), FirmPRow::new().with_quantity(1.0));
            m1.property.insert(share_id(4), FirmPRow::new().with_quantity(10.0));
            let mut m2 = charter_firm(2, Standard);
            m2.property.insert(share_id(10), FirmPRow::new().with_quantity(1.0));
            let child_of_member = charter_firm(4, Standard);
            let outsider = charter_firm(3, Standard);
            // An owner above the group: holds most of the group's shares with full control.
            let mut owner = charter_firm(20, Standard);
            owner.property.insert(share_id(10), FirmPRow::new().with_quantity(20.0));
            let firms = [group, m1, m2, child_of_member, outsider, owner];
            let g = OwnershipGraph::build_from_slices(&market, &[], &firms);
            assert!(g.group_firms.contains(&10));
            let nation = charter_nation(10, true);
            for id in [10usize, 1, 2, 4] {
                assert!(nation.may_sell_with_ownership(Actor::Firm(id), 50, &[], Some(&g)), "{group_kind:?}: firm {id} should be covered");
            }
            assert!(!nation.may_sell_with_ownership(Actor::Firm(3), 50, &[], Some(&g)), "{group_kind:?}: outside firm in same industry blocked");
            assert!(!nation.may_sell_with_ownership(Actor::Firm(20), 50, &[], Some(&g)), "{group_kind:?}: controlling owner above the group not covered");
            // A member's charter does not leak upward to the group or sideways to other members.
            let member_nation = charter_nation(1, true);
            assert!(!member_nation.may_sell_with_ownership(Actor::Firm(10), 50, &[], Some(&g)));
            assert!(!member_nation.may_sell_with_ownership(Actor::Firm(2), 50, &[], Some(&g)));
        }
    }

    #[test]
    fn charter_coverage_terminates_on_mutual_ownership_cycles() {
        use crate::game::firm_structure::FirmStructure::{Association, Standard};
        let market = Market::new(1);
        // Group 10 and members 1, 2 hold each other in cycles; 1 and 2 also cross-hold.
        let mut group = charter_firm(10, Association);
        group.property.insert(share_id(1), FirmPRow::new().with_quantity(5.0));
        group.property.insert(share_id(2), FirmPRow::new().with_quantity(5.0));
        let mut m1 = charter_firm(1, Standard);
        m1.property.insert(share_id(10), FirmPRow::new().with_quantity(1.0));
        m1.property.insert(share_id(2), FirmPRow::new().with_quantity(5.0));
        let mut m2 = charter_firm(2, Standard);
        m2.property.insert(share_id(10), FirmPRow::new().with_quantity(1.0));
        m2.property.insert(share_id(1), FirmPRow::new().with_quantity(5.0));
        let g = OwnershipGraph::build_from_slices(&market, &[], &[group, m1, m2]);
        let covered = g.charter_covered_firms(10);
        assert!(covered.contains(&10));
        assert!(covered.len() <= 3);
        let _ = g.charter_covered_firms(1);
        let _ = g.charter_covered_firms(2);
    }
}
