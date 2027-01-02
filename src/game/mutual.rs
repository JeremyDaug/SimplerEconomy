//! Associations, Trusts, Cooperatives, and Guilds: organic share-ownership
//! classification, membership-keyed off-market supply ties, dues collection,
//! conditional liquidity support, and founding/seeding helpers.
//!
//! All coin and share movements strictly conserve coin and goods and iterate in
//! deterministic ascending-id order.

use std::collections::{BTreeMap, BTreeSet};
use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::econ_module::{is_exempt, EconomicModule};
use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, ProductionLine};
use crate::game::firm_structure::FirmStructure;
use crate::game::market::Market;
use crate::game::membership::{admit_member_firm, admit_member_pop};
use crate::game::ownership_graph::OwnershipGraph;
use crate::game::partnership::mutual_ownership;
use crate::game::personality::Personality;
use crate::game::pop::Pop;
use crate::game::share::round_coin;
use crate::game::subfirm::is_non_viable;

/// Module type a shared group firm (`Association`, `Trust`, or `Guild`) can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupModuleKind {
    DomesticMerchant,
    BorderMerchant,
    Bank,
}

/// Summary of one day's dues collection and conditional support payouts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupFinanceSummary {
    pub dues_payments: usize,
    pub dues_coin: f64,
    pub support_payments: usize,
    pub support_coin: f64,
    /// Executed `(from_firm_id, to_firm_id, coin)` transfers for relation updates.
    pub transfers: Vec<(usize, usize, f64)>,
}

/// Industry tags for a firm's production lines.
///
/// Uses each process's `categories` (e.g. `"smithing"`, `"clothworking"`),
/// falling back to `"good:<id>"` for processes without explicit categories so
/// industry matching works in both full scenarios and minimal unit tests.
pub fn firm_industries(firm: &Firm, factuals: &Factuals) -> BTreeSet<String> {
    let mut tags = BTreeSet::new();
    for line in firm.production_lines() {
        let Some(proc) = factuals.get_process(line.process) else {
            continue;
        };
        if !proc.categories.is_empty() {
            for cat in &proc.categories {
                tags.insert(cat.clone());
            }
        } else if let Some(out) = proc.outputs.first() {
            tags.insert(format!("good:{}", out.good));
        }
    }
    tags
}

/// Craft industry tags for a pop's craft job lines (`Process::is_craft`).
pub fn pop_craft_industries(pop: &Pop, factuals: &Factuals) -> BTreeSet<String> {
    let mut tags = BTreeSet::new();
    for line in &pop.job.lines {
        let Some(proc) = factuals.get_process(line.process) else {
            continue;
        };
        if !proc.is_craft_in(factuals) {
            continue;
        }
        if !proc.categories.is_empty() {
            for cat in &proc.categories {
                tags.insert(cat.clone());
            }
        } else if let Some(out) = proc.outputs.first() {
            tags.insert(format!("good:{}", out.good));
        }
    }
    tags
}

/// Required labor goods consumed by `firm`'s production lines.
pub fn firm_labor_inputs(firm: &Firm, factuals: &Factuals) -> BTreeSet<usize> {
    let labor_goods: BTreeSet<usize> = factuals
        .processes
        .values()
        .filter(|p| p.is_labor())
        .filter_map(|p| p.outputs.first().map(|o| o.good))
        .collect();
    let mut used = BTreeSet::new();
    for line in firm.production_lines() {
        let Some(proc) = factuals.get_process(line.process) else {
            continue;
        };
        for inp in &proc.inputs {
            if !inp.is_optional() && labor_goods.contains(&inp.good) {
                used.insert(inp.good);
            }
        }
    }
    used
}

/// Labor goods produced by `pop`'s labor job lines (`Process::is_labor`).
pub fn pop_labor_outputs(pop: &Pop, factuals: &Factuals) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for line in &pop.job.lines {
        let Some(proc) = factuals.get_process(line.process) else {
            continue;
        };
        if proc.is_labor() {
            if let Some(first) = proc.outputs.first() {
                out.insert(first.good);
            }
        }
    }
    out
}

/// Mutual ownership between a hub firm and a member firm: the larger of the two
/// directional effective stakes (direct holding plus shares held by majority
/// owners of that side, see [`crate::game::partnership::effective_stake_via_majority_owners`]).
/// Membership of a group is one-sided (a member holding group shares counts), so
/// the larger direction is used; a shared minority owner no longer links them.
pub fn hub_member_mutual_stake(graph: &OwnershipGraph, hub_id: usize, member_id: usize) -> f64 {
    if hub_id == member_id {
        return 0.0;
    }
    crate::game::partnership::effective_stake_via_majority_owners(graph, hub_id, member_id)
        .max(crate::game::partnership::effective_stake_via_majority_owners(graph, member_id, hub_id))
}

/// Ownership breakdown of one qualifying pop group (worker pops or craft pops) in a firm.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PopOwnerStake {
    /// Distinct qualifying pop holders.
    pub owners: usize,
    /// Collective direct stake fraction held by those pops.
    pub collective: f64,
    /// Largest direct stake fraction held by any single pop holder (qualifying or not).
    pub max_single_pop: f64,
}

fn pop_owner_stake(
    firm: &Firm,
    graph: &OwnershipGraph,
    pops: &HashMap<usize, Pop>,
    qualifies: impl Fn(&Pop) -> bool,
) -> PopOwnerStake {
    let mut out = PopOwnerStake::default();
    let Some(holders) = graph.direct_holders(firm.id) else {
        return out;
    };
    for (&actor, &frac) in holders {
        if let Actor::Pop(pid) = actor {
            if frac <= 1e-12 {
                continue;
            }
            out.max_single_pop = out.max_single_pop.max(frac);
            if let Some(pop) = pops.get(&pid) {
                if qualifies(pop) {
                    out.owners += 1;
                    out.collective += frac;
                }
            }
        }
    }
    out.collective = out.collective.clamp(0.0, 1.0);
    out
}

/// Ownership breakdown of the worker pops producing a labor good used by `firm`.
pub fn cooperative_worker_owners(
    firm: &Firm,
    graph: &OwnershipGraph,
    factuals: &Factuals,
    pops: &HashMap<usize, Pop>,
) -> PopOwnerStake {
    let needed = firm_labor_inputs(firm, factuals);
    if needed.is_empty() {
        return PopOwnerStake::default();
    }
    pop_owner_stake(firm, graph, pops, |pop| {
        pop_labor_outputs(pop, factuals).iter().any(|g| needed.contains(g))
    })
}

/// Ownership breakdown of the pops crafting in the same industry as `firm`.
pub fn guild_craft_owners(
    firm: &Firm,
    graph: &OwnershipGraph,
    factuals: &Factuals,
    pops: &HashMap<usize, Pop>,
) -> PopOwnerStake {
    let ind = firm_industries(firm, factuals);
    if ind.is_empty() {
        return PopOwnerStake::default();
    }
    pop_owner_stake(firm, graph, pops, |pop| {
        pop_craft_industries(pop, factuals).iter().any(|t| ind.contains(t))
    })
}

/// Whether `firm` meets the Cooperative ownership test: at least
/// `cooperative_min_worker_owners` distinct worker pops, collectively holding at least
/// `cooperative_min_worker_stake` (supermajority), with no single pop holding more than
/// `mutual_max_single_pop_share`.
pub fn qualifies_as_cooperative(
    firm: &Firm,
    graph: &OwnershipGraph,
    factuals: &Factuals,
    pops: &HashMap<usize, Pop>,
) -> bool {
    let cfg = &factuals.config.firm.mutual;
    let s = cooperative_worker_owners(firm, graph, factuals, pops);
    s.owners >= cfg.cooperative_min_worker_owners.max(1)
        && s.collective + 1e-12 >= cfg.cooperative_min_worker_stake
        && s.max_single_pop <= cfg.mutual_max_single_pop_share + 1e-12
}

/// Whether `firm` meets the Guild ownership test: at least `guild_min_craft_owners`
/// distinct same-industry craft pops, collectively holding at least
/// `guild_min_craft_stake`, with no single pop holding more than
/// `mutual_max_single_pop_share`.
pub fn qualifies_as_guild(
    firm: &Firm,
    graph: &OwnershipGraph,
    factuals: &Factuals,
    pops: &HashMap<usize, Pop>,
) -> bool {
    let cfg = &factuals.config.firm.mutual;
    let s = guild_craft_owners(firm, graph, factuals, pops);
    s.owners >= cfg.guild_min_craft_owners.max(1)
        && s.collective + 1e-12 >= cfg.guild_min_craft_stake
        && s.max_single_pop <= cfg.mutual_max_single_pop_share + 1e-12
}

/// Direct stake fraction in `firm_id` held by pops producing a labor good used by `firm`.
pub fn cooperative_worker_stake(
    firm: &Firm,
    graph: &OwnershipGraph,
    factuals: &Factuals,
    pops: &HashMap<usize, Pop>,
) -> f64 {
    let needed = firm_labor_inputs(firm, factuals);
    if needed.is_empty() {
        return 0.0;
    }
    let Some(holders) = graph.direct_holders(firm.id) else {
        return 0.0;
    };
    let mut sum = 0.0;
    for (&actor, &frac) in holders {
        if let Actor::Pop(pid) = actor {
            if let Some(pop) = pops.get(&pid) {
                let outputs = pop_labor_outputs(pop, factuals);
                if outputs.iter().any(|g| needed.contains(g)) {
                    sum += frac;
                }
            }
        }
    }
    sum.clamp(0.0, 1.0)
}

/// Direct stake fraction in `firm_id` held by pops crafting in the same industry as `firm`.
pub fn guild_craft_stake(
    firm: &Firm,
    graph: &OwnershipGraph,
    factuals: &Factuals,
    pops: &HashMap<usize, Pop>,
) -> f64 {
    let ind = firm_industries(firm, factuals);
    if ind.is_empty() {
        return 0.0;
    }
    let Some(holders) = graph.direct_holders(firm.id) else {
        return 0.0;
    };
    let mut sum = 0.0;
    for (&actor, &frac) in holders {
        if let Actor::Pop(pid) = actor {
            if let Some(pop) = pops.get(&pid) {
                let p_ind = pop_craft_industries(pop, factuals);
                if p_ind.iter().any(|t| ind.contains(t)) {
                    sum += frac;
                }
            }
        }
    }
    sum.clamp(0.0, 1.0)
}

/// Returns the sorted list of live member firm IDs belonging to a group firm
/// (`Association`, `Trust`, or `Guild`).
///
/// Membership is keyed on direct share ownership in the group firm OR
/// same-industry mutual ownership >= `association_min_mutual_stake` (regardless
/// of individual `< 20%` stake or centralization).
pub fn group_member_firms(
    group_id: usize,
    factuals: &Factuals,
    market: &Market,
    firms: &HashMap<usize, Firm>,
) -> Vec<usize> {
    let Some(group) = firms.get(&group_id) else {
        return Vec::new();
    };
    if group.is_dead() || !group.is_group_firm() {
        return Vec::new();
    }
    let min_mut = factuals.config.firm.mutual.association_min_mutual_stake;
    let group_ind = firm_industries(group, factuals);
    let mut members = BTreeSet::new();

    // 1. Direct firm shareholders of the group firm.
    if let Some(holders) = market.ownership_graph.direct_holders(group_id) {
        for (&actor, &frac) in holders {
            if let Actor::Firm(fid) = actor {
                if fid != group_id
                    && frac > 1e-12
                    && firms.get(&fid).is_some_and(|f| !f.is_dead() && !is_exempt(f, market))
                {
                    members.insert(fid);
                }
            }
        }
    }

    // 2. Same-industry firms linked by mutual ownership >= association threshold.
    if !group_ind.is_empty() {
        for &fid in &market.firms {
            if fid == group_id || members.contains(&fid) {
                continue;
            }
            let Some(f) = firms.get(&fid) else {
                continue;
            };
            if f.is_dead() || is_exempt(f, market) || f.is_group_firm() {
                continue;
            }
            let f_ind = firm_industries(f, factuals);
            if f_ind.iter().any(|t| group_ind.contains(t))
                && hub_member_mutual_stake(&market.ownership_graph, group_id, fid) + 1e-12 >= min_mut
            {
                members.insert(fid);
            }
        }
    }

    members.into_iter().collect()
}

/// Same as `group_member_firms`, operating on a firm slice (used inside `Market::market_day`).
pub fn group_member_firms_slice(
    group_id: usize,
    factuals: &Factuals,
    market: &Market,
    firms: &[Firm],
) -> Vec<usize> {
    let Some(group) = firms.iter().find(|f| f.id == group_id && !f.is_dead() && f.is_group_firm()) else {
        return Vec::new();
    };
    let min_mut = factuals.config.firm.mutual.association_min_mutual_stake;
    let group_ind = firm_industries(group, factuals);
    let mut members = BTreeSet::new();

    if let Some(holders) = market.ownership_graph.direct_holders(group_id) {
        for (&actor, &frac) in holders {
            if let Actor::Firm(fid) = actor {
                if fid != group_id
                    && frac > 1e-12
                    && firms.iter().any(|f| f.id == fid && !f.is_dead() && !is_exempt(f, market))
                {
                    members.insert(fid);
                }
            }
        }
    }

    if !group_ind.is_empty() {
        for f in firms {
            if f.id == group_id || members.contains(&f.id) || f.is_dead() || is_exempt(f, market) || f.is_group_firm() {
                continue;
            }
            let f_ind = firm_industries(f, factuals);
            if f_ind.iter().any(|t| group_ind.contains(t))
                && hub_member_mutual_stake(&market.ownership_graph, group_id, f.id) + 1e-12 >= min_mut
            {
                members.insert(f.id);
            }
        }
    }

    members.into_iter().collect()
}

/// Collects membership-keyed bidirectional first-dibs ties for all live
/// Associations, Trusts, and Guilds (regardless of `< 20%` stake or centralization).
///
/// - Every Association/Trust/Guild gets `(group_id, member_id)` ties with all its member firms.
/// - Trusts also get tight `(member_a, member_b)` peer first-dibs ties.
pub fn group_first_dibs_ties(
    market: &Market,
    factuals: &Factuals,
    firms: &[Firm],
) -> Vec<(usize, usize)> {
    let mut ties: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut group_ids: Vec<(usize, FirmStructure)> = firms
        .iter()
        .filter(|f| !f.is_dead() && f.is_group_firm())
        .map(|f| (f.id, f.structure))
        .collect();
    group_ids.sort_unstable_by_key(|&(id, _)| id);

    for (gid, structure) in group_ids {
        let members = group_member_firms_slice(gid, factuals, market, firms);
        for &mid in &members {
            let pair = if gid < mid { (gid, mid) } else { (mid, gid) };
            ties.insert(pair);
        }
        if structure == FirmStructure::Trust {
            for i in 0..members.len() {
                for j in (i + 1)..members.len() {
                    let a = members[i];
                    let b = members[j];
                    let pair = if a < b { (a, b) } else { (b, a) };
                    ties.insert(pair);
                }
            }
        }
    }

    ties.into_iter().collect()
}

