//! Partnerships and voluntary partnership mergers.
//!
//! Two live non-group firms form a **Partnership** when they share high mutual
//! ownership — either via direct cross-shareholding or via shared owners
//! (owner look-through on `OwnershipGraph`), excluding one-sided parent/child
//! subsidiary hierarchies.
//!
//! Active partners receive reciprocal first-dibs off-market supply, mutual
//! temporary liquidity support, and may voluntarily merge via
//! `merge_partnership` when their mutual ownership is high and personalities align.

use std::collections::{BTreeMap, BTreeSet};
use crate::game::util::{HashMap, HashSet};

use crate::game::actor::Actor;
use crate::game::econ_module::{is_exempt, EconomicModule};
use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, ProductionLine};
use crate::game::firm_structure::FirmStructure;
use crate::game::market::Market;
use crate::game::ownership_graph::OwnershipGraph;
use crate::game::pop::Pop;
use crate::game::share::{blended, share_id, value_share};

thread_local! {
    static OWNER_LOOKTHROUGH_MIN_STAKE: std::cell::Cell<f64> = const { std::cell::Cell::new(0.20) };
}

/// Sets the owner look-through threshold (`MutualConfig::owner_lookthrough_min_stake`)
/// used by the mutual-ownership helpers on this thread. The daily mutual passes
/// call this with the configured value before they run.
pub fn set_owner_lookthrough_threshold(t: f64) {
    OWNER_LOOKTHROUGH_MIN_STAKE.with(|c| c.set(t.clamp(0.0, 1.0)));
}

/// Current owner look-through threshold on this thread (default 0.20).
pub fn owner_lookthrough_threshold() -> f64 {
    OWNER_LOOKTHROUGH_MIN_STAKE.with(|c| c.get())
}

/// Effective directional stake of firm `from` in firm `to`: `from`'s own direct
/// holding of `to`'s shares, plus the shares of `to` held by owners (pops or
/// other firms) who hold a **controlling stake (> owner_lookthrough_min_stake,
/// default 0.20) of `from`**.
///
/// A shared owner who is only a small minority holder of `from` does not carry
/// its stake in `to` over to `from`: only a controlling owner effectively speaks
/// for the firm and directly benefits from the link.
pub fn effective_stake_via_majority_owners(graph: &OwnershipGraph, from: usize, to: usize) -> f64 {
    effective_stake_with_lookthrough(graph, from, to, owner_lookthrough_threshold())
}

fn effective_stake_with_lookthrough(graph: &OwnershipGraph, from: usize, to: usize, threshold: f64) -> f64 {
    if from == to {
        return 0.0;
    }
    let mut stake = graph.stake(Actor::Firm(from), to);
    if let Some(holders) = graph.direct_holders(from) {
        let to_holders = graph.direct_holders(to);
        for (&actor, &frac) in holders {
            if actor == Actor::Firm(from) || actor == Actor::Firm(to) {
                continue;
            }
            if frac > threshold + 1e-12 {
                if let Some(&held) = to_holders.and_then(|h| h.get(&actor)) {
                    stake += held;
                }
            }
        }
    }
    stake.clamp(0.0, 1.0)
}

/// Computes the mutual ownership score in `[0, 1]` between two distinct firms
/// `a` and `b`: the smaller of the two directional effective stakes
/// ([`effective_stake_via_majority_owners`]), so both directions must be linked
/// either by direct cross-holding or through a majority owner of that side.
///
/// One-sided parent-child subsidiaries return `0.0` because the parent holds
/// shares of the child while the child holds none of the parent and they do
/// not share direct owners.
pub fn mutual_ownership(graph: &OwnershipGraph, a: usize, b: usize) -> f64 {
    if a == b {
        return 0.0;
    }
    // Exclude one-sided controlling parent-child links.
    if graph.controlling_parent_of(a) == Some(b) || graph.controlling_parent_of(b) == Some(a) {
        return 0.0;
    }
    effective_stake_via_majority_owners(graph, a, b)
        .min(effective_stake_via_majority_owners(graph, b, a))
}

