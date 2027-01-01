//! Stock exchange listing and Share Registry lifecycle.
//!
//! A firm is listed on the stock exchange if and only if it carries a
//! [`ShareRegistry`] economic module. Building the module requires the
//! joint-stock exchange tech (`econ_module:share_registry`), moves the
//! owner's retained stake at no cost, splits every holder's shares by 10 if
//! not yet split, and records the remaining treasury shares as the offered
//! float. Dropping the module is delisting and requires a two-thirds holder
//! and a premium buyout of the other outside holders.
//!
//! AI firms never auto-list just because the tech unlocks. They build the
//! module or step down a stage only with a reason (unmet capital need, an
//! open/inclusive owner personality, or large-firm size pressure), and step
//! up or drop the module when upkeep outweighs benefit, the owner wants
//! control back, or a takeover threat appears.

use crate::game::actor::Actor;
use crate::game::econ_module::{
    EconomicModule, RegistryStage, ShareRegistry, SHARE_REGISTRY_FEATURE,
    SHARE_REGISTRY_SETUP_CLERICAL,
};
use crate::game::firm::Firm;
use crate::game::good::SHARE_BASE;
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::Pop;
use crate::game::share::{blended, round_coin, share_id, value_share};
use crate::game::util::HashMap;
use crate::playstate::PlayState;

/// Feature key unlocked by the joint-stock exchange tech.
pub const STOCK_EXCHANGE_FEATURE: &str = SHARE_REGISTRY_FEATURE;

/// Multiplier applied to every holding when a firm lists or becomes large.
pub const LISTING_SPLIT: f64 = 10.0;

/// # Share Cap For Firm
///
/// The share cap of `firm`, from the market tech and the firm's own tech.
///
/// Defaults to 10 when no `share_cap` tech applies. Returns the cap.
pub fn share_cap_for_firm(state: &PlayState, firm: &Firm) -> f64 {
    state
        .factuals
        .tech_tree
        .share_cap(&[&state.market.tech, &firm.tech])
        .floor()
        .max(1.0)
}

/// # Stock Exchange Open
///
/// Whether the joint-stock exchange (`econ_module:share_registry`) is
/// unlocked for `firm`.
pub fn stock_exchange_open(state: &PlayState, firm: &Firm) -> bool {
    state
        .factuals
        .tech_tree
        .is_feature_open(SHARE_REGISTRY_FEATURE, &[&state.market.tech, &firm.tech])
}

/// # Is Stage Open
///
/// Whether `stage` of the Share Registry is unlocked by tech for `firm`.
pub fn is_stage_open(state: &PlayState, firm: &Firm, stage: RegistryStage) -> bool {
    let holders = [&state.market.tech, &firm.tech];
    state.factuals.tech_tree.is_feature_open(SHARE_REGISTRY_FEATURE, &holders)
        && state.factuals.tech_tree.is_feature_open(stage.feature_key(), &holders)
}

/// # Firm Wealth
///
/// Coin value of `firm`'s goods at market prices, excluding its own shares.
///
/// Returns that wealth.
pub fn firm_wealth(firm: &Firm, market: &Market) -> f64 {
    let own = share_id(firm.id);
    let mut goods: Vec<(usize, f64)> = firm.property.iter().map(|(&g, r)| (g, r.quantity)).collect();
    goods.sort_unstable_by_key(|(g, _)| *g);
    let mut wealth = 0.0;
    for (good, qty) in goods {
        if good == own {
            continue;
        }
        wealth += qty * market.price(good);
    }
    wealth
}

/// # Total Shares
///
/// All share units of `firm_id`: pops, firms including the treasury, and nations.
///
/// Returns that total.
fn total_shares(
    firm_id: usize,
    pops: &HashMap<usize, Pop>,
    firms: &HashMap<usize, Firm>,
    nations: &HashMap<usize, Nation>,
) -> f64 {
    let sg = share_id(firm_id);
    let mut total = 0.0;
    for pop in pops.values() {
        total += pop.holding(sg).max(0.0);
    }
    for firm in firms.values() {
        total += firm.holding(sg).max(0.0);
    }
    for nation in nations.values() {
        total += nation.holding(sg).max(0.0);
    }
    total
}

/// # Count Outside Holders
///
/// Number of outside actors (pops, other firms, nations) holding at least
/// one share of `firm_id`. Treasury does not count.
pub fn count_outside_holders(state: &PlayState, firm_id: usize) -> usize {
    let sg = share_id(firm_id);
    let mut count = 0usize;
    for pop in state.actors.pops.values() {
        if pop.holding(sg) >= 1.0 {
            count += 1;
        }
    }
    for firm in state.actors.firms.values() {
        if firm.id != firm_id && firm.holding(sg) >= 1.0 {
            count += 1;
        }
    }
    for nation in state.actors.nations.values() {
        if nation.holding(sg) >= 1.0 {
            count += 1;
        }
    }
    count
}

