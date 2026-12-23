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

use std::collections::HashMap;

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::{Market, SimEvent};
use crate::game::pop::Pop;
use crate::game::process::InputType;

/// One mid-trade special-offer concession recorded during open-market shopping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpecialOfferRecord {
    pub buyer: Actor,
    pub seller: Actor,
    /// Total coin value of the seller's spread tilt (positive favors buyer -> goodwill;
    /// negative squeezes buyer -> badwill).
    pub seller_concession: f64,
    /// Total coin value of the buyer's spread tilt (positive favors seller -> goodwill;
    /// negative squeezes seller -> badwill).
    pub buyer_concession: f64,
}

/// Computes each live domestic firm's daily special-offer spread tilt in
/// `[-max_tilt, max_tilt]` from its personality.
///
/// Centralizing / low-aggression firms tilt positive (generous offers to build
/// rapport & loyalty); high-aggression firms tilt negative (squeezing the spread).
pub fn compute_special_offer_tilts(firms: &[Firm], cfg: &RelationsConfig) -> BTreeMap<usize, f64> {
    let max_tilt = cfg.special_offer_max_tilt.clamp(0.0, 1.0);
    let mut tilts = BTreeMap::new();
    if max_tilt <= 0.0 {
        return tilts;
    }
    for firm in firms {
        if firm.is_dead() || firm.id == FOREIGN_TRADER_ID {
            continue;
        }
        let raw = (firm.personality.centralization * 0.5 - firm.personality.aggression * 0.7) * max_tilt;
        let tilt = raw.clamp(-max_tilt, max_tilt);
        if tilt.abs() > 1e-6 {
            tilts.insert(firm.id, tilt);
        }
    }
    tilts
}

/// Scale of an actor's purse/turnover used to normalize goodwill without fixed coin constants.
pub fn actor_scale_from_slices(
    actor: Actor,
    coin: usize,
    market: &Market,
    pops: &[Pop],
    firms: &[Firm],
    fallback: f64,
) -> f64 {
    let scale = match actor {
        Actor::Pop(id) => pops
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.holding(coin).max(0.0) + p.day_savings(market).max(0.0))
            .unwrap_or(0.0),
        Actor::Firm(id) => firms
            .iter()
            .find(|f| f.id == id)
            .map(|f| {
                f.holding(coin).max(0.0)
                    + f.budget.sold_value.max(0.0)
                    + f.budget.input_cost.max(0.0)
            })
            .unwrap_or(0.0),
        _ => 0.0,
    };
    scale.max(fallback.abs()).max(1e-6)
}

/// Scale of an actor's purse/turnover from PlayState actor maps.
pub fn actor_scale_from_maps(
    actor: Actor,
    coin: usize,
    market: &Market,
    pops: &HashMap<usize, Pop>,
    firms: &HashMap<usize, Firm>,
    fallback: f64,
) -> f64 {
    let scale = match actor {
        Actor::Pop(id) => pops
            .get(&id)
            .map(|p| p.holding(coin).max(0.0) + p.day_savings(market).max(0.0))
            .unwrap_or(0.0),
        Actor::Firm(id) => firms
            .get(&id)
            .map(|f| {
                f.holding(coin).max(0.0)
                    + f.budget.sold_value.max(0.0)
                    + f.budget.input_cost.max(0.0)
            })
            .unwrap_or(0.0),
        _ => 0.0,
    };
    scale.max(fallback.abs()).max(1e-6)
}

/// Normalized relative size of `amount` against `scale`, clamped to `[0.0, 1.0]`.
#[inline]
pub fn relative_size(amount: f64, scale: f64) -> f64 {
    if !amount.is_finite() || amount <= 0.0 {
        return 0.0;
    }
    (amount / scale.max(1e-6)).clamp(0.0, 1.0)
}