/// Mutual ownership score used for Partnerships: like [`mutual_ownership`],
/// but an owner's shares of the other firm count only if that owner holds a
/// majority (> partnership_owner_lookthrough_min_stake, default 0.50) of
/// the side it speaks for. Associations and Trusts keep the looser controlling
/// threshold (owner_lookthrough_min_stake, default 0.20).
pub fn partnership_mutual_ownership(graph: &OwnershipGraph, a: usize, b: usize, lookthrough_min_stake: f64) -> f64 {
    if a == b {
        return 0.0;
    }
    if graph.controlling_parent_of(a) == Some(b) || graph.controlling_parent_of(b) == Some(a) {
        return 0.0;
    }
    effective_stake_with_lookthrough(graph, a, b, lookthrough_min_stake)
        .min(effective_stake_with_lookthrough(graph, b, a, lookthrough_min_stake))
}

/// Detects all active partnership pairs `(a, b)` with `a < b` whose
/// `mutual_ownership >= cfg.partnership_min_mutual_stake`.
///
/// Updates `Firm::structure` between `Standard` and `Partnership` for
/// participating/former partners (never overwriting `Cooperative`,
/// `Association`, `Trust`, or `Guild`).
pub fn refresh_partnerships(
    factuals: &Factuals,
    market: &mut Market,
    firms: &mut HashMap<usize, Firm>,
) -> BTreeSet<(usize, usize)> {
    let min_stake = factuals.config.firm.mutual.partnership_min_mutual_stake;
    let mut ids: Vec<usize> = market.firms.iter().copied().collect();
    ids.sort_unstable();

    let eligible: Vec<usize> = ids
        .into_iter()
        .filter(|id| {
            firms.get(id).is_some_and(|f| {
                !f.is_dead()
                    && !is_exempt(f, market)
                    && matches!(f.structure, FirmStructure::Standard | FirmStructure::Partnership)
            })
        })
        .collect();

    let mut pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut partnered_ids: BTreeSet<usize> = BTreeSet::new();
    for i in 0..eligible.len() {
        for j in (i + 1)..eligible.len() {
            let a = eligible[i];
            let b = eligible[j];
            let min_rel = factuals.config.relations.partnership_min_relation;
            if market.relations.has_mutual_relation_at_least(Actor::Firm(a), Actor::Firm(b), min_rel)
                && partnership_mutual_ownership(
                    &market.ownership_graph,
                    a,
                    b,
                    factuals.config.firm.mutual.partnership_owner_lookthrough_min_stake,
                ) + 1e-12 >= min_stake {
                pairs.insert((a, b));
                partnered_ids.insert(a);
                partnered_ids.insert(b);
            }
        }
    }

    for &id in &eligible {
        if let Some(firm) = firms.get_mut(&id) {
            if partnered_ids.contains(&id) {
                firm.structure = FirmStructure::Partnership;
            } else if firm.structure == FirmStructure::Partnership {
                firm.structure = FirmStructure::Standard;
            }
        }
    }

    market.active_partnerships = pairs.clone();
    pairs
}