/// Classifies live firms into `Cooperative`, `Guild`, `Association`, or `Trust`
/// based on live share ownership (including owner look-through) and industry ties.
///
/// Also upgrades an `Association` to a `Trust` when mutual ownership across its
/// same-industry members rises to `cfg.trust_min_mutual_stake`.
pub fn classify_mutual_structures(
    factuals: &Factuals,
    market: &Market,
    pops: &HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) {
    crate::game::partnership::set_owner_lookthrough_threshold(factuals.config.firm.mutual.owner_lookthrough_min_stake);
    let cfg = &factuals.config.firm.mutual;
    let mut ids: Vec<usize> = market.firms.iter().copied().collect();
    ids.sort_unstable();

    // Precompute industries per firm.
    let mut industries: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for &id in &ids {
        if let Some(f) = firms.get(&id).filter(|f| !f.is_dead() && !is_exempt(f, market)) {
            industries.insert(id, firm_industries(f, factuals));
        }
    }

    let mut updates: Vec<(usize, FirmStructure, bool)> = Vec::new();
    for &id in &ids {
        let Some(firm) = firms.get(&id) else {
            continue;
        };
        if firm.is_dead() || is_exempt(firm, market) {
            continue;
        }

        // 1. Cooperative check: >= cooperative_min_worker_owners distinct worker pops producing
        //    a labor good used by this firm collectively hold a supermajority, and no single pop
        //    holds a majority. Structures are re-evaluated daily, so a Cooperative or Guild that
        //    no longer qualifies (and was not seeded with a membership cap) reverts to Standard.
        if !firm.is_group_firm() {
            if qualifies_as_cooperative(firm, &market.ownership_graph, factuals, pops) {
                updates.push((id, FirmStructure::Cooperative, true));
                continue;
            }
        }

        // 2. Guild check: >= guild_min_craft_owners distinct pops crafting in the same industry
        //    collectively hold >= guild_min_craft_stake, and no single pop holds a majority.
        if qualifies_as_guild(firm, &market.ownership_graph, factuals, pops) {
            updates.push((id, FirmStructure::Guild, true));
            continue;
        }

        // 3a. Dedicated group firms (founded / co-founded Associations and Trusts whose
        //     membership-restricted shares are held by member firms) keep their membership
        //     from those restricted-share holders; the group need not own equity back in its
        //     members. An Association whose >= trust_min_members (>= 3) member firms are
        //     centralizing enough for a Trust, and whose member stakes in the group (or mutual
        //     stakes with it) clear the Trust bar, upgrades to a Trust.
        if matches!(firm.structure, FirmStructure::Association | FirmStructure::Trust) {
            if firm.structure == FirmStructure::Association {
                let sg = crate::game::share::share_id(id);
                let mut holders: Vec<usize> = firms
                    .iter()
                    .filter(|(fid, f)| **fid != id && !f.is_dead() && f.holding(sg) >= 1.0 - 1e-9)
                    .map(|(fid, _)| *fid)
                    .collect();
                holders.sort_unstable();
                let hub_ok = firm.personality.centralization + 1e-12 >= cfg.trust_min_centralization;
                // A willing member counts toward the Trust upgrade when its two-way mutual
                // ownership with the group clears the Trust bar, or when it is two-way
                // mutually invested (Trust bar) with at least trust_min_members - 1 other
                // willing members. Equal membership shares of the group alone do not count.
                let willing: Vec<usize> = holders
                    .iter()
                    .copied()
                    .filter(|mid| {
                        firms.get(mid).is_some_and(|f| {
                            f.personality.centralization + 1e-12 >= cfg.trust_min_centralization
                        })
                    })
                    .collect();
                let upgrade_min_rel = factuals.config.relations.trust_upgrade_min_relation;
                let need = cfg.trust_min_members.max(3);
                let mut trust_members = 0usize;
                for &mid in &willing {
                    let with_group = mutual_ownership(&market.ownership_graph, id, mid) + 1e-12
                        >= cfg.trust_min_mutual_stake
                        && market.relations.has_mutual_relation_at_least(
                            Actor::Firm(id),
                            Actor::Firm(mid),
                            upgrade_min_rel,
                        );
                    let linked = willing
                        .iter()
                        .filter(|&&o| {
                            o != mid
                                && mutual_ownership(&market.ownership_graph, mid, o) + 1e-12
                                    >= cfg.trust_min_mutual_stake
                                && market.relations.has_mutual_relation_at_least(
                                    Actor::Firm(mid),
                                    Actor::Firm(o),
                                    upgrade_min_rel,
                                )
                        })
                        .count();
                    if with_group || linked + 1 >= need {
                        trust_members += 1;
                    }
                }
                if hub_ok && trust_members >= cfg.trust_min_members.max(3) {
                    updates.push((id, FirmStructure::Trust, true));
                }
            }
            continue;
        }

        // 3b. Organic Association / Trust detection uses strict TWO-WAY mutual ownership
        //     (min of both directional effective stakes, with majority-owner look-through).
        //     A one-way holding (e.g. one rich pop owning 100% of A and small stakes in
        //     B/C/D) is an organization, not a mutual Association. Ordinary firms are not
        //     turned into group hubs here in the common case; multi-party clusters instead
        //     co-found a new Association (see run_association_cofounding).
        //    Cooperatives are left alone (a worker-owned firm is not turned into a group hub).
        if firm.structure == FirmStructure::Cooperative {
            continue;
        }
        let hub_c = firm.personality.centralization;
        let hub_wants_assoc = hub_c + 1e-12 >= cfg.association_hub_min_centralization;
        let hub_wants_trust = hub_c + 1e-12 >= cfg.trust_min_centralization;
        if !hub_wants_assoc && !hub_wants_trust {
            continue;
        }
        let rel_cfg = &factuals.config.relations;
        let assoc_min_rel = rel_cfg.association_min_relation;
        let trust_min_rel = if firm.structure == FirmStructure::Association {
            rel_cfg.trust_upgrade_min_relation
        } else {
            rel_cfg.direct_trust_min_relation
        };
        let hub_ind = industries.get(&id).cloned().unwrap_or_default();
        let mut assoc_by_ind: BTreeMap<String, usize> = BTreeMap::new();
        let mut trust_by_ind: BTreeMap<String, usize> = BTreeMap::new();
        let mut direct_assoc_count = 0usize;
        let mut direct_trust_count = 0usize;

        for (&other_id, other_ind) in &industries {
            if other_id == id {
                continue;
            }
            let Some(other) = firms.get(&other_id) else {
                continue;
            };
            if other.is_group_firm() {
                continue;
            }
            let other_c = other.personality.centralization;
            let member_ok_assoc = hub_wants_assoc
                && other_c + 1e-12 >= cfg.association_min_centralization
                && market.relations.has_mutual_relation_at_least(
                    Actor::Firm(id),
                    Actor::Firm(other_id),
                    assoc_min_rel,
                );
            let member_ok_trust = hub_wants_trust
                && other_c + 1e-12 >= cfg.trust_min_centralization
                && market.relations.has_mutual_relation_at_least(
                    Actor::Firm(id),
                    Actor::Firm(other_id),
                    trust_min_rel,
                );
            if !member_ok_assoc && !member_ok_trust {
                continue;
            }
            // Strict two-way mutual ownership.
            let m_score = mutual_ownership(&market.ownership_graph, id, other_id);
            if m_score + 1e-12 < cfg.association_min_mutual_stake {
                continue;
            }
            let trust_stake = m_score + 1e-12 >= cfg.trust_min_mutual_stake;
            if !hub_ind.is_empty() {
                if other_ind.iter().any(|t| hub_ind.contains(t)) {
                    if member_ok_assoc {
                        direct_assoc_count += 1;
                    }
                    if member_ok_trust && trust_stake {
                        direct_trust_count += 1;
                    }
                }
            } else {
                for tag in other_ind {
                    if member_ok_assoc {
                        *assoc_by_ind.entry(tag.clone()).or_insert(0) += 1;
                    }
                    if member_ok_trust && trust_stake {
                        *trust_by_ind.entry(tag.clone()).or_insert(0) += 1;
                    }
                }
            }
        }

        let min_assoc = cfg.association_min_members.max(3);
        let min_trust = cfg.trust_min_members.max(3);
        let max_trust = direct_trust_count.max(trust_by_ind.values().copied().max().unwrap_or(0));
        let max_assoc = direct_assoc_count.max(assoc_by_ind.values().copied().max().unwrap_or(0));

        if max_trust >= min_trust {
            updates.push((id, FirmStructure::Trust, true));
        } else if max_assoc >= min_assoc && firm.structure != FirmStructure::Trust {
            updates.push((id, FirmStructure::Association, true));
        }
    }

    let default_cap = cfg.default_max_shares_per_member;
    for (id, new_struct, set_cap) in updates {
        if let Some(f) = firms.get_mut(&id) {
            f.structure = new_struct;
            if set_cap && f.max_shares_per_member <= 0.0 {
                f.max_shares_per_member = default_cap;
            }
        }
    }
}

/// Allocates the next unused firm id.
fn next_firm_id(market: &Market, firms: &HashMap<usize, Firm>) -> usize {
    let mut id = firms
        .keys()
        .copied()
        .chain(market.firms.iter().copied())
        .max()
        .unwrap_or(0)
        + 1;
    while market.issued_ownership(crate::game::market::OwnershipSubject::Firm(id)) > 0.0 {
        id += 1;
    }
    id
}

/// Founds a shared group firm (`Association`, `Trust`, or `Guild`) running a
/// shared `EconomicModule` (`DomesticMerchant`, `BorderMerchant`, or `Bank`)
/// funded by pooled capital from member firms and/or member pops with
/// membership-restricted shares.
///
/// Strictly conserves coin. Returns the new group firm id on success.
#[allow(clippy::too_many_arguments)]
pub fn found_group_firm(
    structure: FirmStructure,
    module_kind: GroupModuleKind,
    member_firm_ids: &[usize],
    member_pop_ids: &[usize],
    capital_per_member: f64,
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) -> Option<usize> {
    let coin = market.principal()?;
    if member_firm_ids.is_empty() && member_pop_ids.is_empty() {
        return None;
    }
    let gid = next_firm_id(market, firms);
    let name = match structure {
        FirmStructure::Association => format!("Association {}", gid),
        FirmStructure::Trust => format!("Trust {}", gid),
        FirmStructure::Guild => format!("Guild {}", gid),
        FirmStructure::Cooperative => format!("Cooperative {}", gid),
        _ => format!("Mutual {}", gid),
    };
    let mut group = Firm::new(gid, name);
    group.structure = structure;
    group.max_shares_per_member = factuals.config.firm.mutual.default_max_shares_per_member.max(1.0);
    group.held_days = factuals.config.firm.found_hold_days;
    group.personality = Personality::drawn(turn.rotate_left(32) ^ gid as u64);

    match module_kind {
        GroupModuleKind::DomesticMerchant => {
            let _ = crate::game::econ_module::try_add_module(&mut group, EconomicModule::new_domestic_merchant());
        }
        GroupModuleKind::BorderMerchant => {
            let idle = market.external.as_ref().map_or(0, |e| e.merchant_idle_days);
            let _ = crate::game::econ_module::try_add_module(&mut group, EconomicModule::new_border_merchant(idle));
        }
        GroupModuleKind::Bank => {
            let _ = crate::game::econ_module::try_add_module(&mut group, EconomicModule::new_bank());
        }
    }

    let mut total_capital = 0.0;
    let mut admitted = 0usize;
    let mut sorted_firms: Vec<usize> = member_firm_ids.to_vec();
    sorted_firms.sort_unstable();
    sorted_firms.dedup();
    for fid in sorted_firms {
        if let Some(mut mf) = firms.remove(&fid) {
            let (sh, paid) = admit_member_firm(
                factuals,
                &mut group,
                &mut mf,
                1.0,
                capital_per_member,
                Some(coin),
            );
            if sh >= 1.0 {
                admitted += 1;
                total_capital += paid;
            }
            firms.insert(fid, mf);
        }
    }

    let mut sorted_pops: Vec<usize> = member_pop_ids.to_vec();
    sorted_pops.sort_unstable();
    sorted_pops.dedup();
    for pid in sorted_pops {
        if let Some(pop) = pops.get_mut(&pid) {
            let (mut sh, mut paid) = admit_member_pop(factuals, &mut group, pop, 1.0, capital_per_member, Some(coin));
            if sh < 1.0 && capital_per_member > 0.0 {
                // Load-time seeding: pops hold no coin until day 1's starting top-up.
                let (s0, p0) = admit_member_pop(factuals, &mut group, pop, 1.0, 0.0, Some(coin));
                sh = s0;
                paid = p0;
            }
            if sh >= 1.0 {
                admitted += 1;
                total_capital += paid;
            }
        }
    }

    if admitted == 0 {
        return None;
    }

    group.starting_capital = Some(total_capital);
    market.firms.insert(gid);
    firms.insert(gid, group);
    Some(gid)
}



fn live_pop_owner_stake(
    firm: &Firm,
    pops: &HashMap<usize, Pop>,
    firms: &HashMap<usize, Firm>,
    qualifies: impl Fn(&Pop) -> bool,
) -> PopOwnerStake {
    let sg = crate::game::share::share_id(firm.id);
    // Denominator: live held share units of all outside holders (pops and other
    // firms, excluding the firm's own treasury), the same source of truth as
    // OwnershipGraph. firm.shares_outstanding can drift from live holdings.
    let mut total = 0.0;
    for p in pops.values() {
        total += p.holding(sg).max(0.0);
    }
    for f in firms.values() {
        if f.id != firm.id {
            total += f.holding(sg).max(0.0);
        }
    }
    let mut out = PopOwnerStake::default();
    if total <= 1e-9 {
        return out;
    }
    let mut ids: Vec<usize> = pops.keys().copied().collect();
    ids.sort_unstable();
    for pid in ids {
        let held = pops[&pid].holding(sg);
        if held <= 1e-9 {
            continue;
        }
        let frac = held / total;
        out.max_single_pop = out.max_single_pop.max(frac);
        if qualifies(&pops[&pid]) {
            out.owners += 1;
            out.collective += frac;
        }
    }
    out.collective = out.collective.clamp(0.0, 1.0);
    out
}

/// Sets firm.shares_outstanding to the live share units held outside its
/// treasury: pops and other firms. The firm's own treasury is not outstanding.
fn sync_shares_outstanding(id: usize, pops: &HashMap<usize, Pop>, firms: &mut HashMap<usize, Firm>) {
    let sg = crate::game::share::share_id(id);
    let mut total = 0.0;
    for p in pops.values() {
        total += p.holding(sg).max(0.0);
    }
    for f in firms.values() {
        if f.id != id {
            total += f.holding(sg).max(0.0);
        }
    }
    if let Some(f) = firms.get_mut(&id) {
        f.shares_outstanding = total;
    }
}

fn live_cooperative_ok(firm: &Firm, factuals: &Factuals, pops: &HashMap<usize, Pop>, firms: &HashMap<usize, Firm>) -> bool {
    let cfg = &factuals.config.firm.mutual;
    let needed = firm_labor_inputs(firm, factuals);
    if needed.is_empty() {
        return false;
    }
    let s = live_pop_owner_stake(firm, pops, firms, |p| {
        pop_labor_outputs(p, factuals).iter().any(|g| needed.contains(g))
    });
    s.owners >= cfg.cooperative_min_worker_owners.max(1)
        && s.collective + 1e-12 >= cfg.cooperative_min_worker_stake
        && s.max_single_pop <= cfg.mutual_max_single_pop_share + 1e-12
}

fn live_guild_ok(firm: &Firm, factuals: &Factuals, pops: &HashMap<usize, Pop>, firms: &HashMap<usize, Firm>) -> bool {
    let cfg = &factuals.config.firm.mutual;
    let ind = firm_industries(firm, factuals);
    if ind.is_empty() {
        return false;
    }
    let s = live_pop_owner_stake(firm, pops, firms, |p| {
        pop_craft_industries(p, factuals).iter().any(|t| ind.contains(t))
    });
    s.owners >= cfg.guild_min_craft_owners.max(1)
        && s.collective + 1e-12 >= cfg.guild_min_craft_stake
        && s.max_single_pop <= cfg.mutual_max_single_pop_share + 1e-12
}

fn live_member_firms(group_id: usize, firms: &HashMap<usize, Firm>) -> Vec<usize> {
    let sg = crate::game::share::share_id(group_id);
    let mut ids: Vec<usize> = firms
        .iter()
        .filter(|(fid, f)| **fid != group_id && !f.is_dead() && f.holding(sg) >= 1.0 - 1e-9)
        .map(|(fid, _)| *fid)
        .collect();
    ids.sort_unstable();
    ids
}

