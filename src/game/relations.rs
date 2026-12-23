//! Sparse asymmetric actor-to-actor relations and public local/foreign reputation.
//!
//! Design invariants:
//! - Only non-pop actors (Firm, Institution, Nation, excluding the transient
//!   foreign trader) hold pairwise directional relations.
//! - All live domestic actors (Pop, Firm, Institution, Nation) can hold
//!   public local_reputation (pops have reputation alone, no pairwise relations).
//! - foreign_reputation tracks standing with external markets and foreign lenders
//!   (primarily Nation and BorderMerchant firms).
//! - All values are clamped to [-1.0, 1.0] with neutral 0.0, gentle daily decay,
//!   daily symmetry drift between (A -> B) and (B -> A), and sparse pruning.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::game::actor::Actor;
use crate::game::config::RelationsConfig;
use crate::game::trade::FOREIGN_TRADER_ID;

/// Whether actor participates in pairwise directional relations.
///
/// Pops and the transient foreign trader are excluded so the relation graph
/// stays compact and focused on organizations (firms, institutions, nations).
#[inline]
pub fn can_hold_relations(actor: Actor) -> bool {
    match actor {
        Actor::Firm(id) => id != FOREIGN_TRADER_ID,
        Actor::Institution(_) | Actor::Nation(_) => true,
        Actor::Pop(_) => false,
    }
}

/// Whether actor can hold public local_reputation or foreign_reputation.
///
/// Every domestic actor (including all pops) qualifies; only the transient
/// foreign trader is excluded.
#[inline]
pub fn can_hold_reputation(actor: Actor) -> bool {
    !matches!(actor, Actor::Firm(id) if id == FOREIGN_TRADER_ID)
}

/// Sparse store of directional relations and public reputations for one market.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RelationsStore {
    /// Directional relations (from, to) -> score in [-1.0, 1.0].
    /// Non-pop actors only; neutral 0.0 entries are omitted.
    pub relations: BTreeMap<(Actor, Actor), f64>,
    /// Public local reputation in [-1.0, 1.0] for all domestic actors.
    pub local_reputation: BTreeMap<Actor, f64>,
    /// Public foreign reputation in [-1.0, 1.0] (external trade & sovereign borrowing).
    pub foreign_reputation: BTreeMap<Actor, f64>,
}

impl RelationsStore {
    /// Directional relation from `from` toward `to` (0.0 if absent or ineligible).
    #[inline]
    pub fn relation(&self, from: Actor, to: Actor) -> f64 {
        if from == to || !can_hold_relations(from) || !can_hold_relations(to) {
            return 0.0;
        }
        self.relations.get(&(from, to)).copied().unwrap_or(0.0)
    }

    /// Sets directional relation (from -> to), clamping to [-1.0, 1.0].
    /// No-op for self-pairs, pops, or the foreign trader.
    pub fn set_relation(&mut self, from: Actor, to: Actor, value: f64) {
        if from == to || !can_hold_relations(from) || !can_hold_relations(to) || !value.is_finite() {
            return;
        }
        let clamped = value.clamp(-1.0, 1.0);
        if clamped == 0.0 {
            self.relations.remove(&(from, to));
        } else {
            self.relations.insert((from, to), clamped);
        }
    }

    /// Adds delta to directional relation (from -> to).
    pub fn add_relation(&mut self, from: Actor, to: Actor, delta: f64) {
        if from == to
            || !can_hold_relations(from)
            || !can_hold_relations(to)
            || !delta.is_finite()
            || delta == 0.0
        {
            return;
        }
        let next = (self.relation(from, to) + delta).clamp(-1.0, 1.0);
        if next == 0.0 {
            self.relations.remove(&(from, to));
        } else {
            self.relations.insert((from, to), next);
        }
    }

    /// Adds delta to both (a -> b) and (b -> a).
    pub fn add_mutual_relation(&mut self, a: Actor, b: Actor, delta: f64) {
        self.add_relation(a, b, delta);
        self.add_relation(b, a, delta);
    }

    /// Public local reputation of actor in [-1.0, 1.0].
    #[inline]
    pub fn local_reputation(&self, actor: Actor) -> f64 {
        if !can_hold_reputation(actor) {
            return 0.0;
        }
        self.local_reputation.get(&actor).copied().unwrap_or(0.0)
    }

    /// Adds delta to actor's public local reputation.
    pub fn add_local_reputation(&mut self, actor: Actor, delta: f64) {
        if !can_hold_reputation(actor) || !delta.is_finite() || delta == 0.0 {
            return;
        }
        let next = (self.local_reputation(actor) + delta).clamp(-1.0, 1.0);
        if next == 0.0 {
            self.local_reputation.remove(&actor);
        } else {
            self.local_reputation.insert(actor, next);
        }
    }

    /// Public foreign reputation of actor in [-1.0, 1.0].
    #[inline]
    pub fn foreign_reputation(&self, actor: Actor) -> f64 {
        if !can_hold_reputation(actor) {
            return 0.0;
        }
        self.foreign_reputation.get(&actor).copied().unwrap_or(0.0)
    }