/// # Controlling Holder
///
/// The single largest outside holder of `firm_id` and its fraction of
/// outstanding shares, in deterministic order (ties broken by actor kind
/// Pop < Firm < Nation, then lowest id).
///
/// Used for 0% full public companies where no owner is required and control
/// follows the largest holder.
pub fn controlling_holder(state: &PlayState, firm_id: usize) -> Option<(Actor, f64)> {
    let sg = share_id(firm_id);
    let mut holders: Vec<(Actor, f64)> = Vec::new();
    let mut pop_ids: Vec<usize> = state.actors.pops.keys().copied().collect();
    pop_ids.sort_unstable();
    for id in pop_ids {
        let q = state.actors.pops[&id].holding(sg);
        if q >= 1.0 {
            holders.push((Actor::Pop(id), q));
        }
    }
    let mut firm_ids: Vec<usize> = state.actors.firms.keys().copied().collect();
    firm_ids.sort_unstable();
    for id in firm_ids {
        if id == firm_id {
            continue;
        }
        let q = state.actors.firms[&id].holding(sg);
        if q >= 1.0 {
            holders.push((Actor::Firm(id), q));
        }
    }
    let mut nation_ids: Vec<usize> = state.actors.nations.keys().copied().collect();
    nation_ids.sort_unstable();
    for id in nation_ids {
        let q = state.actors.nations[&id].holding(sg);
        if q >= 1.0 {
            holders.push((Actor::Nation(id), q));
        }
    }
    let total: f64 = holders.iter().map(|(_, q)| *q).sum();
    if total <= 0.0 {
        return None;
    }
    holders
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(actor, q)| (actor, q / total))
}

/// # Owner Actor
///
/// The owner who keeps a retained stake: the player pop for the player firm,
/// otherwise the pop holding the most of the firm's shares, otherwise the
/// other firm holding the most.
///
/// Returns `None` when nobody outside the treasury holds a share.
fn owner_actor(state: &PlayState, firm_id: usize) -> Option<Actor> {
    if state.player_firm == Some(firm_id) {
        if let Some(pop) = state.player_pop {
            return Some(Actor::Pop(pop));
        }
    }
    let sg = share_id(firm_id);
    let mut pop_ids: Vec<usize> = state.actors.pops.keys().copied().collect();
    pop_ids.sort_unstable();
    let mut best_pop: Option<(usize, f64)> = None;
    for id in pop_ids {
        let q = state.actors.pops[&id].holding(sg);
        if q > 0.0 && best_pop.is_none_or(|(_, b)| q > b) {
            best_pop = Some((id, q));
        }
    }
    if let Some((id, _)) = best_pop {
        return Some(Actor::Pop(id));
    }
    let mut firm_ids: Vec<usize> = state.actors.firms.keys().copied().collect();
    firm_ids.sort_unstable();
    let mut best_firm: Option<(usize, f64)> = None;
    for id in firm_ids {
        if id == firm_id {
            continue;
        }
        let q = state.actors.firms[&id].holding(sg);
        if q > 0.0 && best_firm.is_none_or(|(_, b)| q > b) {
            best_firm = Some((id, q));
        }
    }
    best_firm.map(|(id, _)| Actor::Firm(id))
}

/// # Holding Of
///
/// Share units of `firm_id` held by `actor`.
fn holding_of(state: &PlayState, actor: Actor, firm_id: usize) -> f64 {
    let sg = share_id(firm_id);
    match actor {
        Actor::Pop(id) => state.actors.pops.get(&id).map_or(0.0, |p| p.holding(sg)),
        Actor::Firm(id) => state.actors.firms.get(&id).map_or(0.0, |f| f.holding(sg)),
        Actor::Nation(id) => state.actors.nations.get(&id).map_or(0.0, |n| n.holding(sg)),
        Actor::Institution(_) => 0.0,
    }
}

/// # Add Holding
///
/// Adds `units` of `firm_id`'s shares to `actor`.
fn add_holding(state: &mut PlayState, actor: Actor, firm_id: usize, units: f64) {
    if units <= 0.0 {
        return;
    }
    let sg = share_id(firm_id);
    match actor {
        Actor::Pop(id) => {
            if let Some(pop) = state.actors.pops.get_mut(&id) {
                pop.property.entry(sg).or_default().quantity += units;
            }
        }
        Actor::Firm(id) => {
            if let Some(firm) = state.actors.firms.get_mut(&id) {
                firm.property.entry(sg).or_default().quantity += units;
            }
        }
        Actor::Nation(id) => {
            if let Some(nation) = state.actors.nations.get_mut(&id) {
                nation.receive(sg, units);
            }
        }
        Actor::Institution(_) => {}
    }
}