/// Applies goodwill/badwill from mid-trade special offers recorded during open-market shopping.
pub fn apply_special_offer_goodwill(
    relations: &mut RelationsStore,
    cfg: &RelationsConfig,
    records: &[SpecialOfferRecord],
    coin: usize,
    market: &Market,
    pops: &[Pop],
    firms: &[Firm],
) {
    if records.is_empty() || cfg.special_offer_goodwill_scale <= 0.0 {
        return;
    }
    let mut pair_acc: BTreeMap<(Actor, Actor), f64> = BTreeMap::new();
    let cap = cfg.trade_daily_pair_cap.max(0.0);
    for rec in records {
        if rec.buyer == rec.seller {
            continue;
        }
        if rec.seller_concession.abs() > 1e-12 {
            let b_scale = actor_scale_from_slices(rec.buyer, coin, market, pops, firms, rec.seller_concession.abs());
            let rel = relative_size(rec.seller_concession.abs(), b_scale);
            let sign = rec.seller_concession.signum();
            let delta = sign * rel * cfg.special_offer_goodwill_scale;
            if can_hold_relations(rec.buyer) && can_hold_relations(rec.seller) {
                let used = pair_acc.entry((rec.buyer, rec.seller)).or_insert(0.0);
                let room = (cap - used.abs()).max(0.0);
                let applied = delta.clamp(-room, room);
                if applied.abs() > 1e-12 {
                    relations.add_relation(rec.buyer, rec.seller, applied);
                    *used += applied;
                }
            }
            relations.add_local_reputation(rec.seller, delta * 0.5);
        }
        if rec.buyer_concession.abs() > 1e-12 {
            let s_scale = actor_scale_from_slices(rec.seller, coin, market, pops, firms, rec.buyer_concession.abs());
            let rel = relative_size(rec.buyer_concession.abs(), s_scale);
            let sign = rec.buyer_concession.signum();
            let delta = sign * rel * cfg.special_offer_goodwill_scale;
            if can_hold_relations(rec.seller) && can_hold_relations(rec.buyer) {
                let used = pair_acc.entry((rec.seller, rec.buyer)).or_insert(0.0);
                let room = (cap - used.abs()).max(0.0);
                let applied = delta.clamp(-room, room);
                if applied.abs() > 1e-12 {
                    relations.add_relation(rec.seller, rec.buyer, applied);
                    *used += applied;
                }
            }
            relations.add_local_reputation(rec.buyer, delta * 0.5);
        }
    }
}