    /// Adds delta to actor's public foreign reputation.
    pub fn add_foreign_reputation(&mut self, actor: Actor, delta: f64) {
        if !can_hold_reputation(actor) || !delta.is_finite() || delta == 0.0 {
            return;
        }
        let next = (self.foreign_reputation(actor) + delta).clamp(-1.0, 1.0);
        if next == 0.0 {
            self.foreign_reputation.remove(&actor);
        } else {
            self.foreign_reputation.insert(actor, next);
        }
    }

    /// True when both (a -> b) and (b -> a) are at least min.
    #[inline]
    pub fn has_mutual_relation_at_least(&self, a: Actor, b: Actor, min: f64) -> bool {
        self.relation(a, b) + 1e-12 >= min && self.relation(b, a) + 1e-12 >= min
    }

    /// Effective affinity of viewer toward target in [-1.0, 1.0].
    ///
    /// - Non-pop viewers blend their direct relation (viewer -> target) (65%)
    ///   with target's public local_reputation (35%).
    /// - Pop viewers (who have no pairwise relations) use target's public
    ///   local_reputation directly.
    #[inline]
    pub fn affinity(&self, viewer: Actor, target: Actor) -> f64 {
        if viewer == target {
            return 0.0;
        }
        let rep = self.local_reputation(target);
        if can_hold_relations(viewer) && can_hold_relations(target) {
            (0.65 * self.relation(viewer, target) + 0.35 * rep).clamp(-1.0, 1.0)
        } else {
            rep.clamp(-1.0, 1.0)
        }
    }

    /// Runs one daily step:
    /// 1. Pulls asymmetric pairs (a -> b) and (b -> a) slightly toward their midpoint.
    /// 2. Gently decays relations, local reputation, and foreign reputation toward 0.0.
    /// 3. Prunes near-zero entries below cfg.prune_epsilon.
    pub fn daily_step(&mut self, cfg: &RelationsConfig) {
        let drift = cfg.symmetry_drift.clamp(0.0, 1.0);
        if drift > 0.0 && !self.relations.is_empty() {
            let mut pairs: BTreeSet<(Actor, Actor)> = BTreeSet::new();
            for &(a, b) in self.relations.keys() {
                if a < b {
                    pairs.insert((a, b));
                } else if b < a {
                    pairs.insert((b, a));
                }
            }
            for (a, b) in pairs {
                let ab = self.relations.get(&(a, b)).copied().unwrap_or(0.0);
                let ba = self.relations.get(&(b, a)).copied().unwrap_or(0.0);
                if (ab - ba).abs() > 1e-12 {
                    let mid = 0.5 * (ab + ba);
                    let next_ab = (ab + (mid - ab) * drift).clamp(-1.0, 1.0);
                    let next_ba = (ba + (mid - ba) * drift).clamp(-1.0, 1.0);
                    self.relations.insert((a, b), next_ab);
                    self.relations.insert((b, a), next_ba);
                }
            }
        }

        let keep = 1.0 - cfg.daily_decay.clamp(0.0, 1.0);
        let eps = cfg.prune_epsilon.max(0.0);

        self.relations.retain(|_, v| {
            *v *= keep;
            v.is_finite() && v.abs() >= eps
        });
        self.local_reputation.retain(|_, v| {
            *v *= keep;
            v.is_finite() && v.abs() >= eps
        });
        self.foreign_reputation.retain(|_, v| {
            *v *= keep;
            v.is_finite() && v.abs() >= eps
        });
    }

    /// Removes all relations and reputations involving actor.
    pub fn remove_actor(&mut self, actor: Actor) {
        self.local_reputation.remove(&actor);
        self.foreign_reputation.remove(&actor);
        self.relations.retain(|&(from, to), _| from != actor && to != actor);
    }

    /// Merges from_pop's public reputation into to_pop weighted by household counts,
    /// then removes from_pop.
    pub fn merge_pop_reputation(&mut self, from_pop: usize, to_pop: usize, from_hh: f64, to_hh: f64) {
        if from_pop == to_pop {
            return;
        }
        let from_actor = Actor::Pop(from_pop);
        let to_actor = Actor::Pop(to_pop);
        let w_from = from_hh.max(0.0);
        let w_to = to_hh.max(0.0);
        let total = w_from + w_to;

        if total > 0.0 {
            let from_local = self.local_reputation(from_actor);
            let to_local = self.local_reputation(to_actor);
            let merged_local = (from_local * w_from + to_local * w_to) / total;
            if merged_local.abs() > 1e-12 {
                self.local_reputation.insert(to_actor, merged_local.clamp(-1.0, 1.0));
            } else {
                self.local_reputation.remove(&to_actor);
            }

            let from_foreign = self.foreign_reputation(from_actor);
            let to_foreign = self.foreign_reputation(to_actor);
            let merged_foreign = (from_foreign * w_from + to_foreign * w_to) / total;
            if merged_foreign.abs() > 1e-12 {
                self.foreign_reputation.insert(to_actor, merged_foreign.clamp(-1.0, 1.0));
            } else {
                self.foreign_reputation.remove(&to_actor);
            }
        }
        self.remove_actor(from_actor);
    }
}