/// # Take Holding
///
/// Removes up to `units` of `firm_id`'s shares from `actor`. Returns the units removed.
fn take_holding(state: &mut PlayState, actor: Actor, firm_id: usize, units: f64) -> f64 {
    if units <= 0.0 {
        return 0.0;
    }
    let sg = share_id(firm_id);
    match actor {
        Actor::Pop(id) => {
            if let Some(pop) = state.actors.pops.get_mut(&id) {
                let row = pop.property.entry(sg).or_default();
                let take = row.quantity.min(units);
                row.quantity = (row.quantity - take).max(0.0);
                return take;
            }
            0.0
        }
        Actor::Firm(id) => {
            if let Some(firm) = state.actors.firms.get_mut(&id) {
                let row = firm.property.entry(sg).or_default();
                let take = row.quantity.min(units);
                row.quantity = (row.quantity - take).max(0.0);
                return take;
            }
            0.0
        }
        Actor::Nation(_) | Actor::Institution(_) => 0.0,
    }
}

/// # Refresh Outstanding
///
/// Sets `firm_id`'s outstanding shares to units held outside its treasury,
/// including pops, other firms, and nations.
fn refresh_outstanding(state: &mut PlayState, firm_id: usize) {
    let sg = share_id(firm_id);
    let mut out = 0.0;
    for pop in state.actors.pops.values() {
        out += pop.holding(sg).max(0.0);
    }
    for firm in state.actors.firms.values() {
        if firm.id != firm_id {
            out += firm.holding(sg).max(0.0);
        }
    }
    for nation in state.actors.nations.values() {
        out += nation.holding(sg).max(0.0);
    }
    let holders = count_outside_holders(state, firm_id);
    if let Some(firm) = state.actors.firms.get_mut(&firm_id) {
        firm.shares_outstanding = out;
        if let Some(reg) = firm.share_registry_mut() {
            reg.holder_count = holders;
        }
    }
}

/// # Move Owner Stake
///
/// Moves shares between the owner and the firm's treasury at no cost so the
/// owner holds `retained` of all shares of `firm_id`.
///
/// Allowed only while the firm is unlisted. Returns false when the owner and
/// treasury together cannot reach that stake, or the firm is listed.
pub fn move_owner_stake(state: &mut PlayState, firm_id: usize, retained: f64) -> bool {
    if !(retained.is_finite() && (0.0..=1.0).contains(&retained)) {
        return false;
    }
    let Some(firm) = state.actors.firms.get(&firm_id) else { return false };
    if firm.is_listed() || firm.is_dead() {
        return false;
    }
    let Some(owner) = owner_actor(state, firm_id) else { return false };
    if matches!(owner, Actor::Firm(id) if id == firm_id) {
        return false;
    }
    let total = total_shares(firm_id, &state.actors.pops, &state.actors.firms, &state.actors.nations);
    if total < 1.0 {
        return false;
    }
    let target = (retained * total).round().clamp(0.0, total);
    let owner_held = holding_of(state, owner, firm_id).floor();
    let treasury = state.actors.firms.get(&firm_id).map_or(0.0, |f| f.holding(share_id(firm_id))).floor();
    if target > owner_held {
        let need = target - owner_held;
        if need > treasury + 1e-9 {
            return false;
        }
        let moved = take_holding(state, Actor::Firm(firm_id), firm_id, need);
        add_holding(state, owner, firm_id, moved);
    } else if target < owner_held {
        let give = owner_held - target;
        let moved = take_holding(state, owner, firm_id, give);
        add_holding(state, Actor::Firm(firm_id), firm_id, moved);
    }
    refresh_outstanding(state, firm_id);
    true
}