/// Processes today's `SimEvent::Trade` and `SimEvent::Dividend` events into
/// relative-size-scaled relation and local-reputation nudges, bounded per pair.
pub fn apply_daily_trade_and_dividend_events(
    relations: &mut RelationsStore,
    cfg: &RelationsConfig,
    events: &[SimEvent],
    coin: usize,
    market: &Market,
    pops: &HashMap<usize, Pop>,
    firms: &HashMap<usize, Firm>,
) {
    let cap = cfg.trade_daily_pair_cap.max(0.0);
    let mut pair_gain: BTreeMap<(Actor, Actor), f64> = BTreeMap::new();
    let mut rep_gain: BTreeMap<Actor, f64> = BTreeMap::new();

    let mut add_capped_rel = |rel: &mut RelationsStore, from: Actor, to: Actor, delta: f64| {
        if delta <= 0.0 || !can_hold_relations(from) || !can_hold_relations(to) || from == to {
            return;
        }
        let used = pair_gain.entry((from, to)).or_insert(0.0);
        let take = delta.min((cap - *used).max(0.0));
        if take > 1e-12 {
            rel.add_relation(from, to, take);
            *used += take;
        }
    };

    let mut add_capped_rep = |rel: &mut RelationsStore, actor: Actor, delta: f64| {
        if delta <= 0.0 || !can_hold_reputation(actor) {
            return;
        }
        let used = rep_gain.entry(actor).or_insert(0.0);
        let take = delta.min((cap - *used).max(0.0));
        if take > 1e-12 {
            rel.add_local_reputation(actor, take);
            *used += take;
        }
    };

    for ev in events {
        match *ev {
            SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, money, .. } => {
                if money <= 0.0 || !money.is_finite() {
                    continue;
                }
                let b_actor = if buyer_firm { Actor::Firm(buyer) } else { Actor::Pop(buyer) };
                let s_actor = if seller_firm { Actor::Firm(seller) } else { Actor::Pop(seller) };
                if b_actor == s_actor {
                    continue;
                }
                let b_scale = actor_scale_from_maps(b_actor, coin, market, pops, firms, money);
                let s_scale = actor_scale_from_maps(s_actor, coin, market, pops, firms, money);
                let rel_to_buyer = relative_size(money, b_scale);
                let rel_to_seller = relative_size(money, s_scale);

                if can_hold_relations(b_actor) && can_hold_relations(s_actor) {
                    // Firm <-> Firm trade: directional goodwill scaled to each side's own size.
                    add_capped_rel(relations, b_actor, s_actor, rel_to_buyer * cfg.trade_relation_scale);
                    add_capped_rel(relations, s_actor, b_actor, rel_to_seller * cfg.trade_relation_scale);
                    add_capped_rep(relations, s_actor, rel_to_buyer * cfg.trade_reputation_scale * 0.5);
                    add_capped_rep(relations, b_actor, rel_to_seller * cfg.trade_reputation_scale * 0.5);
                } else if !can_hold_relations(b_actor) && can_hold_relations(s_actor) {
                    // Pop buys from Firm: firm's local reputation scales by how meaningful the trade was to the pop.
                    add_capped_rep(relations, s_actor, rel_to_buyer * cfg.trade_reputation_scale);
                    add_capped_rep(relations, b_actor, rel_to_seller * cfg.trade_reputation_scale * 0.5);
                } else if can_hold_relations(b_actor) && !can_hold_relations(s_actor) {
                    // Firm buys from Pop (e.g. labor/craft): firm's local reputation scales by relative value to the pop.
                    add_capped_rep(relations, b_actor, rel_to_seller * cfg.trade_reputation_scale);
                    add_capped_rep(relations, s_actor, rel_to_buyer * cfg.trade_reputation_scale * 0.5);
                } else {
                    // Pop <-> Pop trade: modest mutual local reputation nudge.
                    add_capped_rep(relations, b_actor, rel_to_seller * cfg.trade_reputation_scale * 0.35);
                    add_capped_rep(relations, s_actor, rel_to_buyer * cfg.trade_reputation_scale * 0.35);
                }
            }
            SimEvent::Dividend { firm, pop, amount } => {
                if amount <= 0.0 || !amount.is_finite() {
                    continue;
                }
                let f_actor = Actor::Firm(firm);
                let p_actor = Actor::Pop(pop);
                let p_scale = actor_scale_from_maps(p_actor, coin, market, pops, firms, amount);
                let rel = relative_size(amount, p_scale);
                add_capped_rep(relations, f_actor, rel * cfg.trade_reputation_scale);
            }
            _ => {}
        }
    }
}

