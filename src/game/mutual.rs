//! Associations, Trusts, Cooperatives, and Guilds: organic share-ownership
//! classification, membership-keyed off-market supply ties, dues collection,
//! conditional liquidity support, and founding/seeding helpers.
//!
//! All coin and share movements strictly conserve coin and goods and iterate in
//! deterministic ascending-id order.

use std::collections::{BTreeMap, BTreeSet, HashMap};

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
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GroupFinanceSummary {
    pub dues_payments: usize,
    pub dues_coin: f64,
    pub support_payments: usize,
    pub support_coin: f64,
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
        if !proc.is_craft() {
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

/// Mutual ownership between a hub firm and a member firm, including direct
/// stake in either direction plus direct shared-owner overlap.
pub fn hub_member_mutual_stake(graph: &OwnershipGraph, hub_id: usize, member_id: usize) -> f64 {
    if hub_id == member_id {
        return 0.0;
    }
    let m_to_h = graph.stake(Actor::Firm(member_id), hub_id);
    let h_to_m = graph.stake(Actor::Firm(hub_id), member_id);
    let direct = m_to_h.max(h_to_m);
    let mut overlap = 0.0;
    if let (Some(hh), Some(hm)) = (graph.direct_holders(hub_id), graph.direct_holders(member_id)) {
        for (&actor, &fh) in hh {
            if actor == Actor::Firm(hub_id) || actor == Actor::Firm(member_id) {
                continue;
            }
            if let Some(&fm) = hm.get(&actor) {
                overlap += fh.min(fm);
            }
        }
    }
    (direct + overlap).clamp(0.0, 1.0)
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

        // 1. Cooperative check: majority (> cooperative_min_worker_stake) owned by worker pops
        //    producing a labor good used by this firm.
        if !firm.is_group_firm() {
            let w_stake = cooperative_worker_stake(firm, &market.ownership_graph, factuals, pops);
            if w_stake > cfg.cooperative_min_worker_stake + 1e-12 {
                updates.push((id, FirmStructure::Cooperative, true));
                continue;
            }
        }

        // 2. Guild check: high ownership (>= guild_min_craft_stake) by pops crafting in the same industry.
        let c_stake = guild_craft_stake(firm, &market.ownership_graph, factuals, pops);
        if c_stake + 1e-12 >= cfg.guild_min_craft_stake {
            updates.push((id, FirmStructure::Guild, true));
            continue;
        }

        // 3. Association / Trust check: 1 hub firm with small (Association) or high (Trust)
        //    mutual ownership across >= min_members firms in the same industry.
        let hub_ind = industries.get(&id).cloned().unwrap_or_default();
        // Collect candidate member firms with mutual ownership >= association threshold.
        let mut assoc_by_ind: BTreeMap<String, usize> = BTreeMap::new();
        let mut trust_by_ind: BTreeMap<String, usize> = BTreeMap::new();
        let mut direct_assoc_count = 0usize;
        let mut direct_trust_count = 0usize;

        for (&other_id, other_ind) in &industries {
            if other_id == id {
                continue;
            }
            let m_score = hub_member_mutual_stake(&market.ownership_graph, id, other_id)
                .max(mutual_ownership(&market.ownership_graph, id, other_id));
            if m_score + 1e-12 < cfg.association_min_mutual_stake {
                continue;
            }
            if !hub_ind.is_empty() {
                if other_ind.iter().any(|t| hub_ind.contains(t)) {
                    direct_assoc_count += 1;
                    if m_score + 1e-12 >= cfg.trust_min_mutual_stake {
                        direct_trust_count += 1;
                    }
                }
            } else {
                // Pure-module hub (e.g. shared Bank/Merchant): count shared industry among members.
                for tag in other_ind {
                    *assoc_by_ind.entry(tag.clone()).or_insert(0) += 1;
                    if m_score + 1e-12 >= cfg.trust_min_mutual_stake {
                        *trust_by_ind.entry(tag.clone()).or_insert(0) += 1;
                    }
                }
            }
        }

        let max_trust = direct_trust_count.max(trust_by_ind.values().copied().max().unwrap_or(0));
        let max_assoc = direct_assoc_count.max(assoc_by_ind.values().copied().max().unwrap_or(0));

        if max_trust >= cfg.trust_min_members {
            updates.push((id, FirmStructure::Trust, true));
        } else if max_assoc >= cfg.association_min_members && firm.structure != FirmStructure::Trust {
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
            group.econ_modules.push(EconomicModule::new_domestic_merchant());
        }
        GroupModuleKind::BorderMerchant => {
            let idle = market.external.as_ref().map_or(0, |e| e.merchant_idle_days);
            group.econ_modules.push(EconomicModule::new_border_merchant(idle));
        }
        GroupModuleKind::Bank => {
            group.econ_modules.push(EconomicModule::new_bank());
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
            let (sh, paid) = admit_member_pop(
                factuals,
                &mut group,
                pop,
                1.0,
                capital_per_member,
                Some(coin),
            );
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
            let (sh, paid) = admit_member_pop(
                factuals,
                &mut coop,
                pop,
                1.0,
                capital_per_pop,
                Some(coin),
            );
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
            let (sh, paid) = admit_member_pop(
                factuals,
                &mut guild,
                pop,
                1.0,
                capital_per_member,
                Some(coin),
            );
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
                    let want = (day_cost.max(1.0) * (cfg.support_min_runway_days + 1.0) - cash)
                        .max(day_cost.max(1.0));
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
                }
                firms.insert(gid, group);
                firms.insert(mid, member);
            }
        }
    }

    summary
}