/// # Split Shares
///
/// Multiplies every holding of `firm_id` by [`LISTING_SPLIT`], including the
/// treasury and nations, so percentages stay the same.
///
/// Does nothing if the firm was already split. Returns whether it split.
pub fn split_shares(state: &mut PlayState, firm_id: usize) -> bool {
    let Some(firm) = state.actors.firms.get(&firm_id) else { return false };
    if firm.share_split {
        return false;
    }
    let sg = share_id(firm_id);
    let pop_ids: Vec<usize> = {
        let mut ids: Vec<usize> = state.actors.pops.keys().copied().collect();
        ids.sort_unstable();
        ids
    };
    for id in pop_ids {
        if let Some(pop) = state.actors.pops.get_mut(&id) {
            if let Some(row) = pop.property.get_mut(&sg) {
                row.quantity *= LISTING_SPLIT;
            }
        }
    }
    let firm_ids: Vec<usize> = {
        let mut ids: Vec<usize> = state.actors.firms.keys().copied().collect();
        ids.sort_unstable();
        ids
    };
    for id in firm_ids {
        if let Some(firm) = state.actors.firms.get_mut(&id) {
            if let Some(row) = firm.property.get_mut(&sg) {
                row.quantity *= LISTING_SPLIT;
            }
        }
    }
    let nation_ids: Vec<usize> = {
        let mut ids: Vec<usize> = state.actors.nations.keys().copied().collect();
        ids.sort_unstable();
        ids
    };
    for id in nation_ids {
        if let Some(nation) = state.actors.nations.get_mut(&id) {
            let held = nation.holding(sg);
            if held > 0.0 {
                nation.receive(sg, held * (LISTING_SPLIT - 1.0));
            }
        }
    }
    if let Some(firm) = state.actors.firms.get_mut(&firm_id) {
        firm.shares_outstanding *= LISTING_SPLIT;
        if let Some(reg) = firm.share_registry_mut() {
            reg.float_shares *= LISTING_SPLIT;
        }
        firm.share_split = true;
    }
    true
}

/// # Clerical Work Good
///
/// Returns the good id of `clerical_work` in `state.factuals`, if defined.
fn clerical_work_good(state: &PlayState) -> Option<usize> {
    state
        .factuals
        .goods
        .iter()
        .filter(|(_, g)| g.name == "clerical_work")
        .map(|(id, _)| *id)
        .min()
}

/// # Build Share Registry
///
/// Builds a [`ShareRegistry`] module on `firm_id` at `stage`, listing the firm.
///
/// Requires an initial stage (80% or 60%), the joint-stock exchange tech,
/// an unlisted live firm that is not membership-restricted, no nation holder,
/// no listing cooldown, and enough cash or clerical stock to cover the setup
/// cost. Moves the owner's retained stake at no cost, splits every holding by
/// 10 on the first listing, and records treasury shares as float. Returns
/// whether the module was built.
pub fn build_share_registry(state: &mut PlayState, firm_id: usize, stage: RegistryStage) -> bool {
    if !stage.is_initial_stage() {
        return false;
    }
    let Some(firm) = state.actors.firms.get(&firm_id) else { return false };
    if firm.is_listed() || firm.is_dead() || firm.is_membership_restricted() {
        return false;
    }
    if state.turn < firm.listing_cooldown_until {
        return false;
    }
    if !is_stage_open(state, firm, stage) {
        return false;
    }
    let nation_held = state
        .actors
        .nations
        .values()
        .any(|n| n.holding(share_id(firm_id)) > 1e-9);
    if nation_held {
        return false;
    }
    let clerical_id = clerical_work_good(state);
    if let Some(cg) = clerical_id {
        let on_hand = firm.holding(cg).max(0.0);
        let short = (SHARE_REGISTRY_SETUP_CLERICAL - on_hand).max(0.0);
        let price = state.market.price(cg);
        if short > 0.0 && price.is_finite() && price > 0.0 {
            let coin = state.market.principal().map(|c| firm.holding(c)).unwrap_or(0.0);
            if coin + 1e-9 < short * price {
                return false;
            }
        }
    }
    if !move_owner_stake(state, firm_id, stage.retained_percent()) {
        return false;
    }
    split_shares(state, firm_id);
    let consumed = if let Some(cg) = clerical_id {
        state
            .actors
            .firms
            .get_mut(&firm_id)
            .map_or(0.0, |f| f.release_good(cg, SHARE_REGISTRY_SETUP_CLERICAL))
    } else {
        0.0
    };
    let setup_rem = (SHARE_REGISTRY_SETUP_CLERICAL - consumed).max(0.0);
    let treasury = state
        .actors
        .firms
        .get(&firm_id)
        .map_or(0.0, |f| f.holding(share_id(firm_id)));
    let holders = count_outside_holders(state, firm_id);
    let day = state.turn;
    let stage_cd = state.factuals.config.market.registry_stage_cooldown_days;
    let delist_cd = state.factuals.config.market.listing_cooldown_days;
    let registry = ShareRegistry::new(stage, day, day + stage_cd, treasury, holders, setup_rem);
    if let Some(firm) = state.actors.firms.get_mut(&firm_id) {
        firm.econ_modules.push(EconomicModule::new_share_registry(registry));
        firm.listing_cooldown_until = day + delist_cd;
    }
    refresh_outstanding(state, firm_id);
    true
}