/// Dynamic daily firm diplomacy: live domestic firms actively befriend vertical
/// partners / same-industry peers (when centralizing or low-aggression) or
/// antagonize same-industry rivals (when high-aggression).
pub fn run_firm_diplomacy(
    factuals: &Factuals,
    market: &mut Market,
    firms: &HashMap<usize, Firm>,
) {
    let cfg = &factuals.config.relations;
    let max_actions = cfg.diplomacy_max_actions_per_firm;
    if max_actions == 0 {
        return;
    }

    let mut live_ids: Vec<usize> = market
        .firms
        .iter()
        .copied()
        .filter(|id| firms.get(id).is_some_and(|f| !f.is_dead() && f.id != FOREIGN_TRADER_ID))
        .collect();
    live_ids.sort_unstable();
    if live_ids.len() < 2 {
        return;
    }

    // Precompute industry tags, produced outputs, and consumed inputs per live firm.
    let mut industries: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let mut inputs: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut outputs: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for &id in &live_ids {
        let firm = &firms[&id];
        industries.insert(id, crate::game::mutual::firm_industries(firm, factuals));
        let mut ins = BTreeSet::new();
        let mut outs = BTreeSet::new();
        for line in firm.production_lines() {
            if let Some(proc) = factuals.get_process(line.process) {
                for inp in &proc.inputs {
                    if matches!(inp.input_type, InputType::Consumed | InputType::Destroyed) {
                        ins.insert(inp.good);
                    }
                }
                for out in &proc.outputs {
                    outs.insert(out.good);
                }
            }
        }
        inputs.insert(id, ins);
        outputs.insert(id, outs);
    }

    for &fid in &live_ids {
        let firm = &firms[&fid];
        let actor = Actor::Firm(fid);
        let c = firm.personality.centralization;
        let a = firm.personality.aggression;
        let my_ind = &industries[&fid];
        let my_in = &inputs[&fid];
        let my_out = &outputs[&fid];

        // Befriend: centralizing or cooperative (low-aggression) firms.
        if (c >= 0.0 || a <= 0.10) && cfg.diplomacy_befriend_delta > 0.0 {
            let strength = (1.0 - a.max(0.0) * 0.5).clamp(0.25, 1.0);
            let delta = cfg.diplomacy_befriend_delta * strength;
            let mut candidates: Vec<(usize, u8, f64)> = Vec::new();
            for &tid in &live_ids {
                if tid == fid {
                    continue;
                }
                let target = Actor::Firm(tid);
                if market.relations.relation(actor, target) < -0.25 {
                    continue;
                }
                let vertical = outputs[&tid].iter().any(|g| my_in.contains(g))
                    || my_out.iter().any(|g| inputs[&tid].contains(g));
                let same_ind = !my_ind.is_empty() && industries[&tid].iter().any(|t| my_ind.contains(t));
                let priority = if vertical && same_ind {
                    3
                } else if vertical {
                    2
                } else if same_ind {
                    1
                } else {
                    0
                };
                if priority > 0 {
                    let cur = market.relations.relation(target, actor);
                    candidates.push((tid, priority, cur));
                }
            }
            // Prioritize vertical/same-industry fit, then higher existing rapport, then firm id.
            candidates.sort_by(|x, y| {
                y.1.cmp(&x.1)
                    .then_with(|| y.2.total_cmp(&x.2))
                    .then_with(|| x.0.cmp(&y.0))
            });
            for (tid, _, _) in candidates.into_iter().take(max_actions) {
                let target = Actor::Firm(tid);
                market.relations.add_relation(target, actor, delta);
                market.relations.add_relation(actor, target, delta * 0.5);
            }
        }

        // Antagonize: high-aggression firms targeting same-industry rivals.
        if a >= 0.35 && cfg.diplomacy_antagonize_delta > 0.0 && !my_ind.is_empty() {
            let strength = ((a - 0.25) / 0.75).clamp(0.25, 1.0);
            let delta = cfg.diplomacy_antagonize_delta * strength;
            let mut rivals: Vec<usize> = Vec::new();
            for &tid in &live_ids {
                if tid == fid {
                    continue;
                }
                let pair = if fid < tid { (fid, tid) } else { (tid, fid) };
                if market.active_partnerships.contains(&pair) {
                    continue;
                }
                if market.ownership_graph.stake(Actor::Firm(fid), tid) >= 0.20
                    || market.ownership_graph.stake(Actor::Firm(tid), fid) >= 0.20
                {
                    continue;
                }
                if industries[&tid].iter().any(|t| my_ind.contains(t)) {
                    rivals.push(tid);
                }
            }
            for tid in rivals.into_iter().take(max_actions) {
                let target = Actor::Firm(tid);
                market.relations.add_relation(target, actor, -delta);
                market.relations.add_relation(actor, target, -delta * 0.5);
            }
        }
    }
}
