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
    /// Market-wide trust rating in [-1.0, 1.0]: a smoothed conversion of the market's
    /// average local reputation and bilateral relations into one "average trust".
    /// It damps same-sign deltas near the extreme it leans toward and gives every
    /// actor a baseline of half its value through the effective reputation lookups.
    #[serde(default)]
    pub market_trust: f64,
    /// Snapshot of the configured same-sign damping, refreshed daily.
    #[serde(skip)]
    same_sign_damping: f64,
    /// Snapshot of the configured extreme diminishing strength, refreshed daily.
    #[serde(skip)]
    extreme_strength: f64,
}

impl RelationsStore {
    /// Copies the damping tunables used by the add mutators from config.
    pub fn sync_tuning(&mut self, cfg: &RelationsConfig) {
        self.same_sign_damping = cfg.market_trust_same_sign_damping;
        self.extreme_strength = cfg.extreme_diminishing_strength;
    }

    /// Scales a delta by same-sign market-trust suppression and by diminishing
    /// returns when it pushes current further away from 0.
    fn shaped_delta(&self, current: f64, delta: f64) -> f64 {
        let mut d = delta;
        let trust = self.market_trust;
        if trust.is_finite() && d * trust > 0.0 {
            let damping = if self.same_sign_damping > 0.0 { self.same_sign_damping } else { 0.70 };
            d *= (1.0 - damping * trust.abs()).clamp(0.15, 1.0);
        }
        let strength = self.extreme_strength;
        if strength > 0.0 && d * current > 0.0 {
            d *= (1.0 - current.abs()).clamp(0.0, 1.0).powf(strength);
        }
        d
    }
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
        let current = self.relation(from, to);
        let delta = self.shaped_delta(current, delta);
        let next = (current + delta).clamp(-1.0, 1.0);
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
        let current = self.local_reputation(actor);
        let delta = self.shaped_delta(current, delta);
        let next = (current + delta).clamp(-1.0, 1.0);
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
        let current = self.foreign_reputation(actor);
        let delta = self.shaped_delta(current, delta);
        let next = (current + delta).clamp(-1.0, 1.0);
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
        let rep = self.effective_local_reputation(target);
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
        self.sync_tuning(cfg);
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

        // TODO(crime-and-corruption): reduce or remove this temporary downward pull once crime,
        // corruption, and law & order introduce genuinely malicious actors.
        let pull = cfg.pre_crime_reputation_pull.max(0.0);
        if pull > 0.0 {
            // Only positive standing is pulled down, and never below 0, so inactive actors
            // are not driven to the negative floor; negative standing still relaxes toward 0 via decay.
            self.local_reputation.retain(|_, v| {
                if *v > 0.0 {
                    *v = (*v - pull).max(0.0);
                }
                v.is_finite() && v.abs() >= eps
            });
            let fpull = pull * cfg.pre_crime_foreign_pull_scale.max(0.0);
            if fpull > 0.0 {
                self.foreign_reputation.retain(|_, v| {
                    if *v > 0.0 {
                        *v = (*v - fpull).max(0.0);
                    }
                    v.is_finite() && v.abs() >= eps
                });
            }
            let rpull = pull * cfg.pre_crime_relation_pull_scale.max(0.0);
            if rpull > 0.0 {
                self.relations.retain(|_, v| {
                    if *v > 0.0 {
                        *v = (*v - rpull).max(0.0);
                    }
                    v.is_finite() && v.abs() >= eps
                });
            }
        }

        self.update_market_trust(cfg);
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

    /// Effective local reputation: raw score plus half the market-wide trust baseline.
    #[inline]
    pub fn effective_local_reputation(&self, actor: Actor) -> f64 {
        if !can_hold_reputation(actor) {
            return 0.0;
        }
        (self.local_reputation(actor) + 0.5 * self.market_trust).clamp(-1.0, 1.0)
    }

    /// Effective foreign reputation: raw foreign score plus half the market-wide trust baseline.
    #[inline]
    pub fn effective_foreign_reputation(&self, actor: Actor) -> f64 {
        if !can_hold_reputation(actor) {
            return 0.0;
        }
        (self.foreign_reputation(actor) + 0.5 * self.market_trust).clamp(-1.0, 1.0)
    }

    /// Market average trust signal: equal-weight mean of mean local reputation and
    /// mean bilateral relations over whichever collections are non-empty (0.0 if both empty).
    pub fn market_trust_signal(&self) -> f64 {
        let mut sum = 0.0;
        let mut n = 0.0;
        if !self.local_reputation.is_empty() {
            sum += self.local_reputation.values().sum::<f64>() / self.local_reputation.len() as f64;
            n += 1.0;
        }
        if !self.relations.is_empty() {
            sum += self.relations.values().sum::<f64>() / self.relations.len() as f64;
            n += 1.0;
        }
        if n == 0.0 { 0.0 } else { sum / n }
    }

    /// Blends market_trust toward the market average, applies the net daily drain, clamps.
    pub fn update_market_trust(&mut self, cfg: &RelationsConfig) {
        let signal = self.market_trust_signal();
        let blend = cfg.market_trust_blend_rate.clamp(0.0, 1.0);
        let next = self.market_trust + (signal - self.market_trust) * blend - cfg.market_trust_daily_drain;
        self.market_trust = if next.is_finite() { next.clamp(-1.0, 1.0) } else { 0.0 };
    }

    /// Removes relations and reputation entries of firms that are no longer live
    /// (absent from the firm map, or present but dead). Returns the number of firm ids removed.
    pub fn prune_stale_firms(
        &mut self,
        firms: &crate::game::util::HashMap<usize, crate::game::firm::Firm>,
    ) -> usize {
        let mut ids: BTreeSet<usize> = BTreeSet::new();
        let firm_id = |a: Actor| match a { Actor::Firm(id) => Some(id), _ => None };
        for &a in self.local_reputation.keys().chain(self.foreign_reputation.keys()) {
            if let Some(id) = firm_id(a) { ids.insert(id); }
        }
        for &(a, b) in self.relations.keys() {
            if let Some(id) = firm_id(a) { ids.insert(id); }
            if let Some(id) = firm_id(b) { ids.insert(id); }
        }
        let mut removed = 0;
        for id in ids {
            if firms.get(&id).is_none_or(|f| f.is_dead()) {
                self.remove_actor(Actor::Firm(id));
                removed += 1;
            }
        }
        removed
    }
}