/// # Set Registry Stage
///
/// Moves `firm_id`'s Share Registry by one adjacent stage, respecting tech
/// unlocks and the stage cooldown.
///
/// Stepping down releases the extra shares from the owner to treasury as
/// float (proceeds to the firm). Stepping up buys back shares toward the
/// owner at the blended share value, strictly conserving coin. The owner
/// funds this buyback entirely with their own coin; the firm does not pay
/// for the owner to consolidate control. If the owner cannot pay, the stage
/// does not change. Returns whether the stage changed.
pub fn set_registry_stage(state: &mut PlayState, firm_id: usize, new_stage: RegistryStage) -> bool {
    let (old_stage, cooldown_until) = {
        let Some(firm) = state.actors.firms.get(&firm_id) else { return false };
        if firm.is_dead() {
            return false;
        }
        let Some(reg) = firm.share_registry() else { return false };
        if !reg.stage.is_adjacent(new_stage) || !is_stage_open(state, firm, new_stage) {
            return false;
        }
        (reg.stage, reg.cooldown_until)
    };
    if state.turn < cooldown_until {
        return false;
    }
    let sg = share_id(firm_id);
    let total = total_shares(firm_id, &state.actors.pops, &state.actors.firms, &state.actors.nations);
    if total < 1.0 {
        return false;
    }
    let stepping_down = new_stage.step_index() > old_stage.step_index();
    if stepping_down {
        let target_owner = (new_stage.retained_percent() * total).round().clamp(0.0, total);
        let delta = ((old_stage.retained_percent() - new_stage.retained_percent()) * total)
            .round()
            .max(0.0);
        if let Some(owner) = owner_actor(state, firm_id) {
            if !matches!(owner, Actor::Firm(id) if id == firm_id) {
                let owner_held = holding_of(state, owner, firm_id).floor();
                let release = (owner_held - target_owner).max(0.0).min(delta);
                if release >= 1.0 {
                    let moved = take_holding(state, owner, firm_id, release);
                    add_holding(state, Actor::Firm(firm_id), firm_id, moved);
                }
            }
        }
    } else {
        let Some(owner) = owner_actor(state, firm_id) else { return false };
        if matches!(owner, Actor::Firm(id) if id == firm_id) {
            return false;
        }
        let Some(coin) = state.market.principal() else { return false };
        let target_owner = (new_stage.retained_percent() * total).round().clamp(0.0, total);
        let owner_held = holding_of(state, owner, firm_id).floor();
        let need = (target_owner - owner_held).max(0.0).floor();
        if need >= 1.0 {
            let unit = {
                let firm = &state.actors.firms[&firm_id];
                blended(&value_share(firm, &state.market, sg)).max(0.01)
            };
            let mut plan: Vec<(Actor, f64, f64)> = Vec::new();
            let mut remaining = need;
            let treasury = state.actors.firms[&firm_id].holding(sg).floor();
            let from_treasury = remaining.min(treasury);
            if from_treasury >= 1.0 {
                plan.push((Actor::Firm(firm_id), from_treasury, round_coin(from_treasury * unit)));
                remaining -= from_treasury;
            }
            if remaining >= 1.0 {
                let mut pop_ids: Vec<usize> = state.actors.pops.keys().copied().collect();
                pop_ids.sort_unstable();
                for id in pop_ids {
                    if remaining < 1.0 {
                        break;
                    }
                    let seller = Actor::Pop(id);
                    if seller == owner {
                        continue;
                    }
                    let take = remaining.min(state.actors.pops[&id].holding(sg).floor());
                    if take >= 1.0 {
                        plan.push((seller, take, round_coin(take * unit)));
                        remaining -= take;
                    }
                }
            }
            if remaining >= 1.0 {
                let mut firm_ids: Vec<usize> = state.actors.firms.keys().copied().collect();
                firm_ids.sort_unstable();
                for id in firm_ids {
                    if remaining < 1.0 {
                        break;
                    }
                    if id == firm_id {
                        continue;
                    }
                    let seller = Actor::Firm(id);
                    if seller == owner {
                        continue;
                    }
                    let take = remaining.min(state.actors.firms[&id].holding(sg).floor());
                    if take >= 1.0 {
                        plan.push((seller, take, round_coin(take * unit)));
                        remaining -= take;
                    }
                }
            }
            if remaining >= 1.0 {
                return false;
            }
            let total_cost: f64 = plan.iter().map(|(_, _, pay)| *pay).sum();
            let owner_coin = match owner {
                Actor::Pop(id) => state.actors.pops.get(&id).map_or(0.0, |p| p.holding(coin)),
                Actor::Firm(id) => state.actors.firms.get(&id).map_or(0.0, |f| f.holding(coin)),
                _ => 0.0,
            };
            if owner_coin + 1e-9 < total_cost {
                return false;
            }
            match owner {
                Actor::Pop(id) => {
                    if let Some(pop) = state.actors.pops.get_mut(&id) {
                        pop.pay_out(coin, total_cost);
                    }
                }
                Actor::Firm(id) => {
                    if let Some(firm) = state.actors.firms.get_mut(&id) {
                        firm.release_good(coin, total_cost);
                    }
                }
                _ => return false,
            }
            for (seller, units, pay) in plan {
                let moved = take_holding(state, seller, firm_id, units);
                add_holding(state, owner, firm_id, moved);
                match seller {
                    Actor::Pop(id) => {
                        if let Some(pop) = state.actors.pops.get_mut(&id) {
                            pop.property.entry(coin).or_default().quantity += pay;
                        }
                    }
                    Actor::Firm(id) => {
                        if let Some(firm) = state.actors.firms.get_mut(&id) {
                            firm.receive_good(coin, pay);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let treasury = state.actors.firms.get(&firm_id).map_or(0.0, |f| f.holding(sg));
    let day = state.turn;
    let stage_cd = state.factuals.config.market.registry_stage_cooldown_days;
    if let Some(firm) = state.actors.firms.get_mut(&firm_id) {
        if let Some(reg) = firm.share_registry_mut() {
            reg.stage = new_stage;
            reg.float_shares = treasury;
            reg.cooldown_until = day + stage_cd;
        }
    }
    refresh_outstanding(state, firm_id);
    true
}

/// # Drop Share Registry
///
/// Drops `firm_id`'s Share Registry module (delisting it) when `buyer` holds
/// at least two-thirds of the outstanding shares, buys out the other outside
/// holders at the blended value plus the delist premium, and the listing
/// cooldown has passed.
///
/// Returns whether the module was dropped.
pub fn drop_share_registry(state: &mut PlayState, firm_id: usize, buyer: Actor) -> bool {
    let Some(firm) = state.actors.firms.get(&firm_id) else { return false };
    if !firm.is_listed() || firm.is_dead() {
        return false;
    }
    if state.turn < firm.listing_cooldown_until {
        return false;
    }
    refresh_outstanding(state, firm_id);
    let outstanding = state.actors.firms.get(&firm_id).map_or(0.0, |f| f.outstanding_shares());
    if outstanding <= 0.0 {
        return false;
    }
    let buyer_held = holding_of(state, buyer, firm_id);
    if buyer_held + 1e-9 < outstanding * (2.0 / 3.0) {
        return false;
    }
    let Some(coin) = state.market.principal() else { return false };
    let price = {
        let firm = &state.actors.firms[&firm_id];
        blended(&value_share(firm, &state.market, share_id(firm_id))).max(0.01)
    };
    let premium = state.factuals.config.market.delist_premium.max(0.0);
    let unit = price * (1.0 + premium);

    // Other outside holders, sorted for determinism.
    let sg = share_id(firm_id);
    let mut sellers: Vec<(Actor, f64, f64)> = Vec::new();
    let mut pop_ids: Vec<usize> = state.actors.pops.keys().copied().collect();
    pop_ids.sort_unstable();
    for id in pop_ids {
        let held = state.actors.pops[&id].holding(sg);
        if held >= 1.0 && buyer != Actor::Pop(id) {
            let u = held.floor();
            sellers.push((Actor::Pop(id), u, round_coin(u * unit)));
        }
    }
    let mut firm_ids: Vec<usize> = state.actors.firms.keys().copied().collect();
    firm_ids.sort_unstable();
    for id in firm_ids {
        if id == firm_id {
            continue;
        }
        let held = state.actors.firms[&id].holding(sg);
        if held >= 1.0 && buyer != Actor::Firm(id) {
            let u = held.floor();
            sellers.push((Actor::Firm(id), u, round_coin(u * unit)));
        }
    }
    let cost: f64 = sellers.iter().map(|(_, _, pay)| *pay).sum();
    let buyer_coin = match buyer {
        Actor::Pop(id) => state.actors.pops.get(&id).map_or(0.0, |p| p.holding(coin)),
        Actor::Firm(id) => state.actors.firms.get(&id).map_or(0.0, |f| f.holding(coin)),
        _ => 0.0,
    };
    if buyer_coin + 1e-9 < cost {
        return false;
    }
    match buyer {
        Actor::Pop(id) => {
            if let Some(pop) = state.actors.pops.get_mut(&id) {
                pop.pay_out(coin, cost);
            }
        }
        Actor::Firm(id) => {
            if let Some(firm) = state.actors.firms.get_mut(&id) {
                firm.release_good(coin, cost);
            }
        }
        _ => return false,
    }
    for (seller, units, pay) in sellers {
        let moved = take_holding(state, seller, firm_id, units);
        add_holding(state, buyer, firm_id, moved);
        match seller {
            Actor::Pop(id) => {
                if let Some(pop) = state.actors.pops.get_mut(&id) {
                    pop.property.entry(coin).or_default().quantity += pay;
                }
            }
            Actor::Firm(id) => {
                if let Some(firm) = state.actors.firms.get_mut(&id) {
                    firm.receive_good(coin, pay);
                }
            }
            _ => {}
        }
    }
    let day = state.turn;
    let cooldown = state.factuals.config.market.listing_cooldown_days;
    if let Some(firm) = state.actors.firms.get_mut(&firm_id) {
        firm.econ_modules.retain(|m| !matches!(m, EconomicModule::ShareRegistry(_)));
        firm.listing_cooldown_until = day + cooldown;
    }
    refresh_outstanding(state, firm_id);
    true
}

/// # Delist Firm
///
/// Alias for [`drop_share_registry`].
pub fn delist_firm(state: &mut PlayState, firm_id: usize, buyer: Actor) -> bool {
    drop_share_registry(state, firm_id, buyer)
}

/// # Owner Openness
///
/// Personality openness score in `[-1, 1]`, combining `cooperation` (+1)
/// and decentralization (`-centralization`, +1). Reads the owner pop's
/// personality when present, otherwise the firm's own personality.
fn owner_openness(state: &PlayState, firm_id: usize) -> f64 {
    let p = match owner_actor(state, firm_id) {
        Some(Actor::Pop(pid)) => state.actors.pops.get(&pid).map(|p| p.personality),
        Some(Actor::Firm(fid)) => state.actors.firms.get(&fid).map(|f| f.personality),
        _ => None,
    }
    .or_else(|| state.actors.firms.get(&firm_id).map(|f| f.personality));
    let Some(p) = p else { return 0.0 };
    ((p.cooperation - p.centralization) * 0.5).clamp(-1.0, 1.0)
}

/// # Unmet Capital Need
///
/// Whether `firm` is short of expansion capital that it cannot easily cover
/// from a bank loan.
fn has_unmet_capital_need(state: &PlayState, firm: &Firm, wealth: f64) -> bool {
    let Some(coin_id) = state.market.principal() else { return false };
    let coin = firm.holding(coin_id);
    let need = firm.reserve_target.max(0.0) + firm.line_fund.max(0.0);
    let gap = if need > 0.0 {
        (need - coin).max(0.0)
    } else if wealth > 0.0 && coin < wealth * 0.10 {
        wealth * 0.10 - coin
    } else {
        0.0
    };
    if gap <= 1e-9 {
        return false;
    }
    let can_borrow = state.actors.firms.values().any(|f| {
        if f.is_dead() || f.id == firm.id {
            return false;
        }
        f.econ_modules.iter().any(|m| match m {
            EconomicModule::Bank(bk) => bk.lendable_cash(f.holding(coin_id)) >= gap,
            _ => false,
        })
    });
    !can_borrow
}

/// # Takeover Threat
///
/// Whether an outside non-owner holder holds at least `threshold` of
/// `firm_id`'s outstanding shares.
fn has_takeover_threat(state: &PlayState, firm_id: usize, threshold: f64) -> bool {
    let Some(owner) = owner_actor(state, firm_id) else { return false };
    let sg = share_id(firm_id);
    let outstanding = state.actors.firms.get(&firm_id).map_or(0.0, |f| f.outstanding_shares());
    if outstanding <= 0.0 {
        return false;
    }
    for (&id, pop) in &state.actors.pops {
        if Actor::Pop(id) != owner && pop.holding(sg) / outstanding >= threshold {
            return true;
        }
    }
    for (&id, firm) in &state.actors.firms {
        if id != firm_id && Actor::Firm(id) != owner && firm.holding(sg) / outstanding >= threshold {
            return true;
        }
    }
    false
}

/// # Median Wealth
///
/// Median wealth of live firms, in ascending firm id order for ties.
fn median_wealth(state: &PlayState) -> f64 {
    let mut ids: Vec<usize> = state.actors.firms.keys().copied().collect();
    ids.sort_unstable();
    let mut values: Vec<f64> = ids
        .iter()
        .filter_map(|id| state.actors.firms.get(id))
        .filter(|f| !f.is_dead())
        .map(|f| firm_wealth(f, &state.market))
        .collect();
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    values[values.len() / 2]
}

/// # Run Listing Day
///
/// Refreshes share caps and settles Share Registry clerical upkeep every day.
/// On evaluation days, splits large firms and lets AI firms build, step, or
/// drop a Share Registry only when they have a concrete reason.
///
/// Firms are visited in ascending id order for determinism.
pub fn run_listing_day(state: &mut PlayState) {
    let mut ids: Vec<usize> = state.actors.firms.keys().copied().collect();
    ids.sort_unstable();
    let clerical_id = clerical_work_good(state);
    for &id in &ids {
        let Some(firm) = state.actors.firms.get(&id) else { continue };
        if firm.is_dead() {
            continue;
        }
        let cap = share_cap_for_firm(state, firm);
        let has_reg = firm.is_listed();
        let holders = if has_reg { count_outside_holders(state, id) } else { 0 };
        if let Some(firm) = state.actors.firms.get_mut(&id) {
            firm.share_cap = cap;
            let take = if let Some(reg) = firm.share_registry_mut() {
                reg.holder_count = holders;
                (reg.overhead_need() - reg.clerical_credit).max(0.0).ceil()
            } else {
                0.0
            };
            if firm.is_listed() {
                let supplied = if take > 0.0 {
                    clerical_id.map_or(0.0, |cg| firm.release_good(cg, take))
                } else {
                    0.0
                };
                if let Some(reg) = firm.share_registry_mut() {
                    reg.settle_overhead(supplied);
                    // A world without clerical work places no clerical
                    // requirement on the registry, so payouts stay full.
                    if clerical_id.is_none() {
                        reg.fulfillment = 1.0;
                    }
                }
            }
        }
    }
    let eval = state.factuals.config.market.listing_eval_days.max(1);
    if state.turn % eval != 0 {
        return;
    }
    let median = median_wealth(state);
    let cfg = state.factuals.config.market.clone();
    for id in ids {
        let Some(firm) = state.actors.firms.get(&id) else { continue };
        if firm.is_dead() {
            continue;
        }
        let wealth = firm_wealth(firm, &state.market);
        let ratio = if median > 1e-9 { wealth / median } else { 0.0 };
        let total = firm.outstanding_shares() + firm.holding(share_id(id)).max(0.0);
        if !firm.share_split && ratio + 1e-9 >= cfg.large_split_ratio && firm.share_cap + 1e-9 >= total * LISTING_SPLIT {
            split_shares(state, id);
        }
        if state.player_firm == Some(id) {
            continue;
        }
        let Some(firm) = state.actors.firms.get(&id) else { continue };
        if !firm.is_listed() {
            // Never auto-list on tech unlock alone: require age, profit, and a reason.
            if firm.age < cfg.listing_min_age_days || firm.profit_avg.unwrap_or(0.0) <= 0.0 {
                continue;
            }
            let capital_reason = has_unmet_capital_need(state, firm, wealth);
            let open_reason = owner_openness(state, id) >= cfg.listing_open_personality_threshold
                && ratio + 1e-9 >= cfg.listing_min_size_ratio;
            let size_reason = ratio + 1e-9 >= cfg.listing_size_pressure_ratio;
            if !(capital_reason || open_reason || size_reason) {
                continue;
            }
            let initial = if capital_reason && open_reason {
                RegistryStage::Retained60
            } else {
                RegistryStage::Retained80
            };
            build_share_registry(state, id, initial);
        } else {
            let Some(reg) = firm.share_registry() else { continue };
            let stage = reg.stage;
            let stage_ready = state.turn >= reg.cooldown_until;
            let delist_ready = state.turn >= firm.listing_cooldown_until;
            let est_upkeep = reg.estimated_daily_upkeep_coin(&state.market, &state.factuals);
            let profit = firm.profit_avg.unwrap_or(0.0);
            let capital_reason = has_unmet_capital_need(state, firm, wealth);
            let openness = owner_openness(state, id);

            let upkeep_heavy = est_upkeep > 0.0
                && ((profit > 0.0 && est_upkeep > profit * cfg.registry_upkeep_profit_ratio)
                    || (profit <= 0.0 && !capital_reason));
            let wants_control = openness <= -cfg.listing_open_personality_threshold && !capital_reason;
            let threat = has_takeover_threat(state, id, cfg.registry_takeover_threat_share);

            if upkeep_heavy || wants_control || threat {
                if let Some(higher) = stage.step_up() {
                    if stage_ready {
                        set_registry_stage(state, id, higher);
                    }
                } else if delist_ready {
                    if let Some(owner) = owner_actor(state, id) {
                        drop_share_registry(state, id, owner);
                    }
                }
                continue;
            }

            if let Some(lower) = stage.step_down() {
                if !stage_ready {
                    continue;
                }
                let step_mult = 1.0 + 0.5 * (stage.step_index() as f64);
                let open_reason = openness >= cfg.listing_open_personality_threshold
                    && ratio + 1e-9 >= cfg.listing_min_size_ratio;
                let size_reason = ratio + 1e-9 >= cfg.listing_size_pressure_ratio * step_mult;
                if capital_reason || open_reason || size_reason {
                    set_registry_stage(state, id, lower);
                }
            }
        }
    }
}

/// # Is Firm Share Good
///
/// Whether `good` is a firm's share good, not the abstract share template.
pub fn is_firm_share_good(good: usize) -> bool {
    good > SHARE_BASE
}