/// Mutual temporary liquidity support between active partners.
///
/// When one partner has a temporary liquidity squeeze (viable average margin,
/// low cash runway or starving, cooldown == 0), a healthy partner transfers
/// bounded spare coin to keep it running. Strictly conserves coin.
pub fn run_partnership_support(
    factuals: &Factuals,
    market: &Market,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<(usize, usize, f64)> {
    let Some(coin) = market.principal() else {
        return Vec::new();
    };
    let cfg = &factuals.config.firm.mutual;
    let mut transfers = Vec::new();

    for &(a, b) in &market.active_partnerships {
        for (helper_id, needy_id) in [(a, b), (b, a)] {
            let need = {
                let (Some(helper), Some(needy)) = (firms.get(&helper_id), firms.get(&needy_id)) else {
                    continue;
                };
                if helper.is_dead() || needy.is_dead() || needy.support_cooldown > 0 {
                    continue;
                }
                // Only support viable partners experiencing a temporary squeeze.
                if needy.average_margin().is_some_and(|m| m < 0.0) {
                    continue;
                }
                let day_cost = needy.day_cost().unwrap_or(0.0);
                let cash = needy.holding(coin);
                let squeezed = needy.starve_days >= 1
                    || (day_cost > 1e-9 && cash < day_cost * cfg.support_min_runway_days);
                if !squeezed {
                    continue;
                }
                let keep = helper.reserve_target
                    + helper.line_fund
                    + helper.plan.fund
                    + helper.econ_reserve_need(market, factuals);
                let spare = (helper.holding(coin) - keep).max(0.0);
                let max_give = spare * cfg.support_max_cash_share;
                let want = (day_cost * (cfg.support_min_runway_days + 1.0) - cash)
                    .max(day_cost);
                want.min(max_give)
            };
            if need <= 1e-9 {
                continue;
            }
            let mut helper = firms.remove(&helper_id).unwrap();
            let mut needy = firms.remove(&needy_id).unwrap();
            let moved = helper.release_good(coin, need);
            if moved > 0.0 {
                needy.receive_good(coin, moved);
                needy.starve_days = 0;
                needy.support_cooldown = cfg.support_cooldown_days;
                transfers.push((helper_id, needy_id, moved));
            }
            firms.insert(helper_id, helper);
            firms.insert(needy_id, needy);
        }
    }
    transfers
}

/// Whether `firm_id` has an active bank with open loans/deposits or holds open
/// deposits/loans at any live bank (guards against losing bank state during merge).
fn is_bank_busy(firm_id: usize, firms: &HashMap<usize, Firm>) -> bool {
    // Own bank books move with the module. Accounts this firm holds at
    // another bank are keyed by firm id, so those still block a merge.
    let actor = Actor::Firm(firm_id);
    firms.values().any(|f| {
        !f.is_dead()
            && f.bank().is_some_and(|b| {
                b.deposits.get(&actor).copied().unwrap_or(0.0) > 1e-9
                    || b.loans.iter().any(|l| l.borrower == actor && l.principal > 1e-9)
            })
    })
}

/// Voluntary partnership merger: absorbs `absorbed_id` into `survivor_id`.
///
/// - Refuses if `absorbed_id` is bank-busy (active bank loans/deposits or open
///   obligations at another bank).
/// - Moves non-duplicate production lines, per-process books, and non-duplicate
///   `econ_modules` from `absorbed` into `survivor`.
/// - Cancels cross-held shares properly: any shares of `survivor` held by
///   `absorbed` move to `survivor`'s treasury and decrement
///   `survivor.shares_outstanding`; any shares of `absorbed` held by `survivor`
///   are zeroed.
/// - Compensates `absorbed`'s remaining external shareholders (pops and other live
///   firms) proportionally with newly issued shares of `survivor` (from treasury
///   first, minting if needed, updating `survivor.shares_outstanding`).
/// - Transfers all coin, non-self goods, and `pending_tax` strictly conserving
///   all coin and goods, then marks `absorbed.dead = true`.
pub fn merge_partnership(
    survivor_id: usize,
    absorbed_id: usize,
    market: &Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) -> bool {
    if survivor_id == absorbed_id
        || !firms.contains_key(&survivor_id)
        || !firms.contains_key(&absorbed_id)
        || is_bank_busy(absorbed_id, firms)
    {
        return false;
    }

    let survivor_sg = share_id(survivor_id);
    let absorbed_sg = share_id(absorbed_id);

    // Measure relative value before emptying absorbed so we can issue fair shares
    // to absorbed's external holders.
    let surv_val = {
        let s = &firms[&survivor_id];
        blended(&value_share(s, market, survivor_sg)).max(1.0) * s.shares_outstanding.max(1.0)
    };
    let abs_val = {
        let a = &firms[&absorbed_id];
        blended(&value_share(a, market, absorbed_sg)).max(1.0) * a.shares_outstanding.max(1.0)
    };

    // Collect absorbed's external share holders (pops and other live firms, excluding survivor & absorbed).
    let mut ext_holders: BTreeMap<Actor, f64> = BTreeMap::new();
    for (&pid, pop) in pops.iter() {
        let q = pop.holding(absorbed_sg);
        if q > 1e-9 {
            ext_holders.insert(Actor::Pop(pid), q);
        }
    }
    for (&fid, f) in firms.iter() {
        if fid != survivor_id && fid != absorbed_id && !f.is_dead() {
            let q = f.holding(absorbed_sg);
            if q > 1e-9 {
                ext_holders.insert(Actor::Firm(fid), q);
            }
        }
    }

    let mut survivor = firms.remove(&survivor_id).unwrap();
    let mut absorbed = firms.remove(&absorbed_id).unwrap();

    // 1. Move non-duplicate production lines and per-process books.
    let existing_procs: HashSet<usize> = survivor.production_lines().map(|l| l.process).collect();
    let lines: Vec<ProductionLine> = absorbed.production_lines().cloned().collect();
    absorbed.set_production_lines(Vec::new());
    for line in lines {
        let proc_id = line.process;
        if !existing_procs.contains(&proc_id) {
            survivor.add_production_line(line);
            if let Some(book) = absorbed.line_books.remove(&proc_id) {
                survivor.line_books.insert(proc_id, book);
            }
            if let Some(age) = absorbed.line_age.remove(&proc_id) {
                survivor.line_age.insert(proc_id, age);
            }
            if let Some(idle) = absorbed.line_idle_days.remove(&proc_id) {
                survivor.line_idle_days.insert(proc_id, idle);
            }
            if let Some(loss) = absorbed.line_loss_days.remove(&proc_id) {
                survivor.line_loss_days.insert(proc_id, loss);
            }
        } else if let Some(existing) = survivor.production_lines_mut().find(|l| l.process == proc_id) {
            match (existing.target, line.target) {
                (Some(a), Some(b)) => existing.target = Some(a + b),
                (None, _) | (_, None) => existing.target = None,
            }
        }
    }

    // 2. Move non-production economic modules (DomesticMerchant, BorderMerchant, idle Bank)
    //    when survivor does not already carry one of that kind.
    let has_dom = survivor.is_domestic_merchant();
    let has_bor = survivor.border_merchant().is_some();
    let has_bank = survivor.is_bank();
    let has_checking = survivor.checking_bank().is_some();
    let old_modules = std::mem::take(&mut absorbed.econ_modules);
    for module in old_modules {
        match module {
            EconomicModule::Production(_) => {}
            EconomicModule::DomesticMerchant(_) if !has_dom => survivor.econ_modules.push(module),
            EconomicModule::BorderMerchant(_) if !has_bor => survivor.econ_modules.push(module),
            EconomicModule::Bank(_) if !has_bank => survivor.econ_modules.push(module),
            EconomicModule::Bank(bank) => {
                absorbed.econ_modules.push(EconomicModule::Bank(bank));
            }
            EconomicModule::CheckingBank(_) if !has_checking => survivor.econ_modules.push(module),
            EconomicModule::CheckingBank(cb) => {
                absorbed.econ_modules.push(EconomicModule::CheckingBank(cb));
            }
            _ => {}
        }
    }
    crate::game::econ_module::merge_bank_books(&mut absorbed, &mut survivor);

    // 3. Cancel cross-held shares properly.
    //    a) Survivor's shares held by absorbed -> return to survivor treasury & drop outstanding.
    let cross_surv = absorbed.release_good(survivor_sg, absorbed.holding(survivor_sg));
    if cross_surv > 0.0 {
        survivor.property.entry(survivor_sg).or_default().quantity += cross_surv;
        survivor.shares_outstanding = (survivor.shares_outstanding - cross_surv).max(0.0);
    }
    //    b) Absorbed's shares held by survivor -> zero them.
    let cross_abs = survivor.holding(absorbed_sg);
    if cross_abs > 0.0 {
        survivor.release_good(absorbed_sg, cross_abs);
    }

    // 4. Transfer all coin and non-self goods (strictly conserving coin & goods).
    let mut goods: Vec<usize> = absorbed.property.keys().copied().collect();
    goods.sort_unstable();
    for good in goods {
        if good == absorbed_sg || good == survivor_sg {
            continue;
        }
        let qty = absorbed.holding(good);
        if qty > 0.0 {
            let moved = absorbed.release_good(good, qty);
            if moved > 0.0 {
                survivor.receive_good(good, moved);
            }
        }
    }
    if absorbed.pending_tax > 0.0 {
        survivor.pending_tax += absorbed.pending_tax;
        absorbed.pending_tax = 0.0;
    }

    // 5. Issue proportional survivor shares to absorbed's external shareholders.
    let ext_total: f64 = ext_holders.values().sum();
    if ext_total > 1e-9 {
        let base_out = survivor.shares_outstanding.max(1.0);
        let total_new = ((base_out * (abs_val / surv_val)).round()).max(ext_holders.len() as f64);
        for (actor, units) in ext_holders {
            let share_grant = ((total_new * (units / ext_total)).round()).max(1.0);
            let treasury = survivor.property.get(&survivor_sg).map(|r| r.quantity).unwrap_or(0.0);
            let held_total = survivor.outstanding_shares() + treasury.max(0.0);
            let mint_room = (survivor.share_cap.floor() - held_total).max(0.0).floor();
            let share_grant = share_grant.min(treasury.floor() + mint_room);
            if share_grant < 1.0 {
                continue;
            }
            let from_treasury = share_grant.min(treasury).floor();
            if from_treasury > 0.0 {
                if let Some(row) = survivor.property.get_mut(&survivor_sg) {
                    row.quantity = (row.quantity - from_treasury).max(0.0);
                }
            }
            match actor {
                Actor::Pop(pid) => {
                    if let Some(pop) = pops.get_mut(&pid) {
                        pop.property.entry(survivor_sg).or_default().quantity += share_grant;
                        survivor.shares_outstanding += share_grant;
                    }
                }
                Actor::Firm(fid) => {
                    if let Some(other) = firms.get_mut(&fid) {
                        other.property.entry(survivor_sg).or_default().quantity += share_grant;
                        survivor.shares_outstanding += share_grant;
                    }
                }
                _ => {}
            }
        }
    }

    absorbed.dead = true;
    firms.insert(survivor_id, survivor);
    firms.insert(absorbed_id, absorbed);
    // Membership caps: the survivor keeps at most max_shares_per_member of any
    // membership-restricted firm; excess shares go back to that firm's treasury.
    crate::game::membership::cap_restricted_shares_after_merge(survivor_id, firms);
    true
}

/// Voluntary daily pass: active partners with very high mutual ownership,
/// sufficient age, and aligned personalities may merge into the larger/older firm.
pub fn run_partnership_mergers(
    factuals: &Factuals,
    market: &Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<(usize, usize)> {
    let cfg = &factuals.config.firm.mutual;
    let pairs: Vec<(usize, usize)> = market.active_partnerships.iter().copied().collect();
    let mut merged = Vec::new();
    let mut touched: HashSet<usize> = HashSet::default();

    for (a, b) in pairs {
        if touched.contains(&a) || touched.contains(&b) {
            continue;
        }
        if partnership_mutual_ownership(
            &market.ownership_graph,
            a,
            b,
            cfg.partnership_owner_lookthrough_min_stake,
        ) + 1e-12
            < cfg.partnership_merge_min_mutual_stake
        {
            continue;
        }
        let (Some(fa), Some(fb)) = (firms.get(&a), firms.get(&b)) else {
            continue;
        };
        if fa.is_dead()
            || fb.is_dead()
            || fa.age < cfg.partnership_merge_min_days
            || fb.age < cfg.partnership_merge_min_days
        {
            continue;
        }
        // Personalities must reasonably align for a voluntary merger.
        if (fa.personality.centralization - fb.personality.centralization).abs() > 0.6
            || (fa.personality.aggression - fb.personality.aggression).abs() > 0.6
            || (fa.personality.cooperation - fb.personality.cooperation).abs() > 0.6
        {
            continue;
        }
        // Larger (more lines, then older, then lower id) survives.
        let a_score = (fa.production_line_count(), fa.age);
        let b_score = (fb.production_line_count(), fb.age);
        let (survivor, absorbed) = if a_score >= b_score { (a, b) } else { (b, a) };
        if merge_partnership(survivor, absorbed, market, pops, firms) {
            touched.insert(a);
            touched.insert(b);
            merged.push((survivor, absorbed));
        }
    }
    merged
}