use crate::game::util::HashMap;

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
/// Cooperative firms tilt positive (generous offers to build rapport & loyalty);
/// hostile firms tilt negative (squeezing the spread). Aggression scales how boldly
/// a firm tilts but never flips the direction.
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
        // Cooperation sets the direction (generous vs squeezing); aggression scales boldness;
        // centralization is a small secondary lean toward generosity.
        let boldness = 0.5 + 0.5 * (firm.personality.aggression.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let lean = firm.personality.cooperation + 0.2 * firm.personality.centralization;
        let raw = lean * boldness * max_tilt;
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
        let coop = firm.personality.cooperation;
        let a = firm.personality.aggression;
        // Aggression scales drive: passive ~0.5x, aggressive ~1x.
        let drive = 0.5 + 0.5 * (a.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let actions = if a >= 0.0 { max_actions } else { max_actions.div_ceil(2) };
        let my_ind = &industries[&fid];
        let my_in = &inputs[&fid];
        let my_out = &outputs[&fid];

        // Befriend: cooperative firms (direction chosen by cooperation).
        if coop >= cfg.diplomacy_cooperative_threshold && cfg.diplomacy_befriend_delta > 0.0 {
            let strength = drive;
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
                let co_owned = market.ownership_graph.stake(Actor::Firm(fid), tid) > 0.0
                    || market.ownership_graph.stake(Actor::Firm(tid), fid) > 0.0
                    || crate::game::partnership::mutual_ownership(&market.ownership_graph, fid, tid) > 0.0;
                let peer_coop = firms[&tid].personality.cooperation >= cfg.diplomacy_cooperative_threshold;
                // Co-owned same-industry peers (the firms that can join an Association
                // or Trust together) come first, then cooperative same-industry peers.
                let priority = if same_ind && co_owned && peer_coop {
                    6
                } else if same_ind && co_owned {
                    5
                } else if same_ind && peer_coop {
                    4
                } else if vertical && same_ind {
                    3
                } else if same_ind {
                    2
                } else if vertical || co_owned {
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
            for (tid, _, _) in candidates.into_iter().take(actions) {
                let target = Actor::Firm(tid);
                market.relations.add_relation(target, actor, delta);
                market.relations.add_relation(actor, target, delta * 0.5);
            }
        }

        // Antagonize: hostile firms (cooperation at or below the hostile threshold) targeting same-industry rivals.
        if coop <= cfg.diplomacy_hostile_threshold && cfg.diplomacy_antagonize_delta > 0.0 && !my_ind.is_empty() {
            let strength = drive;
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
            for tid in rivals.into_iter().take(actions) {
                let target = Actor::Firm(tid);
                market.relations.add_relation(target, actor, -delta);
                market.relations.add_relation(actor, target, -delta * 0.5);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::auction::{run_auctions_with, AuctionIntent};
    use crate::game::config::RelationsConfig;
    use crate::game::econ_module::{run_bank_phase, Bank, BorderMerchant, EconomicModule, Loan, ProductionLine, LOAN_DEFAULT_DAYS};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow};
    use crate::game::firm_structure::FirmStructure;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::market::Market;
    use crate::game::mutual::{classify_mutual_structures, run_association_cofounding};
    use crate::game::nation::Nation;
    use crate::game::ownership_graph::OwnershipGraph;
    use crate::game::partnership::refresh_partnerships;
    use crate::game::pop::{Pop, SellOffer, ShopBook};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{Process, ProcessInput, ProcessOutput};
    use crate::game::share::share_id;
    use crate::game::trade::{ExternalGood, ExternalMarket, PORT_HANDLING};
    use crate::playstate::PlayState;
    use rand::{rngs::StdRng, SeedableRng};

    fn make_good(id: usize, name: &str) -> Good {
        Good {
            id,
            name: name.into(),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 1.0,
            volume: 1.0,
            tags: Default::default(),
            categories: Default::default(),
            storage: Default::default(),
        }
    }

    fn make_smith_process(id: usize, out_good: usize) -> Process {
        let mut p = Process::new(id, &format!("smith_{id}"), 0);
        p.inputs.push(ProcessInput::new(TIME, 1.0, false, InputType::Consumed, false));
        p.outputs.push(ProcessOutput { good: out_good, amount: 1.0, fixed: false });
        p.categories.push("smithing".into());
        p
    }

    #[test]
    fn asymmetric_relations_symmetry_drift_decay_pruning_and_pop_exclusion() {
        let mut store = RelationsStore::default();
        let f1 = Actor::Firm(1);
        let f2 = Actor::Firm(2);
        let p1 = Actor::Pop(1);
        let foreign = Actor::Firm(FOREIGN_TRADER_ID);

        // Pops and foreign trader cannot hold pairwise relations.
        store.add_relation(p1, f1, 0.8);
        store.add_relation(f1, p1, 0.8);
        store.add_relation(foreign, f1, 0.8);
        assert_eq!(store.relation(p1, f1), 0.0);
        assert_eq!(store.relation(f1, p1), 0.0);
        assert_eq!(store.relation(foreign, f1), 0.0);
        assert!(store.relations.is_empty());

        // Pops CAN hold public local_reputation; foreign trader cannot.
        store.add_local_reputation(p1, 0.4);
        store.add_local_reputation(foreign, 0.4);
        assert!((store.local_reputation(p1) - 0.4).abs() < 1e-12);
        assert_eq!(store.local_reputation(foreign), 0.0);

        // Asymmetric firm <-> firm relations drift toward their midpoint and decay.
        store.set_relation(f1, f2, 0.8);
        store.set_relation(f2, f1, 0.2);
        let cfg = RelationsConfig {
            daily_decay: 0.01,
            symmetry_drift: 0.10,
            prune_epsilon: 1e-3,
            ..RelationsConfig::default()
        };
        store.daily_step(&cfg);
        let ab = store.relation(f1, f2);
        let ba = store.relation(f2, f1);
        // Midpoint is 0.5; drift 0.10 pulls 0.8 -> 0.77 and 0.2 -> 0.23, then * 0.99,
        // then the temporary pre-crime pull shaves positive relations.
        let rpull = cfg.pre_crime_reputation_pull * cfg.pre_crime_relation_pull_scale;
        assert!((ab - (0.77 * 0.99 - rpull)).abs() < 1e-9, "ab={ab}");
        assert!((ba - (0.23 * 0.99 - rpull)).abs() < 1e-9, "ba={ba}");
        assert!((ab - ba).abs() < 0.6, "asymmetry narrowed");

        // Tiny entries are pruned below prune_epsilon.
        store.set_relation(f1, Actor::Nation(1), 0.0005);
        store.add_local_reputation(Actor::Nation(1), 0.0005);
        store.daily_step(&cfg);
        assert!(!store.relations.contains_key(&(f1, Actor::Nation(1))));
        assert!(!store.local_reputation.contains_key(&Actor::Nation(1)));
    }

    #[test]
    fn pop_merge_weighted_reputation_firm_cleanup_and_pop_id_non_reuse() {
        let mut state = PlayState {
            factuals: Factuals::new(),
            market: Market::new(1),
            actors: crate::game::actors::Actors::new(),
            ledger: crate::game::ledger::CoinLedger::default(),
            turn: 0,
            is_paused: false,
            player_pop: None,
            player_firm: None,
        };
        let mut p1 = Pop::new(1);
        p1.demographics.household.count = 3.0;
        let mut p2 = Pop::new(2);
        p2.demographics.household.count = 1.0;
        state.actors.pops.insert(1, p1);
        state.actors.pops.insert(2, p2);
        state.market.pops.extend([1, 2]);
        state.market.highest_pop_id = 2;

        state.market.relations.add_local_reputation(Actor::Pop(1), 0.8);
        state.market.relations.add_local_reputation(Actor::Pop(2), -0.4);
        // Weighted average: (3 * 0.8 + 1 * -0.4) / 4 = 0.5.
        state.market.relations.merge_pop_reputation(2, 1, 1.0, 3.0);
        assert!((state.market.relations.local_reputation(Actor::Pop(1)) - 0.5).abs() < 1e-9);
        assert_eq!(state.market.relations.local_reputation(Actor::Pop(2)), 0.0);

        // Remove pop 2: next_pop_id must NOT reuse 2.
        state.actors.pops.remove(&2);
        state.market.unlist_merged(2, 1);
        let fresh_id = state.next_pop_id();
        assert!(fresh_id > 2, "fresh pop id {fresh_id} must not reuse dead pop id 2");

        // Firm liquidation cleanup removes all relations and reputations of dead firm.
        state.market.relations.add_mutual_relation(Actor::Firm(10), Actor::Firm(11), 0.6);
        state.market.relations.add_local_reputation(Actor::Firm(10), 0.5);
        state.market.relations.add_foreign_reputation(Actor::Firm(10), 0.4);
        state.market.relations.remove_actor(Actor::Firm(10));
        assert_eq!(state.market.relations.relation(Actor::Firm(10), Actor::Firm(11)), 0.0);
        assert_eq!(state.market.relations.relation(Actor::Firm(11), Actor::Firm(10)), 0.0);
        assert_eq!(state.market.relations.local_reputation(Actor::Firm(10)), 0.0);
        assert_eq!(state.market.relations.foreign_reputation(Actor::Firm(10)), 0.0);
    }

    #[test]
    fn relative_size_trade_goodwill_scales_with_counterparty_size_and_special_offers() {
        let mut market = Market::new(1);
        market.currencies.push(1);
        let cfg = RelationsConfig::default();

        let mut poor_pop = Pop::new(1);
        poor_pop.receive_payment(1, 2.0);
        let mut mega_firm = Firm::new(10, "Mega".into());
        mega_firm.receive_good(1, 10_000.0);
        let mut seller_a = Firm::new(20, "SellerA".into());
        seller_a.receive_good(1, 100.0);
        let mut seller_b = Firm::new(21, "SellerB".into());
        seller_b.receive_good(1, 100.0);

        let pops: HashMap<usize, Pop> = [(1, poor_pop.clone())].into_iter().collect();
        let firms: HashMap<usize, Firm> = [
            (10, mega_firm.clone()),
            (20, seller_a.clone()),
            (21, seller_b.clone()),
        ].into_iter().collect();

        let events = vec![
            // 1 coin trade with poor pop (purse 2) -> SellerA
            SimEvent::Trade { buyer: 1, buyer_firm: false, seller: 20, seller_firm: true, good: 2, money: 1.0 },
            // 1 coin trade with mega firm (purse 10,000) -> SellerB
            SimEvent::Trade { buyer: 10, buyer_firm: true, seller: 21, seller_firm: true, good: 2, money: 1.0 },
        ];
        let mut rel = RelationsStore::default();
        apply_daily_trade_and_dividend_events(&mut rel, &cfg, &events, 1, &market, &pops, &firms);
        assert!(
            rel.local_reputation(Actor::Firm(20)) > rel.local_reputation(Actor::Firm(21)) * 10.0,
            "1 coin trade with a poor pop should build far more goodwill than 1 coin with a megafirm"
        );

        // Special offer goodwill (positive concession) vs badwill (negative squeeze).
        let pops_s = vec![poor_pop];
        let firms_s = vec![mega_firm, seller_a, seller_b];
        let mut rel2 = RelationsStore::default();
        apply_special_offer_goodwill(
            &mut rel2,
            &cfg,
            &[
                SpecialOfferRecord { buyer: Actor::Firm(21), seller: Actor::Firm(20), seller_concession: 10.0, buyer_concession: 0.0 },
                SpecialOfferRecord { buyer: Actor::Firm(20), seller: Actor::Firm(21), seller_concession: -10.0, buyer_concession: 0.0 },
            ],
            1,
            &market,
            &pops_s,
            &firms_s,
        );
        assert!(rel2.relation(Actor::Firm(21), Actor::Firm(20)) > 0.0, "generous special offer builds goodwill");
        assert!(rel2.relation(Actor::Firm(20), Actor::Firm(21)) < 0.0, "aggressive squeeze builds badwill");
    }

    #[test]
    fn firm_diplomacy_befriends_peers_and_antagonizes_rivals() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(2, make_good(2, "iron"));
        factuals.processes.insert(100, make_smith_process(100, 2));

        let mut market = Market::new(1);
        let mut friendly = Firm::new(1, "Friendly".into());
        friendly.personality.centralization = 0.6;
        friendly.personality.aggression = -0.5;
        friendly.personality.cooperation = 0.6;
        friendly.add_production_line(ProductionLine { process: 100, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });

        let mut aggressive = Firm::new(2, "Aggressive".into());
        aggressive.personality.centralization = -0.5;
        aggressive.personality.aggression = 0.9;
        aggressive.personality.cooperation = -0.6;
        aggressive.add_production_line(ProductionLine { process: 100, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });

        let firms: HashMap<usize, Firm> = [(1, friendly), (2, aggressive)].into_iter().collect();
        market.firms.extend([1, 2]);

        run_firm_diplomacy(&factuals, &mut market, &firms);
        assert!(market.relations.relation(Actor::Firm(2), Actor::Firm(1)) > 0.0);
        assert!(market.relations.relation(Actor::Firm(1), Actor::Firm(2)) < 0.0);
    }

    #[test]
    fn banking_default_screening_rate_spread_and_depositor_preference() {
        let mut factuals = Factuals::new();
        let coin_good = make_good(1, "coin");
        factuals.goods.insert(1, coin_good);
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(1, 1.0);

        // 1. Loan default hits (bank -> borrower) and borrower local_reputation negatively.
        let mut bank = Firm::new(10, "Bank".into());
        bank.receive_good(1, 500.0);
        let mut bk = Bank::default();
        bk.deposit_rate = 0.01;
        bk.loan_rate = 0.05;
        bk.loans.push(Loan::new(Actor::Firm(20), 50.0, 0.05, 30));
        bank.econ_modules.push(EconomicModule::Bank(bk));
        let mut defaulter = Firm::new(20, "Defaulter".into());
        defaulter.reserve_target = 0.0;
        let mut pops: Vec<Pop> = Vec::new();
        let mut firms = vec![bank, defaulter];
        for _ in 0..LOAN_DEFAULT_DAYS {
            run_bank_phase(&mut market, &factuals, &mut pops, &mut firms, None);
        }
        assert!(market.relations.relation(Actor::Firm(10), Actor::Firm(20)) < -0.2);
        assert!(market.relations.local_reputation(Actor::Firm(20)) < -0.1);

        // 2. Credit screening refuses severely negative borrower, while good borrower gets lower rate.
        let mut market2 = Market::new(1);
        market2.currencies.push(1);
        market2.set_amv(1, 1.0);
        market2.relations.set_relation(Actor::Firm(10), Actor::Firm(20), -0.9);
        market2.relations.add_local_reputation(Actor::Firm(20), -0.9);
        market2.relations.set_relation(Actor::Firm(10), Actor::Firm(21), 0.9);
        market2.relations.add_local_reputation(Actor::Firm(21), 0.9);

        let mut b2 = Firm::new(10, "Bank".into());
        b2.receive_good(1, 500.0);
        let mut bk2 = Bank::default();
        bk2.loan_rate = 0.05;
        b2.econ_modules.push(EconomicModule::Bank(bk2));
        let mut bad_f = Firm::new(20, "Bad".into());
        bad_f.reserve_target = 40.0;
        let mut good_f = Firm::new(21, "Good".into());
        good_f.reserve_target = 40.0;
        let mut firms2 = vec![b2, bad_f, good_f];
        run_bank_phase(&mut market2, &factuals, &mut pops, &mut firms2, None);
        let loans = &firms2[0].bank().unwrap().loans;
        assert!(!loans.iter().any(|l| l.borrower == Actor::Firm(20)), "severely negative borrower must be refused");
        let good_loan = loans.iter().find(|l| l.borrower == Actor::Firm(21)).expect("good borrower gets loan");
        assert!(good_loan.rate < 0.05, "high-rep borrower gets lower rate spread: {}", good_loan.rate);

        // 3. Depositor prefers higher-reputation bank at equal deposit rates.
        let mut market3 = Market::new(1);
        market3.currencies.push(1);
        market3.set_amv(1, 1.0);
        market3.relations.add_local_reputation(Actor::Firm(11), -0.5);
        market3.relations.add_local_reputation(Actor::Firm(12), 0.8);
        let mut bank_low = Firm::new(11, "LowRepBank".into());
        bank_low.receive_good(1, 100.0);
        let mut bk_l = Bank::default();
        bk_l.deposit_rate = 0.02;
        bank_low.econ_modules.push(EconomicModule::Bank(bk_l));
        let mut bank_high = Firm::new(12, "HighRepBank".into());
        bank_high.receive_good(1, 100.0);
        let mut bk_h = Bank::default();
        bk_h.deposit_rate = 0.02;
        bank_high.econ_modules.push(EconomicModule::Bank(bk_h));
        let mut depositor = Firm::new(30, "Dep".into());
        depositor.receive_good(1, 40.0);
        let mut firms3 = vec![bank_low, bank_high, depositor];
        run_bank_phase(&mut market3, &factuals, &mut pops, &mut firms3, None);
        assert!(
            firms3[1].bank().unwrap().total_deposits() > firms3[0].bank().unwrap().total_deposits(),
            "depositor should favor higher-reputation bank at equal deposit rates"
        );
    }

    #[test]
    fn shopping_loyalty_and_auction_tie_breaking_prefer_higher_affinity() {
        let mut store = RelationsStore::default();
        let buyer = Actor::Pop(1);
        let good_seller = Actor::Firm(10);
        let bad_seller = Actor::Firm(11);
        store.add_local_reputation(good_seller, 0.9);
        store.add_local_reputation(bad_seller, -0.9);
        let offers = vec![
            SellOffer { seller: bad_seller, good: 2, amount: 10.0 },
            SellOffer { seller: good_seller, good: 2, amount: 10.0 },
        ];
        let mut rng = StdRng::seed_from_u64(42);
        let mut good_picks = 0usize;
        for _ in 0..200 {
            if let Some((s, _)) = crate::game::pop::pick_seller_with_relations(&offers, 2, buyer, 1.0, &mut rng, None, &store, 0.6) {
                if s == good_seller {
                    good_picks += 1;
                }
            }
        }
        assert!(good_picks > 140, "loyalty should strongly favor high-reputation seller, got {good_picks}/200");

        // Auction tie-breaking among equal-priced asks favors higher affinity.
        let mut factuals = Factuals::new();
        let coin_good = make_good(1, "coin");
        factuals.goods.insert(1, coin_good);
        let mut land = make_good(47, "land");
        land.tags.insert(GoodTag::Auctioned);
        factuals.goods.insert(47, land);
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(1, 1.0);
        market.set_amv(47, 10.0);
        market.relations.add_local_reputation(Actor::Firm(10), 0.9);
        market.relations.add_local_reputation(Actor::Firm(11), -0.9);

        let mut pop = Pop::new(1);
        pop.receive_payment(1, 100.0);
        let mut s_good = Firm::new(10, "Good".into());
        s_good.receive_good(47, 5.0);
        let mut s_bad = Firm::new(11, "Bad".into());
        s_bad.receive_good(47, 5.0);
        let mut pops = vec![pop];
        let mut firms = vec![s_bad, s_good];
        let intents = vec![
            AuctionIntent { actor: Actor::Pop(1), good: 47, bid: Some(15.0), reasonable_ask: None, unreasonable_ask: None },
            AuctionIntent { actor: Actor::Firm(10), good: 47, bid: None, reasonable_ask: Some(10.0), unreasonable_ask: None },
            AuctionIntent { actor: Actor::Firm(11), good: 47, bid: None, reasonable_ask: Some(10.0), unreasonable_ask: None },
        ];
        run_auctions_with(&mut market, &factuals, &mut pops, &mut firms, &mut rng, &intents);
        assert!(firms[1].holding(1) > 0.0, "high-reputation seller should win equal-price auction tie-break");
        assert_eq!(firms[0].holding(1), 0.0);
    }

    #[test]
    fn foreign_reputation_drives_sovereign_risk_multiplier_foreign_rate_and_border_trade_prices() {
        let nation = Nation::new(1, "Test");
        let neutral = nation.foreign_risk_multiplier_with_reputation(0.0, 0.25);
        let good = nation.foreign_risk_multiplier_with_reputation(0.8, 0.25);
        let bad = nation.foreign_risk_multiplier_with_reputation(-0.8, 0.25);
        assert!(good < neutral, "positive foreign rep lowers risk multiplier");
        assert!(bad > neutral, "negative foreign rep raises risk multiplier");

        let mut n_good = Nation::new(1, "Good");
        let mut n_bad = Nation::new(2, "Bad");
        n_good.revenue_ema = 100.0;
        n_bad.revenue_ema = 100.0;
        for _ in 0..20 {
            n_good.update_foreign_rate_with_reputation(0.0, 0.8, 0.25);
            n_bad.update_foreign_rate_with_reputation(0.0, -0.8, 0.25);
        }
        assert!(n_good.foreign_rate < n_bad.foreign_rate, "foreign rate must respond to foreign reputation");

        // BorderMerchant import cost improves with positive foreign_reputation vs negative.
        let run_import = |rep: f64| -> f64 {
            let mut factuals = Factuals::new();
            let coin = make_good(1, "coin");
                factuals.goods.insert(1, coin);
            factuals.goods.insert(2, make_good(2, "silk"));
            factuals.goods.insert(PORT_HANDLING, make_good(PORT_HANDLING, "port_handling"));
            let mut market = Market::new(1);
            market.currencies.push(1);
            market.set_amv(1, 1.0);
            market.set_amv(2, 20.0);
            market.set_amv(PORT_HANDLING, 1.0);
            market.relations.add_foreign_reputation(Actor::Firm(10), rep);
            let mut ext = ExternalMarket::default();
            ext.min_margin = 0.05;
            ext.handling_per_bulk = 0.0;
            ext.crew_per_handling = 0.0;
            ext.goods.insert(2, ExternalGood::new(10.0, 0.1, 1000.0));
            market.external = Some(ext);
            let mut merch = Firm::new(10, "BM".into());
            merch.receive_good(1, 200.0);
            merch.econ_modules.push(EconomicModule::BorderMerchant(BorderMerchant::new(0)));
            let mut pops = Vec::new();
            let mut firms = vec![merch];
            let mut offers = Vec::new();
            let banned = crate::game::util::HashSet::default();
            let mut sales = HashMap::default();
            let mut book = ShopBook::default();
            crate::game::trade::run_trade_phase(&mut market, &factuals, &mut pops, &mut firms, &mut offers, None, &banned, &mut sales, &mut book);
            firms[0].holding(1)
        };
        let cash_good = run_import(0.9);
        let cash_bad = run_import(-0.9);
        assert!(cash_good > cash_bad, "positive foreign rep should pay less per import: good={cash_good} vs bad={cash_bad}");
    }

    #[test]
    fn mutual_firm_relation_gates_block_low_rapport_and_ease_association_to_trust_upgrade() {
        let mut factuals = Factuals::new();
        let coin = make_good(1, "coin");
        factuals.goods.insert(1, coin);
        factuals.goods.insert(2, make_good(2, "iron"));
        factuals.processes.insert(100, make_smith_process(100, 2));

        // 1. Partnership gate: 50% mutual ownership with 0.0 relation -> blocked; 0.30 -> forms (threshold 0.15).
        let mut market = Market::new(1);
        market.currencies.push(1);
        let mut p1 = Pop::new(1);
        p1.property.insert(share_id(1), PopPRow::new(6.0));
        p1.property.insert(share_id(2), PopPRow::new(6.0));
        let mut p2 = Pop::new(2);
        p2.property.insert(share_id(1), PopPRow::new(4.0));
        p2.property.insert(share_id(2), PopPRow::new(4.0));
        let pops: HashMap<usize, Pop> = [(1, p1), (2, p2)].into_iter().collect();
        let mut f1 = Firm::new(1, "A".into());
        f1.shares_outstanding = 10.0;
        let mut f2 = Firm::new(2, "B".into());
        f2.shares_outstanding = 10.0;
        let mut firms: HashMap<usize, Firm> = [(1, f1), (2, f2)].into_iter().collect();
        market.firms.extend([1, 2]);
        market.pops.extend([1, 2]);
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        assert!(refresh_partnerships(&factuals, &mut market, &mut firms).is_empty(), "low rapport blocks Partnership");
        market.relations.add_mutual_relation(Actor::Firm(1), Actor::Firm(2), 0.30);
        assert!(refresh_partnerships(&factuals, &mut market, &mut firms).contains(&(1, 2)), "high rapport allows Partnership");

        // 2. Association co-founding gate: 3-firm cluster blocked at 0.0 relation, forms at 0.30.
        let mut m_cf = Market::new(1);
        m_cf.currencies.push(1);
        let mut cf_firms: HashMap<usize, Firm> = HashMap::default();
        for id in [1usize, 2, 3] {
            let mut f = Firm::new(id, format!("F{id}"));
            f.shares_outstanding = 10.0;
            f.personality.centralization = 0.5;
            f.receive_good(1, 200.0);
            f.add_production_line(ProductionLine { process: 100, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            cf_firms.insert(id, f);
            m_cf.firms.insert(id);
        }
        for a in [1usize, 2, 3] {
            for b in [1usize, 2, 3] {
                if a != b {
                    cf_firms.get_mut(&a).unwrap().property.insert(share_id(b), FirmPRow::new().with_quantity(2.0));
                }
            }
        }
        let mut cf_pops: HashMap<usize, Pop> = HashMap::default();
        m_cf.ownership_graph = OwnershipGraph::build_from_maps(&m_cf, &cf_pops, &cf_firms);
        let mut f_mut = factuals.clone();
        assert!(run_association_cofounding(1, &mut f_mut, &mut m_cf, &mut cf_pops, &mut cf_firms).is_empty(), "low rapport blocks co-founding");
        for a in [1usize, 2, 3] {
            for b in [1usize, 2, 3] {
                if a != b {
                    m_cf.relations.add_mutual_relation(Actor::Firm(a), Actor::Firm(b), 0.30);
                }
            }
        }
        assert_eq!(run_association_cofounding(2, &mut f_mut, &mut m_cf, &mut cf_pops, &mut cf_firms).len(), 1, "high rapport allows co-founding");

        // 3. Direct Standard -> Trust requires 0.25, while Association -> Trust upgrade only needs 0.05.
        let mut m_tr = Market::new(1);
        m_tr.currencies.push(1);
        let mut tr_firms: HashMap<usize, Firm> = HashMap::default();
        let mut hub = Firm::new(20, "Hub".into());
        hub.shares_outstanding = 10.0;
        hub.personality.centralization = 0.6;
        hub.add_production_line(ProductionLine { process: 100, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        tr_firms.insert(20, hub);
        m_tr.firms.insert(20);
        for mid in [21usize, 22, 23] {
            let mut m = Firm::new(mid, format!("M{mid}"));
            m.shares_outstanding = 10.0;
            m.personality.centralization = 0.6;
            m.add_production_line(ProductionLine { process: 100, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            m.property.insert(share_id(20), FirmPRow::new().with_quantity(3.0));
            tr_firms.insert(mid, m);
            tr_firms.get_mut(&20).unwrap().property.insert(share_id(mid), FirmPRow::new().with_quantity(3.0));
            m_tr.firms.insert(mid);
            // Set mutual relation to 0.08: above trust_upgrade_min_relation (0.05) but below association_min_relation (0.12), direct_trust_min_relation (0.25) & partnership_min_relation (0.15).
            m_tr.relations.add_mutual_relation(Actor::Firm(20), Actor::Firm(mid), 0.08);
        }
        let mut tr_pops: HashMap<usize, Pop> = HashMap::default();
        for mid in [21usize, 22, 23] {
            let mut out_pop = Pop::new(100 + mid);
            out_pop.property.insert(share_id(mid), PopPRow::new(7.0));
            tr_pops.insert(out_pop.id, out_pop);
            m_tr.pops.insert(100 + mid);
        }
        let mut hub_pop = Pop::new(100);
        hub_pop.property.insert(share_id(20), PopPRow::new(1.0));
        tr_pops.insert(100, hub_pop);
        m_tr.pops.insert(100);
        m_tr.ownership_graph = OwnershipGraph::build_from_maps(&m_tr, &tr_pops, &tr_firms);
        classify_mutual_structures(&factuals, &m_tr, &tr_pops, &mut tr_firms);
        assert_eq!(tr_firms[&20].structure, FirmStructure::Standard, "0.08 rapport must block Association and straight-to-Trust");

        // Once already an Association, the same 0.08 rapport easily upgrades to Trust!
        tr_firms.get_mut(&20).unwrap().structure = FirmStructure::Association;
        classify_mutual_structures(&factuals, &m_tr, &tr_pops, &mut tr_firms);
        assert_eq!(tr_firms[&20].structure, FirmStructure::Trust, "0.08 rapport should allow Association -> Trust upgrade");
    }

    #[test]
    fn market_trust_blends_toward_market_average_and_drains_daily() {
        let mut store = RelationsStore::default();
        let cfg = RelationsConfig { daily_decay: 0.0, pre_crime_reputation_pull: 0.0, ..RelationsConfig::default() };
        assert_eq!(store.market_trust, 0.0);
        assert_eq!(store.market_trust_signal(), 0.0, "empty collections give 0");
        // Symmetric pair so symmetry drift leaves the relations unchanged.
        store.set_relation(Actor::Firm(1), Actor::Firm(2), 0.6);
        store.set_relation(Actor::Firm(2), Actor::Firm(1), 0.6);
        store.local_reputation.insert(Actor::Firm(1), 0.4);
        store.local_reputation.insert(Actor::Pop(1), 0.2);
        // mean local = 0.3, mean relations = 0.6, signal = 0.45.
        assert!((store.market_trust_signal() - 0.45).abs() < 1e-12);
        store.daily_step(&cfg);
        let expected = 0.0 + (0.45 - 0.0) * cfg.market_trust_blend_rate - cfg.market_trust_daily_drain;
        assert!((store.market_trust - expected).abs() < 1e-12, "trust={}", store.market_trust);

        // With no signal (empty store) trust drains downward from a positive level.
        let mut empty = RelationsStore::default();
        empty.market_trust = 0.5;
        empty.daily_step(&cfg);
        let drained = 0.5 + (0.0 - 0.5) * cfg.market_trust_blend_rate - cfg.market_trust_daily_drain;
        assert!((empty.market_trust - drained).abs() < 1e-12);
        assert!(empty.market_trust < 0.5);

        // Drain alone pulls a trust that already matches its signal downward.
        let mut matched = RelationsStore::default();
        matched.local_reputation.insert(Actor::Pop(1), 0.3);
        matched.market_trust = 0.3;
        matched.daily_step(&cfg);
        assert!((matched.market_trust - (0.3 - cfg.market_trust_daily_drain)).abs() < 1e-12);
    }

    #[test]
    fn market_trust_same_sign_damping_suppresses_only_matching_direction() {
        let f1 = Actor::Firm(1);
        let f2 = Actor::Firm(2);
        let damp = RelationsConfig::default().market_trust_same_sign_damping;

        // High trust: positive gains dampened, negative hits land in full.
        let mut high = RelationsStore::default();
        high.sync_tuning(&RelationsConfig::default());
        high.market_trust = 0.8;
        high.add_local_reputation(f1, 0.2);
        let factor = (1.0 - damp * 0.8f64).clamp(0.15, 1.0);
        assert!((high.local_reputation(f1) - 0.2 * factor).abs() < 1e-12);
        high.add_local_reputation(f2, -0.2);
        assert!((high.local_reputation(f2) + 0.2).abs() < 1e-12);
        high.add_relation(f1, f2, 0.2);
        assert!((high.relation(f1, f2) - 0.2 * factor).abs() < 1e-12);
        high.add_relation(f2, f1, -0.2);
        assert!((high.relation(f2, f1) + 0.2).abs() < 1e-12);
        high.add_foreign_reputation(f1, 0.2);
        assert!((high.foreign_reputation(f1) - 0.2 * factor).abs() < 1e-12);
        high.add_foreign_reputation(f2, -0.2);
        assert!((high.foreign_reputation(f2) + 0.2).abs() < 1e-12);

        // Low trust: negative hits dampened, positive trust-building lands in full.
        let mut low = RelationsStore::default();
        low.sync_tuning(&RelationsConfig::default());
        low.market_trust = -0.8;
        low.add_local_reputation(f1, -0.2);
        assert!((low.local_reputation(f1) + 0.2 * factor).abs() < 1e-12);
        low.add_local_reputation(f2, 0.2);
        assert!((low.local_reputation(f2) - 0.2).abs() < 1e-12);
        low.add_relation(f1, f2, -0.2);
        assert!((low.relation(f1, f2) + 0.2 * factor).abs() < 1e-12);
    }

    #[test]
    fn effective_local_reputation_adds_half_market_trust_baseline() {
        let mut store = RelationsStore::default();
        let a = Actor::Pop(3);
        store.local_reputation.insert(a, 0.2);
        store.market_trust = 0.6;
        assert!((store.local_reputation(a) - 0.2).abs() < 1e-12, "raw stays raw");
        assert!((store.effective_local_reputation(a) - 0.5).abs() < 1e-12);
        assert!((store.effective_local_reputation(Actor::Pop(99)) - 0.3).abs() < 1e-12, "neutral actor gets half bonus");
        store.market_trust = -0.6;
        assert!((store.effective_local_reputation(a) + 0.1).abs() < 1e-12);
        assert!((store.effective_foreign_reputation(a) + 0.3).abs() < 1e-12);
        store.market_trust = 1.0;
        store.local_reputation.insert(a, 0.9);
        assert!((store.effective_local_reputation(a) - 1.0).abs() < 1e-12, "clamped");
        // Affinity for a pop viewer uses the effective reputation.
        store.market_trust = 0.4;
        store.local_reputation.insert(Actor::Firm(5), 0.1);
        assert!((store.affinity(Actor::Pop(1), Actor::Firm(5)) - 0.3).abs() < 1e-12);
    }

    #[test]
    fn pre_crime_pull_moves_reputation_downward_each_day() {
        let mut store = RelationsStore::default();
        let cfg = RelationsConfig { daily_decay: 0.0, ..RelationsConfig::default() };
        let good = Actor::Firm(1);
        let neutral = Actor::Pop(2);
        store.local_reputation.insert(good, 0.5);
        store.local_reputation.insert(neutral, 0.002);
        store.foreign_reputation.insert(Actor::Nation(1), 0.5);
        store.relations.insert((Actor::Firm(1), Actor::Firm(3)), 0.5);
        store.relations.insert((Actor::Firm(1), Actor::Firm(3)), 0.5);
        store.relations.insert((Actor::Firm(3), Actor::Firm(1)), 0.5);
        store.relations.insert((Actor::Firm(4), Actor::Firm(5)), -0.5);
        store.relations.insert((Actor::Firm(5), Actor::Firm(4)), -0.5);
        store.daily_step(&cfg);
        let pull = cfg.pre_crime_reputation_pull;
        assert!(pull > 0.0);
        assert!((store.local_reputation(good) - (0.5 - pull)).abs() < 1e-12);
        assert!((store.local_reputation(neutral) - (0.002 - pull).max(0.0)).abs() < 1e-12, "small positive entry is pulled down to 0, not below");
        assert!((store.foreign_reputation(Actor::Nation(1)) - (0.5 - pull * cfg.pre_crime_foreign_pull_scale)).abs() < 1e-12);
        assert!((store.relation(Actor::Firm(1), Actor::Firm(3)) - (0.5 - pull * cfg.pre_crime_relation_pull_scale)).abs() < 1e-12);
        assert!((store.relation(Actor::Firm(4), Actor::Firm(5)) + 0.5).abs() < 1e-12, "negative relations are not pushed further down");

        // Diminishing returns near +1: same delta moves a near-extreme score less.
        let mut dim = RelationsStore::default();
        dim.sync_tuning(&cfg);
        dim.add_local_reputation(Actor::Firm(7), 0.1);
        let low_gain = dim.local_reputation(Actor::Firm(7));
        dim.local_reputation.insert(Actor::Firm(8), 0.9);
        dim.add_local_reputation(Actor::Firm(8), 0.1);
        let high_gain = dim.local_reputation(Actor::Firm(8)) - 0.9;
        assert!((low_gain - 0.1).abs() < 1e-12);
        assert!(high_gain < low_gain * 0.2, "high_gain={high_gain}");
    }

    #[test]
    fn stale_dead_or_removed_firm_entries_are_pruned() {
        let mut firms: crate::game::util::HashMap<usize, Firm> = crate::game::util::HashMap::default();
        firms.insert(1, Firm::new(1, "Live".into()));
        firms.insert(2, Firm::new(2, "Merged away".into()));
        let mut dead = Firm::new(3, "Dead".into());
        dead.dead = true;
        firms.insert(3, dead);
        let mut store = RelationsStore::default();
        for id in [1usize, 2, 3, 4] {
            store.local_reputation.insert(Actor::Firm(id), 0.3);
        }
        store.foreign_reputation.insert(Actor::Firm(4), 0.2);
        store.relations.insert((Actor::Firm(1), Actor::Firm(2)), 0.4);
        store.relations.insert((Actor::Firm(3), Actor::Firm(1)), 0.4);
        store.relations.insert((Actor::Firm(1), Actor::Nation(1)), 0.4);
        store.local_reputation.insert(Actor::Pop(1), 0.3);
        firms.remove(&2);
        let removed = store.prune_stale_firms(&firms);
        assert_eq!(removed, 3);
        let firm_ids: std::collections::BTreeSet<usize> = store
            .local_reputation
            .keys()
            .chain(store.foreign_reputation.keys())
            .chain(store.relations.keys().flat_map(|(a, b)| [a, b]))
            .filter_map(|a| match a { Actor::Firm(id) => Some(*id), _ => None })
            .collect();
        assert_eq!(firm_ids, [1usize].into_iter().collect());
        assert!(store.local_reputation.contains_key(&Actor::Pop(1)));
        assert!(store.relations.contains_key(&(Actor::Firm(1), Actor::Nation(1))));
    }

    #[test]
    fn cooperation_decouples_aggressive_cooperative_from_aggressive_hostile() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(2, make_good(2, "iron"));
        factuals.processes.insert(100, make_smith_process(100, 2));
        let mut market = Market::new(1);
        // Both firms are aggressive; one is cooperative, the other hostile.
        let mut dealer = Firm::new(1, "AggressiveCooperative".into());
        dealer.personality.aggression = 0.9;
        dealer.personality.cooperation = 0.8;
        dealer.add_production_line(ProductionLine { process: 100, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        let mut rival = Firm::new(2, "AggressiveHostile".into());
        rival.personality.aggression = 0.9;
        rival.personality.cooperation = -0.8;
        rival.add_production_line(ProductionLine { process: 100, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        let firms: HashMap<usize, Firm> = [(1, dealer), (2, rival)].into_iter().collect();
        market.firms.extend([1, 2]);
        run_firm_diplomacy(&factuals, &mut market, &firms);
        assert!(market.relations.relation(Actor::Firm(2), Actor::Firm(1)) > 0.0, "aggressive+cooperative befriends");
        assert!(market.relations.relation(Actor::Firm(1), Actor::Firm(2)) < 0.0, "aggressive+hostile antagonizes");

        let firm_list: Vec<Firm> = firms.values().cloned().collect();
        let tilts = compute_special_offer_tilts(&firm_list, &factuals.config.relations);
        assert!(tilts[&1] > 0.0, "aggressive+cooperative makes generous offers, got {}", tilts[&1]);
        assert!(tilts[&2] < 0.0, "aggressive+hostile squeezes, got {}", tilts[&2]);

        // Passive cooperative firms still cooperate, just more gently.
        let mut passive = firms[&1].clone();
        passive.personality.aggression = -0.9;
        let gentle = compute_special_offer_tilts(&[passive], &factuals.config.relations);
        assert!(gentle[&1] > 0.0 && gentle[&1] < tilts[&1], "passive cooperative tilts generously but less boldly");
    }

    #[test]
    fn personality_cooperation_axis_drawn_inherited_and_clamped() {
        let drawn = crate::game::personality::Personality::drawn(7);
        assert!((-1.0..=1.0).contains(&drawn.cooperation));
        let base = crate::game::personality::Personality::default();
        assert_eq!(base.cooperation, 0.0);
        let mut owner = base;
        owner.cooperation = 1.0;
        assert!((base.inherit(&owner, 0.5).cooperation - 0.5).abs() < 1e-12);
        let mut wild = base;
        wild.cooperation = 3.0;
        assert_eq!(wild.clamp().cooperation, 1.0);
    }
}