fn dedicated_association_ok(group_id: usize, factuals: &Factuals, firms: &HashMap<usize, Firm>) -> bool {
    let cfg = &factuals.config.firm.mutual;
    let Some(group) = firms.get(&group_id) else { return false };
    if group.personality.centralization + 1e-12 < cfg.association_hub_min_centralization {
        return false;
    }
    let members = live_member_firms(group_id, firms);
    members.len() >= cfg.association_min_members.max(3)
        && members.iter().all(|m| {
            firms[m].personality.centralization + 1e-12 >= cfg.association_min_centralization
        })
}

fn dedicated_trust_ok(group_id: usize, factuals: &Factuals, firms: &HashMap<usize, Firm>) -> bool {
    let cfg = &factuals.config.firm.mutual;
    let Some(group) = firms.get(&group_id) else { return false };
    if group.personality.centralization + 1e-12 < cfg.trust_min_centralization {
        return false;
    }
    let members = live_member_firms(group_id, firms);
    members.len() >= cfg.trust_min_members.max(3)
        && members.iter().all(|m| {
            firms[m].personality.centralization + 1e-12 >= cfg.trust_min_centralization
        })
}

fn demote_to_standard(firm: &mut Firm) {
    firm.structure = FirmStructure::Standard;
    // Clear the membership cap so the firm's shares trade normally again.
    firm.max_shares_per_member = 0.0;
}

fn organic_group_links(
    id: usize,
    factuals: &Factuals,
    market: &Market,
    firms: &HashMap<usize, Firm>,
    trust: bool,
) -> usize {
    let cfg = &factuals.config.firm.mutual;
    let Some(hub) = firms.get(&id) else { return 0 };
    let hub_c = hub.personality.centralization;
    let hub_ok = if trust {
        hub_c + 1e-12 >= cfg.trust_min_centralization
    } else {
        hub_c + 1e-12 >= cfg.association_hub_min_centralization
    };
    if !hub_ok {
        return 0;
    }
    let hub_ind = firm_industries(hub, factuals);
    let stake_min = if trust { cfg.trust_min_mutual_stake } else { cfg.association_min_mutual_stake };
    let mut count = 0usize;
    for (&oid, other) in firms {
        if oid == id || other.is_dead() || is_exempt(other, market) || other.is_group_firm() {
            continue;
        }
        let oc = other.personality.centralization;
        let ok_c = if trust {
            oc + 1e-12 >= cfg.trust_min_centralization
        } else {
            oc + 1e-12 >= cfg.association_min_centralization
        };
        if !ok_c {
            continue;
        }
        if !hub_ind.is_empty() && !firm_industries(other, factuals).iter().any(|t| hub_ind.contains(t)) {
            continue;
        }
        if mutual_ownership(&market.ownership_graph, id, oid) + 1e-12 >= stake_min {
            count += 1;
        }
    }
    count
}

/// Daily re-check placeholder.
pub fn recheck_mutual_structures(
    factuals: &mut Factuals,
    market: &Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) {
    crate::game::partnership::set_owner_lookthrough_threshold(factuals.config.firm.mutual.owner_lookthrough_min_stake);
    let cfg = factuals.config.firm.mutual.clone();
    let mut ids: Vec<usize> = market.firms.iter().copied().collect();
    ids.sort_unstable();
    let mut pop_ids: Vec<usize> = pops.keys().copied().collect();
    pop_ids.sort_unstable();

    for id in ids {
        if firms.get(&id).is_some_and(|f| !f.is_dead()) {
            sync_shares_outstanding(id, pops, firms);
        }
        let Some(structure) = firms.get(&id).filter(|f| !f.is_dead()).map(|f| f.structure) else {
            continue;
        };
        match structure {
            FirmStructure::Cooperative => {
                if live_cooperative_ok(&firms[&id], factuals, pops, firms) {
                    continue;
                }
                let needed = firm_labor_inputs(&firms[&id], factuals);
                let sg = crate::game::share::share_id(id);
                for &pid in &pop_ids {
                    if live_cooperative_ok(&firms[&id], factuals, pops, firms) {
                        break;
                    }
                    let eligible = pops.get(&pid).is_some_and(|p| {
                        p.holding(sg) < 1.0 - 1e-9
                            && pop_labor_outputs(p, factuals).iter().any(|g| needed.contains(g))
                    });
                    if !eligible {
                        continue;
                    }
                    let mut group = firms.remove(&id).unwrap();
                    let pop = pops.get_mut(&pid).unwrap();
                    admit_member_pop(factuals, &mut group, pop, 1.0, 0.0, None);
                    firms.insert(id, group);
                }
                if !live_cooperative_ok(&firms[&id], factuals, pops, firms) {
                    demote_to_standard(firms.get_mut(&id).unwrap());
                }
            }
            FirmStructure::Guild => {
                if live_guild_ok(&firms[&id], factuals, pops, firms) {
                    continue;
                }
                let ind = firm_industries(&firms[&id], factuals);
                let sg = crate::game::share::share_id(id);
                for &pid in &pop_ids {
                    if live_guild_ok(&firms[&id], factuals, pops, firms) {
                        break;
                    }
                    let eligible = pops.get(&pid).is_some_and(|p| {
                        p.holding(sg) < 1.0 - 1e-9
                            && pop_craft_industries(p, factuals).iter().any(|t| ind.contains(t))
                    });
                    if !eligible {
                        continue;
                    }
                    let mut group = firms.remove(&id).unwrap();
                    let pop = pops.get_mut(&pid).unwrap();
                    admit_member_pop(factuals, &mut group, pop, 1.0, 0.0, None);
                    firms.insert(id, group);
                }
                if !live_guild_ok(&firms[&id], factuals, pops, firms) {
                    demote_to_standard(firms.get_mut(&id).unwrap());
                }
            }
            FirmStructure::Association | FirmStructure::Trust => {
                let members = live_member_firms(id, firms);
                if members.is_empty() {
                    let ok_assoc = organic_group_links(id, factuals, market, firms, false)
                        >= cfg.association_min_members.max(3);
                    let ok_trust = organic_group_links(id, factuals, market, firms, true)
                        >= cfg.trust_min_members.max(3);
                    let f = firms.get_mut(&id).unwrap();
                    if structure == FirmStructure::Trust && !ok_trust {
                        if ok_assoc {
                            f.structure = FirmStructure::Association;
                        } else {
                            demote_to_standard(f);
                        }
                    } else if structure == FirmStructure::Association && !ok_assoc {
                        demote_to_standard(f);
                    }
                    continue;
                }
                let is_trust = structure == FirmStructure::Trust;
                macro_rules! valid {
                    ($f:expr) => {
                        if is_trust {
                            dedicated_trust_ok(id, factuals, $f)
                        } else {
                            dedicated_association_ok(id, factuals, $f)
                        }
                    };
                }
                if !valid!(firms) {
                    let group_ind = {
                        let mut ind = firm_industries(&firms[&id], factuals);
                        for m in live_member_firms(id, firms) {
                            ind.extend(firm_industries(&firms[&m], factuals));
                        }
                        ind
                    };
                    let min_c = if structure == FirmStructure::Trust {
                        cfg.trust_min_centralization
                    } else {
                        cfg.association_min_centralization
                    };
                    let sg = crate::game::share::share_id(id);
                    let mut cands: Vec<usize> = firms
                        .iter()
                        .filter(|(fid, f)| {
                            **fid != id
                                && !f.is_dead()
                                && !is_exempt(f, market)
                                && !f.is_group_firm()
                                && f.holding(sg) < 1.0 - 1e-9
                                && f.personality.centralization + 1e-12 >= min_c
                                && firm_industries(f, factuals).iter().any(|t| group_ind.contains(t))
                        })
                        .map(|(fid, _)| *fid)
                        .collect();
                    cands.sort_unstable();
                    for cid in cands {
                        if valid!(firms) {
                            break;
                        }
                        let linked = live_member_firms(id, firms).iter().any(|&m| {
                            mutual_ownership(&market.ownership_graph, m, cid) + 1e-12
                                >= cfg.association_min_mutual_stake
                        });
                        if !linked {
                            continue;
                        }
                        let Some(mut cand) = firms.remove(&cid) else { continue };
                        if let Some(group) = firms.get_mut(&id) {
                            admit_member_firm(factuals, group, &mut cand, 1.0, 0.0, None);
                        }
                        firms.insert(cid, cand);
                    }
                }
                if valid!(firms) {
                    continue;
                }
                if structure == FirmStructure::Trust && dedicated_association_ok(id, factuals, firms) {
                    firms.get_mut(&id).unwrap().structure = FirmStructure::Association;
                } else {
                    demote_to_standard(firms.get_mut(&id).unwrap());
                }
            }
            _ => {}
        }
    }
}

/// Multi-party mutual Association co-founding.
///
/// Finds clusters of `>= association_min_members` (`>= 3`) live `Standard` or
/// `Partnership` firms in the same industry that are mutually invested two ways
/// (each pair's `mutual_ownership`, with majority-owner look-through, `>=
/// association_min_mutual_stake`), are willing (each member `centralization >=
/// association_min_centralization`, and the cluster average `>=
/// association_hub_min_centralization`), and are not already members of a live
/// Association or Trust in that industry. Each cluster mutually co-invests in a
/// **new** `Association` firm running a `DomesticMerchant` module, via
/// [`found_group_firm`]: every founder contributes `cofound_purse_fraction` of its own purse
/// (only founders that can afford it join) and receives one membership-restricted
/// share. Strictly conserves coin. At most one co-founding per industry every
/// `association_cofound_cooldown_days` days, and none while a live Association or
/// Trust already covers that industry.
///
/// Returns the ids of the Associations founded today.
pub fn run_association_cofounding(
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<usize> {
    crate::game::partnership::set_owner_lookthrough_threshold(factuals.config.firm.mutual.owner_lookthrough_min_stake);
    let Some(coin) = market.principal() else {
        return Vec::new();
    };
    let cfg = factuals.config.firm.mutual.clone();
    let min_members = cfg.association_min_members.max(3);

    let mut ids: Vec<usize> = market.firms.iter().copied().collect();
    ids.sort_unstable();

    // Industries already covered by a live Association or Trust, and the member
    // firms holding those groups' restricted shares.
    let mut covered: BTreeSet<String> = BTreeSet::new();
    let mut grouped_members: BTreeSet<usize> = BTreeSet::new();
    for &gid in &ids {
        let Some(g) = firms.get(&gid) else { continue };
        if g.is_dead() || !matches!(g.structure, FirmStructure::Association | FirmStructure::Trust) {
            continue;
        }
        let sg = crate::game::share::share_id(gid);
        let mut inds = firm_industries(g, factuals);
        for &fid in &ids {
            if fid != gid && firms.get(&fid).is_some_and(|f| !f.is_dead() && f.holding(sg) >= 1.0 - 1e-9) {
                grouped_members.insert(fid);
                if let Some(f) = firms.get(&fid) {
                    inds.extend(firm_industries(f, factuals));
                }
            }
        }
        covered.extend(inds);
    }

    // Candidate firms by industry.
    let mut by_ind: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for &id in &ids {
        let Some(f) = firms.get(&id) else { continue };
        if f.is_dead()
            || is_exempt(f, market)
            || !matches!(f.structure, FirmStructure::Standard | FirmStructure::Partnership)
            || grouped_members.contains(&id)
            || f.personality.centralization + 1e-12 < cfg.association_min_centralization
        {
            continue;
        }
        for tag in firm_industries(f, factuals) {
            by_ind.entry(tag).or_default().push(id);
        }
    }

    let mut founded = Vec::new();
    let mut used: BTreeSet<usize> = BTreeSet::new();
    for (ind, cands) in by_ind {
        if covered.contains(&ind) {
            continue;
        }
        if let Some(&last) = market.association_cofound_last_day.get(&ind) {
            if turn < last.saturating_add(cfg.association_cofound_cooldown_days as u64) {
                continue;
            }
        }
        let cands: Vec<usize> = cands.into_iter().filter(|c| !used.contains(c)).collect();
        if cands.len() < min_members {
            continue;
        }
        // Greedy clique: start from each candidate, add later candidates mutually
        // linked two-way with every member already chosen (both ownership and rapport).
        let assoc_min_rel = factuals.config.relations.association_min_relation;
        let mut cluster: Vec<usize> = Vec::new();
        for (i, &start) in cands.iter().enumerate() {
            let mut trial = vec![start];
            for &other in &cands[i + 1..] {
                let linked = trial.iter().all(|&m| {
                    mutual_ownership(&market.ownership_graph, m, other) + 1e-12
                        >= cfg.association_min_mutual_stake
                        && market.relations.has_mutual_relation_at_least(
                            Actor::Firm(m),
                            Actor::Firm(other),
                            assoc_min_rel,
                        )
                });
                if linked {
                    trial.push(other);
                }
            }
            if trial.len() >= min_members {
                cluster = trial;
                break;
            }
        }
        if cluster.len() < min_members {
            continue;
        }
        let avg_c: f64 = cluster
            .iter()
            .map(|id| firms.get(id).map(|f| f.personality.centralization).unwrap_or(0.0))
            .sum::<f64>()
            / cluster.len() as f64;
        if avg_c + 1e-12 < cfg.association_hub_min_centralization {
            continue;
        }
        let frac = cfg.cofound_purse_fraction.clamp(0.0, 1.0);
        let affordable: Vec<usize> = cluster.clone();
        if affordable.len() < min_members {
            continue;
        }
        if let Some(gid) = found_group_firm(
            FirmStructure::Association,
            GroupModuleKind::DomesticMerchant,
            &affordable,
            &[],
            0.0,
            turn,
            factuals,
            market,
            pops,
            firms,
        ) {
            // Each founder contributes cofound_purse_fraction of its own purse.
            let sg = crate::game::share::share_id(gid);
            let mut pooled = 0.0;
            for &fid in &affordable {
                if !firms.get(&fid).is_some_and(|f| f.holding(sg) >= 1.0 - 1e-9) {
                    continue;
                }
                let give = crate::game::share::round_coin(firms[&fid].holding(coin) * frac);
                if give > 0.0 {
                    let moved = firms.get_mut(&fid).unwrap().release_good(coin, give);
                    pooled += moved;
                }
            }
            if let Some(g) = firms.get_mut(&gid) {
                g.receive_good(coin, pooled);
                g.starting_capital = Some(g.holding(coin));
            }
            let seed_rel = factuals.config.relations.association_min_relation.max(crate::game::config::ASSOCIATION_COFOUND_SEED_RELATION);
            for &fid in &affordable {
                market.relations.add_mutual_relation(
                    crate::game::actor::Actor::Firm(gid),
                    crate::game::actor::Actor::Firm(fid),
                    seed_rel,
                );
            }
            market.association_cofound_last_day.insert(ind, turn);
            used.extend(affordable.iter().copied());
            founded.push(gid);
        }
    }
    founded
}

/// Seeding / founding helper for a **Cooperative**: pools capital from worker
/// pops into a production firm running `process_id` with membership-restricted
/// shares (`FirmStructure::Cooperative`). Strictly conserves coin.
#[allow(clippy::too_many_arguments)]
pub fn found_cooperative(
    process_id: usize,
    worker_pop_ids: &[usize],
    capital_per_pop: f64,
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) -> Option<usize> {
    let coin = market.principal()?;
    if worker_pop_ids.is_empty() || !factuals.processes.contains_key(&process_id) {
        return None;
    }
    let cid = next_firm_id(market, firms);
    let mut coop = Firm::new(cid, format!("Cooperative {}", cid));
    coop.structure = FirmStructure::Cooperative;
    coop.max_shares_per_member = factuals.config.firm.mutual.default_max_shares_per_member.max(1.0);
    coop.held_days = factuals.config.firm.found_hold_days;
    coop.personality = Personality::drawn(turn.rotate_left(32) ^ cid as u64);
    coop.add_production_line(ProductionLine {
        process: process_id,
        target: Some(factuals.config.firm.found_target),
        inputs: Vec::new(),
        attempted: 0.0,
        completed: 0.0,
    });

    let mut total_capital = 0.0;
    let mut admitted = 0usize;
    let mut sorted_pops: Vec<usize> = worker_pop_ids.to_vec();
    sorted_pops.sort_unstable();
    sorted_pops.dedup();
    for pid in sorted_pops {
        if let Some(pop) = pops.get_mut(&pid) {
            let (mut sh, mut paid) = admit_member_pop(
                factuals,
                &mut coop,
                pop,
                1.0,
                capital_per_pop,
                Some(coin),
            );
            if sh < 1.0 && capital_per_pop > 0.0 {
                // Load-time seeding: pops hold no coin until day 1's starting
                // top-up, so admit the member without a capital payment.
                let (s0, p0) = admit_member_pop(factuals, &mut coop, pop, 1.0, 0.0, Some(coin));
                sh = s0;
                paid = p0;
            }
            if sh >= 1.0 {
                admitted += 1;
                total_capital += paid;
            }
        }
    }
    if admitted == 0 {
        return None;
    }
    coop.starting_capital = Some(total_capital);
    market.firms.insert(cid);
    firms.insert(cid, coop);
    Some(cid)
}

/// Seeding / founding helper for a **Guild**: combines craftsmen pops and
/// same-industry member firms into a membership-restricted `Guild` firm running
/// `process_id` (plus an optional shared `DomesticMerchant` module). Strictly
/// conserves coin.
#[allow(clippy::too_many_arguments)]
pub fn found_guild(
    process_id: usize,
    member_firm_ids: &[usize],
    craft_pop_ids: &[usize],
    capital_per_member: f64,
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) -> Option<usize> {
    let coin = market.principal()?;
    if (member_firm_ids.is_empty() && craft_pop_ids.is_empty())
        || !factuals.processes.contains_key(&process_id)
    {
        return None;
    }
    let gid = next_firm_id(market, firms);
    let mut guild = Firm::new(gid, format!("Guild {}", gid));
    guild.structure = FirmStructure::Guild;
    guild.max_shares_per_member = factuals.config.firm.mutual.default_max_shares_per_member.max(1.0);
    guild.held_days = factuals.config.firm.found_hold_days;
    guild.personality = Personality::drawn(turn.rotate_left(32) ^ gid as u64);
    guild.add_production_line(ProductionLine {
        process: process_id,
        target: Some(factuals.config.firm.found_target),
        inputs: Vec::new(),
        attempted: 0.0,
        completed: 0.0,
    });
    guild.econ_modules.push(EconomicModule::new_domestic_merchant());

    let mut total_capital = 0.0;
    let mut admitted = 0usize;

    let mut sorted_firms: Vec<usize> = member_firm_ids.to_vec();
    sorted_firms.sort_unstable();
    sorted_firms.dedup();
    for fid in sorted_firms {
        if let Some(mut mf) = firms.remove(&fid) {
            let (sh, paid) = admit_member_firm(
                factuals,
                &mut guild,
                &mut mf,
                1.0,
                capital_per_member,
                Some(coin),
            );
            if sh >= 1.0 {
                admitted += 1;
                total_capital += paid;
            }
            firms.insert(fid, mf);
        }
    }

    let mut sorted_pops: Vec<usize> = craft_pop_ids.to_vec();
    sorted_pops.sort_unstable();
    sorted_pops.dedup();
    for pid in sorted_pops {
        if let Some(pop) = pops.get_mut(&pid) {
            let (mut sh, mut paid) = admit_member_pop(factuals, &mut guild, pop, 1.0, capital_per_member, Some(coin));
            if sh < 1.0 && capital_per_member > 0.0 {
                // Load-time seeding: pops hold no coin until day 1's starting top-up.
                let (s0, p0) = admit_member_pop(factuals, &mut guild, pop, 1.0, 0.0, Some(coin));
                sh = s0;
                paid = p0;
            }
            if sh >= 1.0 {
                admitted += 1;
                total_capital += paid;
            }
        }
    }

    if admitted == 0 {
        return None;
    }
    guild.starting_capital = Some(total_capital);
    market.firms.insert(gid);
    firms.insert(gid, guild);
    Some(gid)
}

/// Daily dues collection and conditional struggling-member support for all live
/// group firms (`Association`, `Trust`, `Guild`).
///
/// 1. **Dues:** Each profitable member firm pays `dues_rate` of its positive
///    daily profit (capped by its spare coin above reserves; zero fixed cash
///    floors) into the group firm's pool.
/// 2. **Conditional support:** The group firm props up a struggling member ONLY
///    when the member has a temporary liquidity squeeze (low runway or starving),
///    `support_cooldown == 0`, AND is viable (non-negative average margin and
///    not structurally `is_non_viable`). Never unconditional zombie life-support.
///
/// Surplus in the group firm flows back to members via normal `pay_owners`.
/// Strictly conserves coin.
pub fn run_group_dues_and_support(
    factuals: &Factuals,
    market: &Market,
    firms: &mut HashMap<usize, Firm>,
) -> GroupFinanceSummary {
    let mut summary = GroupFinanceSummary::default();
    let Some(coin) = market.principal() else {
        return summary;
    };
    let cfg = &factuals.config.firm.mutual;

    let mut group_ids: Vec<usize> = market
        .firms
        .iter()
        .copied()
        .filter(|id| firms.get(id).is_some_and(|f| !f.is_dead() && f.is_group_firm()))
        .collect();
    group_ids.sort_unstable();

    for gid in group_ids {
        let members = group_member_firms(gid, factuals, market, firms);
        if members.is_empty() {
            continue;
        }

        // Pass 1: Profitable members pay a percentage slice of daily profit as dues.
        if cfg.dues_rate > 0.0 {
            for &mid in &members {
                let due = {
                    let Some(m) = firms.get(&mid) else {
                        continue;
                    };
                    if m.is_dead() || is_exempt(m, market) {
                        continue;
                    }
                    let avg_margin = m.average_margin().unwrap_or(0.0);
                    let day_profit = (m.budget.sold_value + m.budget.dividend_income
                        - m.budget.input_cost
                        - m.budget.wage
                        - m.budget.rot_cost
                        - m.budget.depreciation)
                        .max(0.0);
                    if avg_margin <= 0.0 || day_profit <= 1e-9 {
                        continue;
                    }
                    let keep = m.reserve_target + m.line_fund + m.plan.fund + m.econ_reserve_need(market, factuals);
                    let spare = (m.holding(coin) - keep).max(0.0);
                    round_coin((day_profit * cfg.dues_rate).min(spare))
                };
                if due <= 1e-9 {
                    continue;
                }
                let mut member = firms.remove(&mid).unwrap();
                let mut group = firms.remove(&gid).unwrap();
                let moved = member.release_good(coin, due);
                if moved > 0.0 {
                    group.receive_good(coin, moved);
                    summary.dues_payments += 1;
                    summary.dues_coin += moved;
                    summary.transfers.push((mid, gid, moved));
                }
                firms.insert(mid, member);
                firms.insert(gid, group);
            }
        }

        // Pass 2: Conditional support for viable squeezed members (respecting cooldown & reserve).
        if cfg.support_max_cash_share > 0.0 {
            for &mid in &members {
                let grant = {
                    let (Some(group), Some(member)) = (firms.get(&gid), firms.get(&mid)) else {
                        continue;
                    };
                    if group.is_dead() || member.is_dead() || member.support_cooldown > 0 {
                        continue;
                    }
                    // Conditional viability gate: refuse structurally unprofitable zombie firms.
                    if member.average_margin().is_some_and(|m| m < 0.0)
                        || is_non_viable(member, factuals, market)
                    {
                        continue;
                    }
                    let day_cost = member.day_cost().unwrap_or(0.0);
                    let cash = member.holding(coin);
                    let squeezed = member.starve_days >= 1
                        || (day_cost > 1e-9 && cash < day_cost * cfg.support_min_runway_days);
                    if !squeezed {
                        continue;
                    }
                    let g_keep = group.reserve_target
                        + group.line_fund
                        + group.plan.fund
                        + group.econ_reserve_need(market, factuals);
                    let g_spare = (group.holding(coin) - g_keep).max(0.0);
                    let cap = g_spare * cfg.support_max_cash_share;
                    let want = (day_cost * (cfg.support_min_runway_days + 1.0) - cash)
                        .max(day_cost);
                    round_coin(want.min(cap))
                };
                if grant <= 1e-9 {
                    continue;
                }
                let mut group = firms.remove(&gid).unwrap();
                let mut member = firms.remove(&mid).unwrap();
                let moved = group.release_good(coin, grant);
                if moved > 0.0 {
                    member.receive_good(coin, moved);
                    member.starve_days = 0;
                    member.support_cooldown = cfg.support_cooldown_days;
                    summary.support_payments += 1;
                    summary.support_coin += moved;
                    summary.transfers.push((gid, mid, moved));
                }
                firms.insert(gid, group);
                firms.insert(mid, member);
            }
        }
    }

    summary
}

/// Convenience scenario seeding helper: seeds one **Cooperative** (pooled from
/// eligible worker pops producing a labor good used by an open industrial
/// process) and one **Guild** (combining same-industry firms and craftsmen pops)
/// when matching processes, pops, and firms exist.
///
/// Strictly conserves coin. Returns `(Option<coop_id>, Option<guild_id>)`.
pub fn seed_cooperative_and_guild_examples(
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) -> (Option<usize>, Option<usize>) {
    crate::game::partnership::set_owner_lookthrough_threshold(factuals.config.firm.mutual.owner_lookthrough_min_stake);
    let Some(coin) = market.principal() else {
        return (None, None);
    };

    // 1. Seed Cooperative: find an industrial process requiring a labor good
    //    produced by at least 2 listed pops with spare coin.
    let mut coop_id = None;
    let mut proc_ids: Vec<usize> = factuals.processes.keys().copied().collect();
    proc_ids.sort_unstable();
    let labor_goods: BTreeSet<usize> = factuals
        .processes
        .values()
        .filter(|p| p.is_labor())
        .filter_map(|p| p.outputs.first().map(|o| o.good))
        .collect();

    for &pid in &proc_ids {
        let Some(proc) = factuals.get_process(pid) else {
            continue;
        };
        if proc.is_labor() || proc.is_subsistence() {
            continue;
        }
        let needed_labor: BTreeSet<usize> = proc
            .inputs
            .iter()
            .filter(|i| !i.is_optional() && labor_goods.contains(&i.good))
            .map(|i| i.good)
            .collect();
        if needed_labor.is_empty() {
            continue;
        }
        let mut workers: Vec<usize> = market
            .pops
            .iter()
            .copied()
            .filter(|id| {
                pops.get(id).is_some_and(|p| {
                    pop_labor_outputs(p, factuals)
                        .iter()
                        .any(|g| needed_labor.contains(g))
                })
            })
            .collect();
        workers.sort_unstable();
        // A Cooperative needs at least cooperative_min_worker_owners distinct worker pops.
        if workers.len() >= factuals.config.firm.mutual.cooperative_min_worker_owners.max(2) {
            workers.truncate(4);
            coop_id = found_cooperative(pid, &workers, 0.0, turn, factuals, market, pops, firms);
            if coop_id.is_some() {
                break;
            }
        }
    }

    // 2. Seed Guild: find a process whose industry matches both live firms and
    //    at least one craftsman pop with spare coin.
    let mut guild_id = None;
    for &pid in &proc_ids {
        let Some(proc) = factuals.get_process(pid) else {
            continue;
        };
        if proc.is_labor() || proc.is_subsistence() {
            continue;
        }
        let p_ind: BTreeSet<String> = if !proc.categories.is_empty() {
            proc.categories.iter().cloned().collect()
        } else if let Some(out) = proc.outputs.first() {
            [format!("good:{}", out.good)].into_iter().collect()
        } else {
            continue;
        };
        let mut craft_pops: Vec<usize> = market
            .pops
            .iter()
            .copied()
            .filter(|id| {
                pops.get(id).is_some_and(|p| {
                    pop_craft_industries(p, factuals)
                        .iter()
                        .any(|t| p_ind.contains(t))
                })
            })
            .collect();
        craft_pops.sort_unstable();
        // A Guild needs at least guild_min_craft_owners distinct craft pops.
        if craft_pops.len() < factuals.config.firm.mutual.guild_min_craft_owners.max(1) {
            continue;
        }
        let mut ind_firms: Vec<usize> = market
            .firms
            .iter()
            .copied()
            .filter(|id| {
                firms.get(id).is_some_and(|f| {
                    !f.is_dead()
                        && !f.is_membership_restricted()
                        && f.holding(coin) >= 10.0
                        && firm_industries(f, factuals).iter().any(|t| p_ind.contains(t))
                })
            })
            .collect();
        ind_firms.sort_unstable();
        if !ind_firms.is_empty() {
            craft_pops.truncate(3);
            let min_craft = factuals.config.firm.mutual.guild_min_craft_stake.clamp(0.01, 0.99);
            let max_firms = (((craft_pops.len() as f64) * (1.0 - min_craft) / min_craft).floor() as usize).clamp(1, 3);
            ind_firms.truncate(max_firms);
            guild_id = found_guild(
                pid,
                &ind_firms,
                &craft_pops,
                0.0,
                turn,
                factuals,
                market,
                pops,
                firms,
            );
            if guild_id.is_some() {
                break;
            }
        }
    }

    // Capitalize load-time seeds the way the scenario's starting firms are
    // funded: those firms carry an opening coin purse in their stock, while pops
    // start with 0 coin until day 1. Each seed is topped up to the median opening
    // coin of the firms already listed, drawn proportionally from those firms'
    // purses, so the seeding strictly conserves coin. Only before the first day
    // (turn 0), so no ledger day is open and the moved coin is part of day 1's
    // opening holdings.
    if turn == 0 {
        let seeds: Vec<usize> = [coop_id, guild_id].into_iter().flatten().collect();
        let mut donors: Vec<usize> = firms
            .iter()
            .filter(|(id, f)| !f.is_dead() && !seeds.contains(*id) && f.holding(coin) > 0.0)
            .map(|(id, _)| *id)
            .collect();
        donors.sort_unstable();
        let mut purses: Vec<f64> = donors.iter().map(|id| firms[id].holding(coin)).collect();
        purses.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let target = purses.get(purses.len() / 2).copied().unwrap_or(0.0);
        // Fund the seeds together: each seed is topped up toward the median, and
        // the donors give at most half their pool so starting firms keep a purse.
        let shorts: Vec<(usize, f64)> = seeds
            .iter()
            .map(|&id| (id, (target - firms.get(&id).map(|f| f.holding(coin)).unwrap_or(0.0)).max(0.0)))
            .collect();
        let want: f64 = shorts.iter().map(|s| s.1).sum();
        let pool: f64 = donors.iter().map(|d| firms[d].holding(coin)).sum();
        let budget = want.min(pool * 0.5);
        if want > 0.0 && budget > 0.0 {
            let scale = budget / want;
            for (id, short) in shorts {
                let take = short * scale;
                if take <= 0.0 {
                    continue;
                }
                let pool_now: f64 = donors.iter().map(|d| firms[d].holding(coin)).sum();
                if pool_now <= 0.0 {
                    break;
                }
                let mut moved = 0.0;
                for &d in &donors {
                    let donor = firms.get_mut(&d).unwrap();
                    let part = (take * donor.holding(coin) / pool_now).min(donor.holding(coin));
                    if part > 0.0 {
                        moved += donor.release_good(coin, part);
                    }
                }
                if let Some(f) = firms.get_mut(&id) {
                    f.receive_good(coin, moved);
                    f.starting_capital = Some(f.holding(coin));
                }
            }
        }
    }

    (coop_id, guild_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::auction::{default_intents, run_auctions_with, AuctionIntent};
    use crate::game::coordination::run_group_price_coordination;
    use crate::game::econ_module::oversight_complexity;
    use crate::game::firm::FirmPRow;
    use crate::game::good::{Good, TIME};
    use crate::game::internal_trade::run_off_market_supply_with_ties;
    use crate::game::job::JobLine;
    use crate::game::partnership::{merge_partnership, mutual_ownership, refresh_partnerships};
    use crate::game::pop::SellOffer;
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::share::{issue_for_capital, liquidate, share_id};
    use crate::game::subfirm::{absorb_parent_collapse_losses, build_target_profiles, run_rescue_buyouts};
    use rand::rngs::StdRng;
    use rand::SeedableRng;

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

    fn base_world() -> (Factuals, Market) {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, make_good(1, "coin"));
        factuals.goods.insert(2, make_good(2, "ore"));
        factuals.goods.insert(3, make_good(3, "iron"));
        factuals.goods.insert(4, make_good(4, "tools"));
        factuals.goods.insert(5, make_good(5, "smith_labor"));

        // Labor process 100 -> smith_labor (good 5)
        let mut p_labor = Process::new(100, "smith_labor", 0);
        p_labor.inputs.push(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false));
        p_labor.outputs.push(ProcessOutput { good: 5, amount: 1.0, fixed: false });
        p_labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(100, p_labor);

        // Craft process 101 -> tools (good 4), category "smithing"
        let mut p_craft = Process::new(101, "craft_tools", 0);
        p_craft.inputs.push(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false));
        p_craft.inputs.push(ProcessInput::new(3, 1.0, false, InputType::Destroyed, false));
        p_craft.outputs.push(ProcessOutput { good: 4, amount: 1.0, fixed: false });
        p_craft.categories.push("smithing".into());
        factuals.processes.insert(101, p_craft);

        // Industrial process 102: ore + smith_labor -> iron, category "smithing"
        let mut p_ind = Process::new(102, "smelt_iron", 0);
        p_ind.inputs.push(ProcessInput::new(2, 1.0, false, InputType::Destroyed, false));
        p_ind.inputs.push(ProcessInput::new(5, 1.0, false, InputType::Destroyed, false));
        p_ind.outputs.push(ProcessOutput { good: 3, amount: 1.0, fixed: false });
        p_ind.process_tags.push(ProcessTag::Industrial);
        p_ind.categories.push("smithing".into());
        factuals.processes.insert(102, p_ind);

        // Industrial process 103: iron -> tools, category "smithing"
        let mut p_tools = Process::new(103, "forge_tools", 0);
        p_tools.inputs.push(ProcessInput::new(3, 1.0, false, InputType::Destroyed, false));
        p_tools.outputs.push(ProcessOutput { good: 4, amount: 1.0, fixed: false });
        p_tools.process_tags.push(ProcessTag::Industrial);
        p_tools.categories.push("smithing".into());
        factuals.processes.insert(103, p_tools);

        let mut market = Market::new(1);
        market.currencies = vec![1];
        market.set_amv(1, 1.0);
        market.set_amv(2, 2.0);
        market.set_amv(3, 5.0);
        market.set_amv(4, 12.0);
        market.set_amv(5, 1.0);
        (factuals, market)
    }

    #[test]
    fn restricted_shares_blocked_in_auctions_acquire_rescue_and_redeemed_on_death() {
        let (mut factuals, mut market) = base_world();
        let mut group = Firm::new(10, "Smiths Assoc".into());
        group.structure = FirmStructure::Association;
        group.max_shares_per_member = 1.0;

        let mut member = Firm::new(11, "MemberA".into());
        member.receive_good(1, 200.0);
        let mut buyer = Firm::new(12, "Acquirer".into());
        buyer.receive_good(1, 500.0);
        buyer.personality.aggression = 0.8;

        // Admission respects max_shares_per_member = 1.0 and conserves coin.
        let (sh, paid) = admit_member_firm(&mut factuals, &mut group, &mut member, 3.0, 20.0, Some(1));
        assert_eq!(sh, 1.0);
        assert_eq!(paid, 20.0);
        assert_eq!(group.shares_outstanding, 1.0);
        let sg = share_id(10);

        // Even with forged intents AND empty-intent fallback, open auctions must NOT trade restricted shares.
        let mut pops = vec![Pop::new(1)];
        pops[0].property.insert(1, PopPRow::new(500.0));
        let mut firms_vec = vec![group.clone(), member.clone(), buyer.clone()];
        let def_intents = default_intents(&market, &factuals, &pops, &firms_vec);
        assert!(!def_intents.iter().any(|i| i.good == sg), "default_intents must skip restricted shares");

        let forged = vec![
            AuctionIntent { actor: Actor::Firm(12), good: sg, bid: Some(100.0), reasonable_ask: None, unreasonable_ask: None },
            AuctionIntent { actor: Actor::Firm(11), good: sg, bid: None, reasonable_ask: Some(1.0), unreasonable_ask: None },
        ];
        let mut rng = StdRng::seed_from_u64(42);
        run_auctions_with(&mut market, &factuals, &mut pops, &mut firms_vec, &mut rng, &forged);
        assert_eq!(firms_vec[2].holding(sg), 0.0, "forged auction bid must not buy restricted share");
        // Empty-intent fallback must also skip restricted shares.
        run_auctions_with(&mut market, &factuals, &mut pops, &mut firms_vec, &mut rng, &[]);
        assert_eq!(firms_vec[2].holding(sg), 0.0, "fallback auction must not trade restricted share");

        // issue_for_capital refuses restricted targets.
        let (left, right) = firms_vec.split_at_mut(2);
        let (iss, cap) = issue_for_capital(&mut factuals, &mut left[0], &mut right[0], 1, 50.0, 10.0);
        assert_eq!((iss, cap), (0.0, 0.0));

        // build_target_profiles & run_rescue_buyouts skip restricted targets.
        market.firms.extend([10, 11, 12]);
        let mut firms_map: HashMap<usize, Firm> = [(10, group), (11, member), (12, buyer)].into_iter().collect();
        firms_map.get_mut(&10).unwrap().starve_days = 2;
        let profiles = build_target_profiles(&factuals, &market, &firms_map);
        assert!(!profiles.contains_key(&10), "restricted firm must be excluded from Acquire profiles");
        let rescues = run_rescue_buyouts(&mut factuals, &market, &mut firms_map);
        assert!(rescues.is_empty(), "rescue buyouts must skip restricted firms");

        // Member death redeems restricted share back to group treasury instead of passing to outsiders.
        let mut pop_map: HashMap<usize, Pop> = [(1, Pop::new(1))].into_iter().collect();
        pop_map.get_mut(&1).unwrap().property.insert(share_id(11), PopPRow::new(10.0));
        let mut dying_member = firms_map.remove(&11).unwrap();
        liquidate(&mut dying_member, &market, &mut pop_map, &mut firms_map, Some(1));
        assert_eq!(pop_map[&1].holding(sg), 0.0, "restricted share must NOT pass to outsider pop");
        assert_eq!(firms_map[&10].holding(sg), 1.0, "restricted share must redeem to group treasury");
        assert_eq!(firms_map[&10].shares_outstanding, 0.0);
        assert!(firms_map[&10].is_dead(), "group with 0 remaining members marks dead");
    }

    #[test]
    fn group_firms_exempt_from_parent_oversight_and_collapse_loss_sharing() {
        let (factuals, mut market) = base_world();
        let mut member = Firm::new(1, "Member".into());
        member.personality.centralization = 1.0;
        member.receive_good(1, 500.0);
        member.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));

        let mut group = Firm::new(2, "Trust".into());
        group.structure = FirmStructure::Trust;
        group.receive_good(1, 300.0);

        let firms_map: HashMap<usize, Firm> = [(1, member), (2, group)].into_iter().collect();
        let pops: HashMap<usize, Pop> = HashMap::default();
        market.firms.extend([1, 2]);
        let g = OwnershipGraph::build_from_maps(&market, &pops, &firms_map);

        assert_eq!(g.controlling_parent_of(2), None, "group firm must have no controlling parent");
        let own_c: HashMap<usize, f64> = [(1, 10.0), (2, 50.0)].into_iter().collect();
        assert_eq!(
            oversight_complexity(1, &g, &own_c, &factuals.config.firm.subfirm),
            0.0,
            "member owning group firm must pay 0 parent oversight"
        );

        let mut firms_mut = firms_map;
        firms_mut.get_mut(&1).unwrap().pending_tax = 900.0; // uncovered loss
        firms_mut.get_mut(&1).unwrap().dead = true;
        let pulled = absorb_parent_collapse_losses(1, 1, &factuals, &mut firms_mut);
        assert!(pulled.is_empty(), "group firm must NOT absorb member collapse losses");
        assert_eq!(firms_mut[&2].holding(1), 300.0);
    }

    #[test]
    fn mutual_ownership_with_owner_lookthrough_detects_partnerships_associations_and_trusts() {
        let (factuals, mut market) = base_world();
        let mut p1 = Pop::new(1);
        let mut p2 = Pop::new(2);
        // Shared owners: Pop 1 holds 60% of F1 and 40% of F2; Pop 2 holds 40% of F1 and 60% of F2.
        p1.property.insert(share_id(1), PopPRow::new(6.0));
        p2.property.insert(share_id(1), PopPRow::new(4.0));
        p1.property.insert(share_id(2), PopPRow::new(4.0));
        p2.property.insert(share_id(2), PopPRow::new(6.0));

        // One-sided parent->child subsidiary: F1 owns 100% of F3.
        let mut f1 = Firm::new(1, "F1".into());
        f1.personality.centralization = 1.0;
        f1.property.insert(share_id(3), FirmPRow::new().with_quantity(10.0));
        let f2 = Firm::new(2, "F2".into());
        let f3 = Firm::new(3, "Child".into());

        let pops: HashMap<usize, Pop> = [(1, p1), (2, p2)].into_iter().collect();
        let mut firms: HashMap<usize, Firm> = [(1, f1), (2, f2), (3, f3)].into_iter().collect();
        market.firms.extend([1, 2, 3]);
        market.relations.add_mutual_relation(Actor::Firm(1), Actor::Firm(2), 0.50);
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);

        // Controlling-owner look-through (> 0.20): both shared owners control each side,
        // so each direction carries 60% + 40% = 100%.
        assert!((mutual_ownership(&market.ownership_graph, 1, 2) - 1.0).abs() < 1e-9);
        assert_eq!(mutual_ownership(&market.ownership_graph, 1, 3), 0.0, "subsidiary is not a partnership");

        let pairs = refresh_partnerships(&factuals, &mut market, &mut firms);
        assert!(pairs.contains(&(1, 2)));
        assert!(!pairs.contains(&(1, 3)));
        assert_eq!(firms[&1].structure, FirmStructure::Partnership);
        assert_eq!(firms[&2].structure, FirmStructure::Partnership);

        // Association -> Trust upgrade test across 3 same-industry firms + hub firm 20.
        let mut pops2_extra: Vec<(usize, Pop)> = Vec::new();
        let mut firms2: HashMap<usize, Firm> = HashMap::default();
        let mut market2 = market.clone();
        market2.firms.clear();
        let mut hub = Firm::new(20, "Hub".into());
        hub.personality.centralization = 0.5;
        hub.add_production_line(ProductionLine { process: 102, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        firms2.insert(20, hub);
        market2.firms.insert(20);
        for mid in [21, 22, 23] {
            let mut m = Firm::new(mid, format!("M{}", mid));
            m.personality.centralization = 0.5;
            m.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            // Small mutual ownership (1/10 = 0.10 >= 0.05 association threshold, < 0.20 trust threshold)
            m.property.insert(share_id(20), FirmPRow::new().with_quantity(1.0));
            m.shares_outstanding = 10.0;
            firms2.insert(mid, m);
            // Two-way: the hub holds 10% of each member too.
            firms2.get_mut(&20).unwrap().property.insert(share_id(mid), FirmPRow::new().with_quantity(1.0));
            market2.firms.insert(mid);
            market2.relations.add_mutual_relation(Actor::Firm(20), Actor::Firm(mid), 0.50);
        }
        let mut pop_hub = Pop::new(9);
        pop_hub.property.insert(share_id(20), PopPRow::new(7.0));
        // Member firms are widely held: each outside pop owns 1.5/9 <= 0.20 of a member,
        // so no shared owner is a controlling owner of a member and look-through adds nothing.
        for mid in [21usize, 22, 23] {
            for j in 0..6usize {
                let mut o = Pop::new(100 + mid * 10 + j);
                o.property.insert(share_id(mid), PopPRow::new(1.5));
                pops2_extra.push((100 + mid * 10 + j, o));
            }
        }
        let mut pops2: HashMap<usize, Pop> = [(9, pop_hub)].into_iter().collect();
        pops2.extend(pops2_extra.drain(..));
        market2.pops.extend(pops2.keys().copied());
        market2.ownership_graph = OwnershipGraph::build_from_maps(&market2, &pops2, &firms2);
        classify_mutual_structures(&factuals, &market2, &pops2, &mut firms2);
        assert_eq!(firms2[&20].structure, FirmStructure::Association);

        // Raise two-way mutual ownership to >= 0.20 -> qualifies as Trust.
        for mid in [21, 22, 23] {
            firms2.get_mut(&mid).unwrap().property.get_mut(&share_id(20)).unwrap().quantity = 3.0;
            firms2.get_mut(&20).unwrap().property.get_mut(&share_id(mid)).unwrap().quantity = 3.0;
        }
        let mut pops3 = pops2;
        pops3.get_mut(&9).unwrap().property.get_mut(&share_id(20)).unwrap().quantity = 1.0;
        market2.ownership_graph = OwnershipGraph::build_from_maps(&market2, &pops3, &firms2);
        classify_mutual_structures(&factuals, &market2, &pops3, &mut firms2);
        assert_eq!(firms2[&20].structure, FirmStructure::Trust);
    }

    #[test]
    fn merge_partnership_moves_modules_cancels_cross_shares_compensates_holders_and_conserves_coin() {
        let (_factuals, mut market) = base_world();
        let mut p1 = Pop::new(1);
        let mut p2 = Pop::new(2);
        p1.property.insert(share_id(1), PopPRow::new(6.0));
        p2.property.insert(share_id(2), PopPRow::new(6.0));

        let mut f1 = Firm::new(1, "PartnerA".into());
        f1.shares_outstanding = 10.0;
        f1.receive_good(1, 100.0);
        f1.property.insert(share_id(2), FirmPRow::new().with_quantity(4.0));
        f1.add_production_line(ProductionLine { process: 102, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });

        let mut f2 = Firm::new(2, "PartnerB".into());
        f2.shares_outstanding = 10.0;
        f2.receive_good(1, 80.0);
        f2.receive_good(3, 15.0);
        f2.property.insert(share_id(1), FirmPRow::new().with_quantity(4.0));
        f2.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        f2.econ_modules.push(EconomicModule::new_domestic_merchant());

        let mut pops: HashMap<usize, Pop> = [(1, p1), (2, p2)].into_iter().collect();
        let mut firms: HashMap<usize, Firm> = [(1, f1), (2, f2)].into_iter().collect();
        market.firms.extend([1, 2]);

        let coin_before = firms[&1].holding(1) + firms[&2].holding(1);
        assert!(merge_partnership(1, 2, &market, &mut pops, &mut firms));

        assert!(firms[&2].is_dead());
        assert_eq!(firms[&1].holding(1) + firms[&2].holding(1), coin_before, "coin must be strictly conserved");
        assert_eq!(firms[&1].holding(3), 15.0, "goods must move to survivor");
        assert_eq!(firms[&1].production_line_count(), 2, "non-duplicate production lines must move");
        assert!(firms[&1].is_domestic_merchant(), "DomesticMerchant module must move to survivor");
        assert_eq!(firms[&1].holding(share_id(2)), 0.0, "cross-held absorbed shares cancelled");
        assert!(pops[&2].holding(share_id(1)) >= 1.0, "absorbed partner's shareholder compensated with survivor shares");
        let actual_out = pops[&1].holding(share_id(1)) + pops[&2].holding(share_id(1));
        assert!((firms[&1].shares_outstanding - actual_out).abs() < 1e-9, "shares_outstanding matches live holders");
    }

    #[test]
    fn cooperative_and_guild_detection_and_seeding_conserve_coin() {
        let (mut factuals, mut market) = base_world();
        let mut w1 = Pop::new(1);
        w1.job.lines[0] = JobLine::new(100, Some(1.0), vec![]); // smith_labor
        w1.property.insert(1, PopPRow::new(50.0));
        let mut w2 = Pop::new(2);
        w2.job.lines[0] = JobLine::new(100, Some(1.0), vec![]);
        w2.property.insert(1, PopPRow::new(50.0));
        let mut w3 = Pop::new(4);
        w3.job.lines[0] = JobLine::new(100, Some(1.0), vec![]);
        w3.property.insert(1, PopPRow::new(50.0));
        let mut craft = Pop::new(3);
        craft.job.lines[0] = JobLine::new(101, Some(1.0), vec![]); // craft_tools ("smithing")
        craft.property.insert(1, PopPRow::new(50.0));
        let mut craft2 = Pop::new(5);
        craft2.job.lines[0] = JobLine::new(101, Some(1.0), vec![]);
        craft2.property.insert(1, PopPRow::new(50.0));
        let mut craft3 = Pop::new(6);
        craft3.job.lines[0] = JobLine::new(101, Some(1.0), vec![]);
        craft3.property.insert(1, PopPRow::new(50.0));

        let mut existing = Firm::new(1, "Forge".into());
        existing.receive_good(1, 50.0);
        existing.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });

        let mut pops: HashMap<usize, Pop> =
            [(1, w1), (2, w2), (3, craft), (4, w3), (5, craft2), (6, craft3)].into_iter().collect();
        let mut firms: HashMap<usize, Firm> = [(1, existing)].into_iter().collect();
        market.pops.extend([1, 2, 3, 4, 5, 6]);
        market.firms.insert(1);

        let coin_before: f64 = pops.values().map(|p| p.holding(1)).sum::<f64>()
            + firms.values().map(|f| f.holding(1)).sum::<f64>();

        let (cid, gid) = seed_cooperative_and_guild_examples(1, &mut factuals, &mut market, &mut pops, &mut firms);
        let cid = cid.expect("cooperative seeded");
        let gid = gid.expect("guild seeded");

        let coin_after: f64 = pops.values().map(|p| p.holding(1)).sum::<f64>()
            + firms.values().map(|f| f.holding(1)).sum::<f64>();
        assert!((coin_before - coin_after).abs() < 1e-9, "seeding must conserve coin");

        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        assert!(cooperative_worker_stake(&firms[&cid], &market.ownership_graph, &factuals, &pops) > 0.50);
        assert!(guild_craft_stake(&firms[&gid], &market.ownership_graph, &factuals, &pops) >= 0.35);
        assert_eq!(firms[&cid].structure, FirmStructure::Cooperative);
        assert_eq!(firms[&gid].structure, FirmStructure::Guild);
        assert!(firms[&cid].is_membership_restricted());
        assert!(firms[&gid].is_membership_restricted());
    }

    fn worker_pop(id: usize, coin: f64) -> Pop {
        let mut p = Pop::new(id);
        p.job.lines[0] = JobLine::new(100, Some(1.0), vec![]); // smith_labor
        if coin > 0.0 {
            p.property.insert(1, PopPRow::new(coin));
        }
        p
    }

    fn craft_pop(id: usize) -> Pop {
        let mut p = Pop::new(id);
        p.job.lines[0] = JobLine::new(101, Some(1.0), vec![]); // craft_tools ("smithing")
        p
    }

    /// A smelter (process 102) that uses smith_labor and is in "smithing", owned by
    /// the given (pop, shares) holders; the remainder of 10 shares is held by the
    /// firm itself-free outside firm 99 (a non-pop owner).
    fn owned_smelter(holders: &[(usize, f64)]) -> Firm {
        let mut f = Firm::new(1, "Smelter".into());
        f.shares_outstanding = 10.0;
        f.add_production_line(ProductionLine { process: 102, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        let held: f64 = holders.iter().map(|h| h.1).sum();
        let _ = held;
        f
    }

    fn classify_with(holders: &[(usize, f64)], pops: HashMap<usize, Pop>) -> FirmStructure {
        let (factuals, mut market) = base_world();
        let mut firm = owned_smelter(holders);
        let mut pops = pops;
        for &(pid, sh) in holders {
            if let Some(p) = pops.get_mut(&pid) {
                p.property.insert(share_id(1), PopPRow::new(sh));
            }
        }
        let held: f64 = holders.iter().map(|h| h.1).sum();
        let mut outside = Firm::new(99, "Outside".into());
        if held < 10.0 {
            outside.property.insert(share_id(1), FirmPRow::new().with_quantity(10.0 - held));
        }
        let _ = &mut firm;
        market.firms.extend([1, 99]);
        market.pops.extend(pops.keys().copied());
        let mut firms: HashMap<usize, Firm> = [(1, firm), (99, outside)].into_iter().collect();
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        firms[&1].structure
    }

    #[test]
    fn cooperative_classification_requires_three_workers_supermajority_and_no_pop_majority() {
        // Solo owner who sells the firm's labor stays Standard.
        let pops: HashMap<usize, Pop> = [(1, worker_pop(1, 0.0))].into_iter().collect();
        assert_eq!(classify_with(&[(1, 10.0)], pops), FirmStructure::Standard);

        // 2 worker pops holding all shares stay Standard.
        let pops: HashMap<usize, Pop> = [(1, worker_pop(1, 0.0)), (2, worker_pop(2, 0.0))].into_iter().collect();
        assert_eq!(classify_with(&[(1, 5.0), (2, 5.0)], pops), FirmStructure::Standard);

        // 3 worker pops with 55% total stay Standard.
        let pops: HashMap<usize, Pop> =
            [(1, worker_pop(1, 0.0)), (2, worker_pop(2, 0.0)), (3, worker_pop(3, 0.0))].into_iter().collect();
        assert_eq!(classify_with(&[(1, 2.0), (2, 2.0), (3, 1.5)], pops), FirmStructure::Standard);

        // 3 worker pops with 70% total where one pop holds 55% stay Standard.
        let pops: HashMap<usize, Pop> =
            [(1, worker_pop(1, 0.0)), (2, worker_pop(2, 0.0)), (3, worker_pop(3, 0.0))].into_iter().collect();
        assert_eq!(classify_with(&[(1, 5.5), (2, 1.0), (3, 0.5)], pops), FirmStructure::Standard);

        // 3 worker pops with 70% total, none holding > 50%, classify as Cooperative.
        let pops: HashMap<usize, Pop> =
            [(1, worker_pop(1, 0.0)), (2, worker_pop(2, 0.0)), (3, worker_pop(3, 0.0))].into_iter().collect();
        assert_eq!(classify_with(&[(1, 3.0), (2, 2.0), (3, 2.0)], pops), FirmStructure::Cooperative);
    }

    #[test]
    fn guild_classification_needs_several_craft_pops_and_no_pop_majority() {
        // A solo craftsman owning 100% of an ordinary workshop stays Standard.
        let pops: HashMap<usize, Pop> = [(1, craft_pop(1))].into_iter().collect();
        assert_eq!(classify_with(&[(1, 10.0)], pops), FirmStructure::Standard);

        // 3 craft pops with 60% total, none holding > 50%, classify as Guild
        // (they are not labor pops, so the firm is not a Cooperative).
        let pops: HashMap<usize, Pop> = [(1, craft_pop(1)), (2, craft_pop(2)), (3, craft_pop(3))].into_iter().collect();
        assert_eq!(classify_with(&[(1, 2.0), (2, 2.0), (3, 2.0)], pops), FirmStructure::Guild);

        // 3 craft pops where one holds 55% stay Standard.
        let pops: HashMap<usize, Pop> = [(1, craft_pop(1)), (2, craft_pop(2)), (3, craft_pop(3))].into_iter().collect();
        assert_eq!(classify_with(&[(1, 5.5), (2, 1.0), (3, 1.0)], pops), FirmStructure::Standard);
    }

    #[test]
    fn seeding_works_at_load_when_pops_hold_no_coin() {
        let (mut factuals, mut market) = base_world();
        let mut pops: HashMap<usize, Pop> = HashMap::default();
        for id in 1..=3 {
            pops.insert(id, worker_pop(id, 0.0));
        }
        for id in 4..=6 {
            pops.insert(id, craft_pop(id));
        }
        let mut existing = Firm::new(1, "Forge".into());
        existing.receive_good(1, 50.0);
        existing.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        let mut firms: HashMap<usize, Firm> = [(1, existing)].into_iter().collect();
        market.pops.extend(pops.keys().copied());
        market.firms.insert(1);

        let (cid, gid) = seed_cooperative_and_guild_examples(0, &mut factuals, &mut market, &mut pops, &mut firms);
        let cid = cid.expect("cooperative seeded at load with coinless pops");
        let gid = gid.expect("guild seeded at load with coinless pops");
        assert_eq!(firms[&cid].structure, FirmStructure::Cooperative);
        assert_eq!(firms[&gid].structure, FirmStructure::Guild);
        // Load-time seeds get the opening purse of the scenario's starting firms.
        assert!(firms[&cid].holding(1) > 0.0, "coop coin {}", firms[&cid].holding(1));
        assert!(firms[&gid].holding(1) > 0.0, "guild coin {}", firms[&gid].holding(1));
    }

    #[test]
    fn restricted_share_auction_volume_resets_to_zero_the_day_it_is_skipped() {
        let (mut factuals, mut market) = base_world();
        let mut firm = Firm::new(10, "Trader".into());
        firm.shares_outstanding = 10.0;
        firm.econ_modules.push(crate::game::econ_module::EconomicModule::new_share_registry(crate::game::econ_module::ShareRegistry::default_new()));
        let sg = share_id(10);
        let mut share = make_good(sg, "Trader share");
        share.tags = [crate::game::good::GoodTag::Share, crate::game::good::GoodTag::Auctioned].into_iter().collect();
        factuals.goods.insert(sg, share);
        market.set_amv(sg, 5.0);
        market.goods.entry(sg).or_default();
        let mut seller = Pop::new(1);
        seller.property.insert(sg, PopPRow::new(10.0));
        seller.property.insert(1, PopPRow::new(0.0));
        let mut buyer = Pop::new(2);
        buyer.property.insert(1, PopPRow::new(500.0));
        let mut pops = vec![seller, buyer];
        let mut firms_vec = vec![firm];
        let mut rng = StdRng::seed_from_u64(7);

        // Day 1: unrestricted share trades on the auction.
        let intents = vec![
            AuctionIntent { actor: Actor::Pop(2), good: sg, bid: Some(100.0), reasonable_ask: None, unreasonable_ask: None },
            AuctionIntent { actor: Actor::Pop(1), good: sg, bid: None, reasonable_ask: Some(1.0), unreasonable_ask: None },
        ];
        run_auctions_with(&mut market, &factuals, &mut pops, &mut firms_vec, &mut rng, &intents);
        let traded = market.goods.get(&sg).map(|g| g.volume).unwrap_or(0.0);
        assert!(traded > 0.0, "share should trade while unrestricted, volume {traded}");

        // Day 2: the firm becomes membership-restricted, so its share is skipped.
        firms_vec[0].structure = FirmStructure::Association;
        firms_vec[0].max_shares_per_member = 1.0;
        run_auctions_with(&mut market, &factuals, &mut pops, &mut firms_vec, &mut rng, &intents);
        let after = market.goods.get(&sg).map(|g| g.volume).unwrap_or(0.0);
        assert_eq!(after, 0.0, "restricted share volume must be today's (0), not a stale prior day");
    }

    /// Hub 20 plus same-industry members, each member holding `member_stake` of the
    /// hub's 10 shares. Personalities set by the caller.
    fn group_world(
        member_ids: &[usize],
        member_stake: f64,
        hub_c: f64,
        member_c: f64,
    ) -> (Factuals, Market, HashMap<usize, Pop>, HashMap<usize, Firm>) {
        let (factuals, mut market) = base_world();
        let mut hub = Firm::new(20, "Hub".into());
        hub.personality.centralization = hub_c;
        hub.shares_outstanding = 10.0;
        hub.add_production_line(ProductionLine { process: 102, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        let mut firms: HashMap<usize, Firm> = [(20, hub)].into_iter().collect();
        market.firms.insert(20);
        let mut held = 0.0;
        for &mid in member_ids {
            let mut m = Firm::new(mid, format!("M{}", mid));
            m.personality.centralization = member_c;
            m.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            m.property.insert(share_id(20), FirmPRow::new().with_quantity(member_stake));
            m.shares_outstanding = 10.0;
            market.relations.add_mutual_relation(Actor::Firm(20), Actor::Firm(mid), 0.50);
            held += member_stake;
            firms.insert(mid, m);
            market.firms.insert(mid);
            // Two-way mutual ownership: the hub holds the same stake in each member.
            firms.get_mut(&20).unwrap().property.insert(share_id(mid), FirmPRow::new().with_quantity(member_stake));
        }
        let mut owner = Pop::new(9);
        owner.property.insert(share_id(20), PopPRow::new((10.0 - held).max(0.0)));
        for &mid in member_ids {
            owner.property.insert(share_id(mid), PopPRow::new(10.0 - member_stake));
        }
        let pops: HashMap<usize, Pop> = [(9, owner)].into_iter().collect();
        market.pops.insert(9);
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        (factuals, market, pops, firms)
    }

    #[test]
    fn controlling_shareholder_owner_look_through() {
        crate::game::partnership::set_owner_lookthrough_threshold(0.20);
        let (_factuals, mut market) = base_world();
        // Pop 1 holds 15% of A (tiny minority) and 30% of B.
        let mut p1 = Pop::new(1);
        p1.property.insert(share_id(1), PopPRow::new(1.5));
        p1.property.insert(share_id(2), PopPRow::new(3.0));
        let mut a_rest = Pop::new(2);
        a_rest.property.insert(share_id(1), PopPRow::new(8.5));
        let mut b_rest = Pop::new(3);
        b_rest.property.insert(share_id(2), PopPRow::new(7.0));
        let mut fa = Firm::new(1, "A".into());
        fa.shares_outstanding = 10.0;
        let mut fb = Firm::new(2, "B".into());
        fb.shares_outstanding = 10.0;
        let pops: HashMap<usize, Pop> = [(1, p1), (2, a_rest), (3, b_rest)].into_iter().collect();
        let firms: HashMap<usize, Firm> = [(1, fa), (2, fb)].into_iter().collect();
        market.firms.extend([1, 2]);
        market.pops.extend([1, 2, 3]);
        let g = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        assert_eq!(crate::game::partnership::effective_stake_via_majority_owners(&g, 1, 2), 0.0,
            "tiny minority shared owner (15% of A) must not add its B shares to A's stake");
        // Reverse direction: Pop 1 holds 30% of B (controlling), so its 15% of A counts for B.
        assert_eq!(crate::game::partnership::effective_stake_via_majority_owners(&g, 2, 1), 0.15);

        // Exactly 20% of A is not controlling (strictly greater than the threshold).
        let mut pops20 = pops.clone();
        pops20.get_mut(&1).unwrap().property.get_mut(&share_id(1)).unwrap().quantity = 2.0;
        pops20.get_mut(&2).unwrap().property.get_mut(&share_id(1)).unwrap().quantity = 8.0;
        let g20 = OwnershipGraph::build_from_maps(&market, &pops20, &firms);
        assert_eq!(crate::game::partnership::effective_stake_via_majority_owners(&g20, 1, 2), 0.0);

        // Pop 1 now holds 25% of A (controlling) and 30% of B.
        let mut pops2 = pops.clone();
        pops2.get_mut(&1).unwrap().property.get_mut(&share_id(1)).unwrap().quantity = 2.5;
        pops2.get_mut(&2).unwrap().property.get_mut(&share_id(1)).unwrap().quantity = 7.5;
        let g2 = OwnershipGraph::build_from_maps(&market, &pops2, &firms);
        assert!((crate::game::partnership::effective_stake_via_majority_owners(&g2, 1, 2) - 0.30).abs() < 1e-9,
            "controlling owner (25% of A) adds its B shares to A's stake");

        // A stricter configured threshold (0.50) makes the 25% owner a non-counting minority again.
        crate::game::partnership::set_owner_lookthrough_threshold(0.50);
        assert_eq!(crate::game::partnership::effective_stake_via_majority_owners(&g2, 1, 2), 0.0);
        crate::game::partnership::set_owner_lookthrough_threshold(0.20);
    }

    #[test]
    fn decentralizing_firms_reject_trusts_but_may_tolerate_associations() {
        // Members hold 30% each of the hub: enough stake for a Trust (>= 0.20).
        // Moderately decentralizing members (-0.2): no Trust, but an Association is tolerated.
        let (factuals, market, pops, mut firms) = group_world(&[21, 22, 23], 3.0, 0.5, -0.2);
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Association);

        // Strongly decentralizing members (-0.5, below the -0.35 floor): nothing forms.
        let (factuals, market, pops, mut firms) = group_world(&[21, 22, 23], 3.0, 0.5, -0.5);
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Standard);

        // Decentralizing hub (-0.1) never forms a Trust or Association.
        let (factuals, market, pops, mut firms) = group_world(&[21, 22, 23], 3.0, -0.1, 0.5);
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Standard);

        // Centralizing hub (0.1) below the Trust threshold (0.20) forms only an Association.
        let (factuals, market, pops, mut firms) = group_world(&[21, 22, 23], 3.0, 0.1, 0.5);
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Association);

        // Centralizing hub and members with high mutual stake form a Trust.
        let (factuals, market, pops, mut firms) = group_world(&[21, 22, 23], 3.0, 0.5, 0.5);
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Trust);
    }

    #[test]
    fn two_member_same_industry_group_does_not_form_association_or_trust() {
        // Hub + 2 linked firms = 2 members besides the hub: stays out of Association/Trust.
        let (factuals, market, pops, mut firms) = group_world(&[21, 22], 3.0, 0.5, 0.5);
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Standard);
        assert_eq!(firms[&21].structure, FirmStructure::Standard);

        // Hub + 3 linked firms qualifies.
        let (factuals, market, pops, mut firms) = group_world(&[21, 22, 23], 3.0, 0.5, 0.5);
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Trust);
    }

    #[test]
    fn one_way_owner_holding_does_not_make_an_association_hub() {
        let (factuals, mut market) = base_world();
        // Firm A and firms B, C, D all in smithing.
        let mut firms: HashMap<usize, Firm> = HashMap::default();
        for id in [1usize, 2, 3, 4] {
            let mut f = Firm::new(id, format!("F{}", id));
            f.shares_outstanding = 10.0;
            f.personality.centralization = 0.5;
            f.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            firms.insert(id, f);
            market.firms.insert(id);
        }
        // Pop A owns 100% of firm A and 15% of B, C, D; B/C/D own 0% of A.
        let mut pa = Pop::new(1);
        pa.property.insert(share_id(1), PopPRow::new(10.0));
        for id in [2usize, 3, 4] {
            pa.property.insert(share_id(id), PopPRow::new(1.5));
        }
        // Each of B, C, D has its own separate owners for the remaining 85%, so
        // they share no majority owner with each other.
        let mut pops: HashMap<usize, Pop> = [(1, pa)].into_iter().collect();
        for (k, id) in [2usize, 3, 4].into_iter().enumerate() {
            for j in 0..2usize {
                let pid = 10 + k * 2 + j;
                let mut o = Pop::new(pid);
                o.property.insert(share_id(id), PopPRow::new(4.25));
                pops.insert(pid, o);
            }
        }
        market.pops.extend(pops.keys().copied());
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        assert!(crate::game::partnership::effective_stake_via_majority_owners(&market.ownership_graph, 1, 2) > 0.1);
        assert_eq!(mutual_ownership(&market.ownership_graph, 1, 2), 0.0, "one-way holding is not mutual");
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        for id in [1usize, 2, 3, 4] {
            assert_eq!(firms[&id].structure, FirmStructure::Standard, "firm {} must not become a group", id);
            assert!(!firms[&id].is_membership_restricted());
        }
        let mut fm = firms.clone();
        let mut mk = market.clone();
        let mut pp = pops.clone();
        let mut ff = factuals.clone();
        let founded = run_association_cofounding(10, &mut ff, &mut mk, &mut pp, &mut fm);
        assert!(founded.is_empty(), "one-way holdings must not co-found an Association");
    }

    #[test]
    fn two_way_mutual_cluster_co_founds_restricted_association_conserving_coin() {
        let (mut factuals, mut market) = base_world();
        let mut firms: HashMap<usize, Firm> = HashMap::default();
        for id in [1usize, 2, 3] {
            let mut f = Firm::new(id, format!("F{}", id));
            f.shares_outstanding = 10.0;
            f.personality.centralization = 0.5;
            f.receive_good(1, 200.0);
            f.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            firms.insert(id, f);
            market.firms.insert(id);
        }
        // Each firm holds 10% of each other firm: two-way mutual stakes + positive rapport.
        for a in [1usize, 2, 3] {
            for b in [1usize, 2, 3] {
                if a != b {
                    firms.get_mut(&a).unwrap().property.insert(share_id(b), FirmPRow::new().with_quantity(1.0));
                    market.relations.add_mutual_relation(Actor::Firm(a), Actor::Firm(b), 0.50);
                }
            }
        }
        // Widely held firms: each pop owns 20% (<= 0.20), so look-through adds nothing.
        let mut pops: HashMap<usize, Pop> = HashMap::default();
        for (k, id) in [1usize, 2, 3].into_iter().enumerate() {
            for j in 0..5usize {
                let pid = 10 + k * 5 + j;
                let mut o = Pop::new(pid);
                o.property.insert(share_id(id), PopPRow::new(2.0));
                pops.insert(pid, o);
            }
        }
        market.pops.extend(pops.keys().copied());
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);

        // Organic classification no longer turns one of the members into the hub.
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        for id in [1usize, 2, 3] {
            assert_ne!(firms[&id].structure, FirmStructure::Association);
        }

        let coin_before: f64 = pops.values().map(|p| p.holding(1)).sum::<f64>()
            + firms.values().map(|f| f.holding(1)).sum::<f64>();
        let founded = run_association_cofounding(10, &mut factuals, &mut market, &mut pops, &mut firms);
        assert_eq!(founded.len(), 1, "cluster co-founds one Association");
        let gid = founded[0];
        let g = &firms[&gid];
        assert_eq!(g.structure, FirmStructure::Association);
        assert!(g.is_membership_restricted());
        let sg = share_id(gid);
        for id in [1usize, 2, 3] {
            assert_eq!(firms[&id].holding(sg), 1.0, "founder {} holds one restricted share", id);
            assert_eq!(firms[&id].holding(1), 194.0, "founder {} paid 3% of its 200 purse", id);
        }
        assert_eq!(g.holding(1), 18.0);
        let coin_after: f64 = pops.values().map(|p| p.holding(1)).sum::<f64>()
            + firms.values().map(|f| f.holding(1)).sum::<f64>();
        assert!((coin_before - coin_after).abs() < 1e-9, "co-founding conserves coin");

        // Cooldown / per-industry limit: no second Association right away.
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        let again = run_association_cofounding(11, &mut factuals, &mut market, &mut pops, &mut firms);
        assert!(again.is_empty());

        // The dedicated Association keeps its structure on later classification days.
        classify_mutual_structures(&factuals, &market, &pops, &mut firms);
        assert_eq!(firms[&gid].structure, FirmStructure::Association);
    }

    #[test]
    fn partnership_merge_caps_survivor_restricted_shares_and_redeems_excess() {
        let (_factuals, mut market) = base_world();
        let mut group = Firm::new(10, "Assoc".into());
        group.structure = FirmStructure::Association;
        group.max_shares_per_member = 1.0;
        group.shares_outstanding = 3.0;
        let sg = share_id(10);
        let mut a = Firm::new(1, "PartnerA".into());
        a.shares_outstanding = 10.0;
        a.receive_good(1, 100.0);
        a.property.insert(sg, FirmPRow::new().with_quantity(1.0));
        let mut b = Firm::new(2, "PartnerB".into());
        b.shares_outstanding = 10.0;
        b.receive_good(1, 100.0);
        b.property.insert(sg, FirmPRow::new().with_quantity(1.0));
        group.property.insert(sg, FirmPRow::new().with_quantity(1.0));
        let mut pops: HashMap<usize, Pop> = HashMap::default();
        let coin_before = a.holding(1) + b.holding(1) + group.holding(1);
        let mut firms: HashMap<usize, Firm> = [(1, a), (2, b), (10, group)].into_iter().collect();
        market.firms.extend([1, 2, 10]);
        assert!(merge_partnership(1, 2, &market, &mut pops, &mut firms));
        assert_eq!(firms[&1].holding(sg), 1.0, "survivor capped at max_shares_per_member");
        assert_eq!(firms[&10].holding(sg), 2.0, "excess share redeemed to group treasury");
        assert_eq!(firms[&10].shares_outstanding, 2.0);
        let coin_after = firms.values().map(|f| f.holding(1)).sum::<f64>();
        assert!((coin_before - coin_after).abs() < 1e-9);
    }

    fn coop_with_workers(holders: &[(usize, f64)], extra_workers: &[usize]) -> (Factuals, Market, HashMap<usize, Pop>, HashMap<usize, Firm>) {
        let (factuals, mut market) = base_world();
        let mut coop = Firm::new(1, "Coop".into());
        coop.structure = FirmStructure::Cooperative;
        coop.max_shares_per_member = 1.0;
        coop.add_production_line(ProductionLine { process: 102, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        let mut pops: HashMap<usize, Pop> = HashMap::default();
        let mut out = 0.0;
        for &(pid, sh) in holders {
            let mut p = worker_pop(pid, 0.0);
            p.property.insert(share_id(1), PopPRow::new(sh));
            pops.insert(pid, p);
            out += sh;
        }
        for &pid in extra_workers {
            pops.insert(pid, worker_pop(pid, 0.0));
        }
        coop.shares_outstanding = out;
        let firms: HashMap<usize, Firm> = [(1, coop)].into_iter().collect();
        market.firms.insert(1);
        market.pops.extend(pops.keys().copied());
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        (factuals, market, pops, firms)
    }

    #[test]
    fn cooperative_recheck_admits_worker_or_reverts_to_standard() {
        // Two worker pops hold the coop; a third eligible worker pop is available.
        let (mut factuals, market, mut pops, mut firms) = coop_with_workers(&[(1, 1.0), (2, 1.0)], &[3]);
        recheck_mutual_structures(&mut factuals, &market, &mut pops, &mut firms);
        assert_eq!(firms[&1].structure, FirmStructure::Cooperative, "admitted worker restores compliance");
        assert_eq!(pops[&3].holding(share_id(1)), 1.0);
        assert!(firms[&1].is_membership_restricted());

        // Two worker pops and no eligible worker pop: revert to Standard, unrestricted.
        let (mut factuals, market, mut pops, mut firms) = coop_with_workers(&[(1, 1.0), (2, 1.0)], &[]);
        recheck_mutual_structures(&mut factuals, &market, &mut pops, &mut firms);
        assert_eq!(firms[&1].structure, FirmStructure::Standard);
        assert!(!firms[&1].is_membership_restricted(), "shares_restricted == false");
    }

    fn dedicated_group(structure: FirmStructure, members: &[usize], member_c: f64) -> (Factuals, Market, HashMap<usize, Pop>, HashMap<usize, Firm>) {
        let (factuals, mut market) = base_world();
        let mut g = Firm::new(20, "Group".into());
        g.structure = structure;
        g.max_shares_per_member = 1.0;
        g.personality.centralization = 0.5;
        g.econ_modules.push(EconomicModule::new_domestic_merchant());
        let mut firms: HashMap<usize, Firm> = [(20, g)].into_iter().collect();
        market.firms.insert(20);
        for &mid in members {
            let mut m = Firm::new(mid, format!("M{}", mid));
            m.personality.centralization = member_c;
            m.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            m.property.insert(share_id(20), FirmPRow::new().with_quantity(1.0));
            firms.insert(mid, m);
            market.firms.insert(mid);
        }
        firms.get_mut(&20).unwrap().shares_outstanding = members.len() as f64;
        let pops: HashMap<usize, Pop> = HashMap::default();
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        (factuals, market, pops, firms)
    }

    #[test]
    fn trust_steps_down_to_association_and_lonely_association_reverts() {
        // Trust with 3 members whose centralization (0.0) is below the Trust bar but
        // still tolerates an Association: step down to Association.
        let (mut factuals, market, mut pops, mut firms) = dedicated_group(FirmStructure::Trust, &[21, 22, 23], 0.0);
        recheck_mutual_structures(&mut factuals, &market, &mut pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Association);
        assert!(firms[&20].is_membership_restricted());

        // Healthy co-founded Association with 3 willing members stays.
        let (mut factuals, market, mut pops, mut firms) = dedicated_group(FirmStructure::Association, &[21, 22, 23], 0.3);
        recheck_mutual_structures(&mut factuals, &market, &mut pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Association);

        // Association down to 1 member firm holding everything, no replacement: Standard.
        let (mut factuals, market, mut pops, mut firms) = dedicated_group(FirmStructure::Association, &[21], 0.3);
        firms.get_mut(&21).unwrap().property.get_mut(&share_id(20)).unwrap().quantity = 3.0;
        recheck_mutual_structures(&mut factuals, &market, &mut pops, &mut firms);
        assert_eq!(firms[&20].structure, FirmStructure::Standard);
        assert!(!firms[&20].is_membership_restricted(), "shares_restricted == false");
    }

    #[test]
    fn cofounding_contribution_scales_with_founder_purse() {
        let run = |purse: f64| -> (f64, f64) {
            let (mut factuals, mut market) = base_world();
            let mut firms: HashMap<usize, Firm> = HashMap::default();
            for id in [1usize, 2, 3] {
                let mut f = Firm::new(id, format!("F{}", id));
                f.shares_outstanding = 10.0;
                f.personality.centralization = 0.5;
                f.receive_good(1, purse);
                f.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
                firms.insert(id, f);
                market.firms.insert(id);
            }
            for a in [1usize, 2, 3] {
                for b in [1usize, 2, 3] {
                    if a != b {
                        firms.get_mut(&a).unwrap().property.insert(share_id(b), FirmPRow::new().with_quantity(1.0));
                        market.relations.add_mutual_relation(Actor::Firm(a), Actor::Firm(b), 0.50);
                    }
                }
            }
            let mut pops: HashMap<usize, Pop> = HashMap::default();
            for (k, id) in [1usize, 2, 3].into_iter().enumerate() {
                for j in 0..2usize {
                    let pid = 10 + k * 2 + j;
                    let mut o = Pop::new(pid);
                    o.property.insert(share_id(id), PopPRow::new(4.0));
                    pops.insert(pid, o);
                }
            }
            market.pops.extend(pops.keys().copied());
            market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
            let before: f64 = firms.values().map(|f| f.holding(1)).sum();
            let founded = run_association_cofounding(10, &mut factuals, &mut market, &mut pops, &mut firms);
            assert_eq!(founded.len(), 1);
            let after: f64 = firms.values().map(|f| f.holding(1)).sum();
            assert!((before - after).abs() < 1e-9, "co-founding conserves coin");
            (purse - firms[&1].holding(1), firms[&founded[0]].holding(1))
        };
        let (paid_small, pooled_small) = run(200.0);
        let (paid_big, pooled_big) = run(1000.0);
        assert!((paid_small - 6.0).abs() < 1e-9, "3% of 200 = 6, got {paid_small}");
        assert!((paid_big - 30.0).abs() < 1e-9, "3% of 1000 = 30, got {paid_big}");
        assert!((pooled_small - 18.0).abs() < 1e-9 && (pooled_big - 90.0).abs() < 1e-9);
    }

    #[test]
    fn group_dues_and_conditional_support_helps_viable_and_refuses_zombie() {
        let (mut factuals, mut market) = base_world();
        let mut group = Firm::new(10, "Assoc".into());
        group.structure = FirmStructure::Association;
        group.receive_good(1, 200.0);

        let mut profitable = Firm::new(11, "Profitable".into());
        profitable.receive_good(1, 200.0);
        profitable.margins = vec![0.25];
        profitable.budget.sold_value = 100.0;
        profitable.budget.input_cost = 40.0;
        let _ = admit_member_firm(&mut factuals, &mut group, &mut profitable, 1.0, 0.0, None);

        let mut viable_squeezed = Firm::new(12, "ViableSqueezed".into());
        viable_squeezed.receive_good(1, 1.0);
        viable_squeezed.margins = vec![0.10];
        viable_squeezed.costs = vec![10.0];
        viable_squeezed.starve_days = 1;
        let _ = admit_member_firm(&mut factuals, &mut group, &mut viable_squeezed, 1.0, 0.0, None);

        let mut zombie = Firm::new(13, "Zombie".into());
        zombie.receive_good(1, 1.0);
        zombie.margins = vec![-0.40];
        zombie.costs = vec![10.0];
        zombie.starve_days = 2;
        zombie.add_production_line(ProductionLine { process: 103, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        let _ = admit_member_firm(&mut factuals, &mut group, &mut zombie, 1.0, 0.0, None);

        let mut firms: HashMap<usize, Firm> = [(10, group), (11, profitable), (12, viable_squeezed), (13, zombie)].into_iter().collect();
        market.firms.extend([10, 11, 12, 13]);
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &HashMap::default(), &firms);

        let coin_before: f64 = firms.values().map(|f| f.holding(1)).sum();
        let fin = run_group_dues_and_support(&factuals, &market, &mut firms);
        let coin_after: f64 = firms.values().map(|f| f.holding(1)).sum();

        assert!((coin_before - coin_after).abs() < 1e-9, "dues & support must conserve coin");
        assert_eq!(fin.dues_payments, 1);
        assert!(fin.dues_coin > 0.0);
        assert_eq!(fin.support_payments, 1);
        assert!(firms[&12].holding(1) > 1.0, "viable squeezed member receives support");
        assert_eq!(firms[&12].starve_days, 0);
        assert!(firms[&12].support_cooldown > 0);
        assert_eq!(firms[&13].holding(1), 1.0, "structurally losing zombie must be refused support");
    }

    #[test]
    fn membership_first_dibs_works_below_twenty_percent_stake_and_price_drift_scales_by_structure() {
        let (mut factuals, mut market) = base_world();
        factuals.config.deal.enabled = true;

        // Group firm 10 (Association) & Group firm 20 (Trust), with small-stake decentralized member.
        let mut assoc = Firm::new(10, "Assoc".into());
        assoc.structure = FirmStructure::Association;
        assoc.deal.ask_abs.insert(4, 20.0);
        assoc.deal.bid_abs.insert(3, 8.0);
        assoc.receive_good(3, 5.0);

        let mut member_a = Firm::new(11, "MemA".into());
        member_a.personality.centralization = -1.0; // decentralized
        member_a.receive_good(1, 100.0);
        member_a.deal.ask_abs.insert(4, 10.0);
        member_a.deal.bid_abs.insert(3, 4.0);
        member_a.add_production_line(ProductionLine { process: 103, target: Some(2.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        // Give member_a only 1 of 10 shares (10% < 20% control floor!)
        member_a.property.insert(share_id(10), FirmPRow::new().with_quantity(1.0));
        let mut pop_other = Pop::new(1);
        pop_other.property.insert(share_id(10), PopPRow::new(9.0));

        let mut trust = Firm::new(20, "Trust".into());
        trust.structure = FirmStructure::Trust;
        trust.deal.ask_abs.insert(4, 20.0);
        trust.deal.bid_abs.insert(3, 8.0);

        let mut member_t = Firm::new(21, "MemT".into());
        member_t.deal.ask_abs.insert(4, 10.0);
        member_t.deal.bid_abs.insert(3, 4.0);
        member_t.property.insert(share_id(20), FirmPRow::new().with_quantity(1.0));

        let mut firms_vec = vec![assoc, member_a, trust, member_t];
        market.firms.extend([10, 11, 20, 21]);
        market.ownership_graph = OwnershipGraph::build_from_slices(&market, &[pop_other], &firms_vec);

        // 1. Membership-keyed first-dibs moves iron (good 3) from assoc -> member_a despite 10% stake & centralization = -1.
        let ties = group_first_dibs_ties(&market, &factuals, &firms_vec);
        assert!(ties.contains(&(10, 11)));
        let mut offers = vec![SellOffer { seller: Actor::Firm(10), good: 3, amount: 5.0 }];
        let it = run_off_market_supply_with_ties(&market, &factuals, &mut firms_vec, &mut offers, &Default::default(), &ties);
        assert_eq!(it.first_dibs_trades, 1);
        assert_eq!(firms_vec[1].holding(3), 2.0);

        // 2. Group price drift pressure moves Trust member further toward group price than Association member.
        let nudges = run_group_price_coordination(&market, &factuals, &mut firms_vec);
        assert!(nudges >= 4);
        let assoc_ask = firms_vec[1].deal.ask_abs[&4];
        let trust_ask = firms_vec[3].deal.ask_abs[&4];
        assert!(assoc_ask > 10.0 && assoc_ask < trust_ask && trust_ask < 20.0);
        let assoc_bid = firms_vec[1].deal.bid_abs[&3];
        let trust_bid = firms_vec[3].deal.bid_abs[&3];
        assert!(assoc_bid > 4.0 && assoc_bid < trust_bid && trust_bid < 8.0);
    }

    #[test]
    fn recheck_uses_live_held_shares_when_shares_outstanding_drifted() {
        // Firm 47 shape: shares_outstanding says 2, but holders really hold 7 units.
        // Workers hold 2 of 7 live units (29%), so the Cooperative does not qualify,
        // even though 2 / shares_outstanding(2) = 100% would look compliant.
        let (mut factuals, market, mut pops, mut firms) = coop_with_workers(&[(1, 1.0), (2, 1.0)], &[]);
        for pid in [4usize, 5, 6, 7, 8] {
            let mut p = Pop::new(pid);
            p.property.insert(share_id(1), PopPRow::new(1.0));
            pops.insert(pid, p);
        }
        firms.get_mut(&1).unwrap().shares_outstanding = 2.0;
        recheck_mutual_structures(&mut factuals, &market, &mut pops, &mut firms);
        assert_eq!(firms[&1].structure, FirmStructure::Standard,
            "live held units (2 of 7) decide, not the stale shares_outstanding");
        assert!(!firms[&1].is_membership_restricted());
        assert!((firms[&1].shares_outstanding - 7.0).abs() < 1e-9, "shares_outstanding re-synced to live holders");

        // Same drift on a Guild: 2 craft pops of 7 live units.
        let (mut factuals, market, mut pops, mut firms) = coop_with_workers(&[(1, 1.0), (2, 1.0)], &[]);
        firms.get_mut(&1).unwrap().structure = FirmStructure::Guild;
        for pid in [1usize, 2] {
            pops.get_mut(&pid).unwrap().job.lines[0] = JobLine::new(101, Some(1.0), vec![]); // craft_tools
        }
        for pid in [4usize, 5, 6, 7, 8] {
            let mut p = Pop::new(pid);
            p.property.insert(share_id(1), PopPRow::new(1.0));
            pops.insert(pid, p);
        }
        firms.get_mut(&1).unwrap().shares_outstanding = 2.0;
        recheck_mutual_structures(&mut factuals, &market, &mut pops, &mut firms);
        assert_ne!(firms[&1].structure, FirmStructure::Guild,
            "Guild with 2 of 7 live units is not kept by a stale shares_outstanding");
    }

    /// Two firms, each split between pop `1`/`2` style owners; returns refreshed structures.
    fn partnership_world(cross: f64, owner_a_of_a: f64) -> (Factuals, Market, HashMap<usize, Firm>) {
        let (factuals, mut market) = base_world();
        // Firm 1: pop 1 holds `owner_a_of_a`, pop 3 the rest.
        // Firm 2: pop 2 holds the same `owner_a_of_a` share, pop 4 the rest.
        // Cross stakes: pop 1 holds `cross` of firm 2, pop 2 holds `cross` of firm 1.
        let mut pops: HashMap<usize, Pop> = HashMap::default();
        let mut p1 = Pop::new(1);
        p1.property.insert(share_id(1), PopPRow::new(owner_a_of_a));
        p1.property.insert(share_id(2), PopPRow::new(cross));
        let mut p3 = Pop::new(3);
        p3.property.insert(share_id(1), PopPRow::new(10.0 - owner_a_of_a - cross));
        let mut p2 = Pop::new(2);
        p2.property.insert(share_id(2), PopPRow::new(owner_a_of_a));
        p2.property.insert(share_id(1), PopPRow::new(cross));
        let mut p4 = Pop::new(4);
        p4.property.insert(share_id(2), PopPRow::new(10.0 - owner_a_of_a - cross));
        for p in [p1, p2, p3, p4] {
            pops.insert(p.id, p);
        }
        let mut f1 = Firm::new(1, "A".into());
        f1.shares_outstanding = 10.0;
        let mut f2 = Firm::new(2, "B".into());
        f2.shares_outstanding = 10.0;
        let firms: HashMap<usize, Firm> = [(1, f1), (2, f2)].into_iter().collect();
        market.firms.extend([1, 2]);
        market.pops.extend(pops.keys().copied());
        market.relations.add_mutual_relation(Actor::Firm(1), Actor::Firm(2), 0.50);
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        (factuals, market, firms)
    }

    #[test]
    fn partnership_needs_forty_percent_mutual_stake() {
        let (factuals, _, _) = partnership_world(0.0, 0.0);
        assert!((factuals.config.firm.mutual.partnership_min_mutual_stake - 0.40).abs() < 1e-12);

        // Direct cross-holding of 3.5/10 = 35% each way: below 0.40, no Partnership.
        let (factuals, mut market, mut firms) = partnership_world(3.5, 6.5);
        assert!((crate::game::partnership::partnership_mutual_ownership(&market.ownership_graph, 1, 2, 0.50) - 0.35).abs() < 1e-9);
        let pairs = refresh_partnerships(&factuals, &mut market, &mut firms);
        assert!(pairs.is_empty(), "35% mutual stake must not form a Partnership");
        assert_eq!(firms[&1].structure, FirmStructure::Standard);
        assert_eq!(firms[&2].structure, FirmStructure::Standard);

        // Direct cross-holding of 4/10 = 40% each way: Partnership forms.
        let (factuals, mut market, mut firms) = partnership_world(4.0, 6.0);
        assert!((crate::game::partnership::partnership_mutual_ownership(&market.ownership_graph, 1, 2, 0.50) - 0.40).abs() < 1e-9);
        let pairs = refresh_partnerships(&factuals, &mut market, &mut firms);
        assert!(pairs.contains(&(1, 2)), "40% mutual stake forms a Partnership");
        assert_eq!(firms[&1].structure, FirmStructure::Partnership);
        assert_eq!(firms[&2].structure, FirmStructure::Partnership);
    }

    #[test]
    fn partnership_look_through_needs_majority_owner() {
        let (factuals, _, _) = partnership_world(0.0, 0.0);
        assert!((factuals.config.firm.mutual.partnership_owner_lookthrough_min_stake - 0.50).abs() < 1e-12);
        assert!((factuals.config.firm.mutual.owner_lookthrough_min_stake - 0.20).abs() < 1e-12);

        // shared: each of pop 1 and pop 2 holds `shared` of A and of B; pop 3 / pop 4 hold the rest.
        let build = |shared: f64| {
            let (_f, mut market) = base_world();
            let mut p1 = Pop::new(1);
            p1.property.insert(share_id(1), PopPRow::new(shared));
            p1.property.insert(share_id(2), PopPRow::new(shared));
            let mut p2 = Pop::new(2);
            p2.property.insert(share_id(1), PopPRow::new(shared));
            p2.property.insert(share_id(2), PopPRow::new(shared));
            let mut p3 = Pop::new(3);
            p3.property.insert(share_id(1), PopPRow::new(10.0 - 2.0 * shared));
            let mut p4 = Pop::new(4);
            p4.property.insert(share_id(2), PopPRow::new(10.0 - 2.0 * shared));
            let pops: HashMap<usize, Pop> = [(1, p1), (2, p2), (3, p3), (4, p4)].into_iter().collect();
            let mut f1 = Firm::new(1, "A".into());
            f1.shares_outstanding = 10.0;
            let mut f2 = Firm::new(2, "B".into());
            f2.shares_outstanding = 10.0;
            let firms: HashMap<usize, Firm> = [(1, f1), (2, f2)].into_iter().collect();
            market.firms.extend([1, 2]);
            market.pops.extend(pops.keys().copied());
            market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
            (market, firms)
        };

        // 30% shared owners: count at the Association/Trust threshold (> 0.20), not for Partnerships.
        let (factuals, _, _) = partnership_world(0.0, 0.0);
        let (mut mk, mut firms) = build(3.0);
        crate::game::partnership::set_owner_lookthrough_threshold(0.20);
        assert!((mutual_ownership(&mk.ownership_graph, 1, 2) - 0.60).abs() < 1e-9, "30% owners count at the 0.20 threshold");
        assert_eq!(crate::game::partnership::partnership_mutual_ownership(&mk.ownership_graph, 1, 2, 0.50), 0.0,
            "30% shared owners must not count toward Partnership look-through");
        let pairs = refresh_partnerships(&factuals, &mut mk, &mut firms);
        assert!(pairs.is_empty(), "30% shared owners do not form a Partnership");
        assert_eq!(firms[&1].structure, FirmStructure::Standard);
        assert_eq!(firms[&2].structure, FirmStructure::Standard);
    }

    #[test]
    fn partnership_look_through_counts_majority_owner() {
        // Pop 1 is majority owner of A (60%) and of B (60%); the rest is widely held.
        let (factuals, mut market) = base_world();
        let mut p1 = Pop::new(1);
        p1.property.insert(share_id(1), PopPRow::new(6.0));
        p1.property.insert(share_id(2), PopPRow::new(6.0));
        let mut p3 = Pop::new(3);
        p3.property.insert(share_id(1), PopPRow::new(4.0));
        let mut p4 = Pop::new(4);
        p4.property.insert(share_id(2), PopPRow::new(4.0));
        let pops: HashMap<usize, Pop> = [(1, p1), (3, p3), (4, p4)].into_iter().collect();
        let mut f1 = Firm::new(1, "A".into());
        f1.shares_outstanding = 10.0;
        let mut f2 = Firm::new(2, "B".into());
        f2.shares_outstanding = 10.0;
        let mut firms: HashMap<usize, Firm> = [(1, f1), (2, f2)].into_iter().collect();
        market.firms.extend([1, 2]);
        market.pops.extend(pops.keys().copied());
        market.relations.add_mutual_relation(Actor::Firm(1), Actor::Firm(2), 0.50);
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &pops, &firms);
        assert!((crate::game::partnership::partnership_mutual_ownership(&market.ownership_graph, 1, 2, 0.50) - 0.60).abs() < 1e-9,
            "60% majority owner counts toward Partnership look-through");
        let pairs = refresh_partnerships(&factuals, &mut market, &mut firms);
        assert!(pairs.contains(&(1, 2)), "majority-owner look-through forms a Partnership");
        assert_eq!(firms[&1].structure, FirmStructure::Partnership);
        assert_eq!(firms[&2].structure, FirmStructure::Partnership);
    }
}
