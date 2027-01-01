//! Stock exchange listing.
//!
//! A firm can list only after the joint-stock exchange tech opens
//! `market:stock_exchange`. Listing first moves shares between the owner
//! and the firm at no cost so the owner holds the retained stake, then
//! splits every holder's shares by 10 if they have not already been split.
//! Treasury shares left after that are the float offered for sale.
//!
//! Before listing, the owner and the firm may move shares between each
//! other at no cost. That free transfer stops once the firm is listed.
//! A sole owner holding one share is not enforced.

use crate::game::actor::Actor;
use crate::game::firm::Firm;
use crate::game::good::SHARE_BASE;
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::Pop;
use crate::game::share::{blended, share_id, value_share};
use crate::game::util::HashMap;
use crate::playstate::PlayState;

/// Feature key unlocked by the joint-stock exchange tech.
pub const STOCK_EXCHANGE_FEATURE: &str = "market:stock_exchange";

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
/// Whether the joint-stock exchange is unlocked for `firm`.
///
/// Checks `market:stock_exchange` on the market tech and the firm's tech.
/// Returns that result.
pub fn stock_exchange_open(state: &PlayState, firm: &Firm) -> bool {
    state
        .factuals
        .tech_tree
        .is_feature_open(STOCK_EXCHANGE_FEATURE, &[&state.market.tech, &firm.tech])
}

/// # Firm Wealth
///
/// Coin value of `firm`'s goods at market prices, excluding its own shares.
///
/// Returns that wealth.
pub fn firm_wealth(firm: &Firm, market: &Market) -> f64 {
    let own = share_id(firm.id);
    let mut goods: Vec<(usize, f64)> = firm.property.iter().map(|(&g, row)| (g, row.quantity)).collect();
    goods.sort_unstable_by_key(|(g, _)| *g);
    let mut wealth = 0.0;
    for (good, quantity) in goods {
        if good == own {
            continue;
        }
        wealth += quantity * market.price(good);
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
    let mut pops: Vec<(usize, f64)> = state
        .actors
        .pops
        .values()
        .filter_map(|p| {
            let held = p.holding(sg);
            (held > 1e-9).then_some((p.id, held))
        })
        .collect();
    pops.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    if let Some((id, _)) = pops.first() {
        return Some(Actor::Pop(*id));
    }
    let mut firms: Vec<(usize, f64)> = state
        .actors
        .firms
        .values()
        .filter(|f| f.id != firm_id && !f.is_dead())
        .filter_map(|f| {
            let held = f.holding(sg);
            (held > 1e-9).then_some((f.id, held))
        })
        .collect();
    firms.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    firms.first().map(|(id, _)| Actor::Firm(*id))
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
        _ => 0.0,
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
        _ => {}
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
            let Some(pop) = state.actors.pops.get_mut(&id) else { return 0.0 };
            let have = pop.holding(sg).max(0.0);
            let take = units.min(have);
            if let Some(row) = pop.property.get_mut(&sg) {
                row.quantity = (row.quantity - take).max(0.0);
            }
            take
        }
        Actor::Firm(id) => {
            let Some(firm) = state.actors.firms.get_mut(&id) else { return 0.0 };
            let have = firm.holding(sg).max(0.0);
            let take = units.min(have);
            if let Some(row) = firm.property.get_mut(&sg) {
                row.quantity = (row.quantity - take).max(0.0);
            }
            take
        }
        _ => 0.0,
    }
}

/// # Refresh Outstanding
///
/// Sets `firm_id`'s outstanding shares to units held outside its treasury,
/// including pops, other firms, and nations.
fn refresh_outstanding(state: &mut PlayState, firm_id: usize) {
    let sg = share_id(firm_id);
    let mut total = 0.0;
    for pop in state.actors.pops.values() {
        total += pop.holding(sg).max(0.0);
    }
    for firm in state.actors.firms.values() {
        if firm.id != firm_id {
            total += firm.holding(sg).max(0.0);
        }
    }
    for nation in state.actors.nations.values() {
        total += nation.holding(sg).max(0.0);
    }
    if let Some(firm) = state.actors.firms.get_mut(&firm_id) {
        firm.shares_outstanding = total;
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
    if firm.listed || firm.is_dead() {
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
        firm.float_shares *= LISTING_SPLIT;
        firm.share_split = true;
    }
    true
}

/// # List Firm
///
/// Lists `firm_id` with the owner retaining `retained` of its shares.
///
/// Requires the stock exchange tech, an unlisted live firm that is not
/// membership-restricted, and no cooldown. Moves shares so the owner holds
/// the retained stake, splits holdings by 10 unless already split, and
/// records the treasury as the offered float. Returns whether it listed.
pub fn list_firm(state: &mut PlayState, firm_id: usize, retained: f64) -> bool {
    let Some(firm) = state.actors.firms.get(&firm_id) else { return false };
    if firm.listed || firm.is_dead() || firm.is_membership_restricted() {
        return false;
    }
    if state.turn < firm.listing_cooldown_until {
        return false;
    }
    if !stock_exchange_open(state, firm) {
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
    if !move_owner_stake(state, firm_id, retained) {
        return false;
    }
    split_shares(state, firm_id);
    let treasury = state
        .actors
        .firms
        .get(&firm_id)
        .map_or(0.0, |f| f.holding(share_id(firm_id)));
    let day = state.turn;
    let cooldown = state.factuals.config.market.listing_cooldown_days;
    if let Some(firm) = state.actors.firms.get_mut(&firm_id) {
        firm.listed = true;
        firm.listing_day = day;
        firm.retained_percent = retained;
        firm.float_shares = treasury;
        firm.listing_cooldown_until = day + cooldown;
    }
    refresh_outstanding(state, firm_id);
    true
}

/// # Delist Firm
///
/// Takes `firm_id` private when `buyer` holds at least two-thirds of the
/// outstanding shares, buys out the other outside holders at the blended
/// value plus the delist premium, and the cooldown has passed.
///
/// Returns whether it delisted.
pub fn delist_firm(state: &mut PlayState, firm_id: usize, buyer: Actor) -> bool {
    let Some(firm) = state.actors.firms.get(&firm_id) else { return false };
    if !firm.listed || firm.is_dead() {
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
    let mut sellers: Vec<(Actor, f64)> = Vec::new();
    let mut pop_ids: Vec<usize> = state.actors.pops.keys().copied().collect();
    pop_ids.sort_unstable();
    for id in pop_ids {
        let held = state.actors.pops[&id].holding(sg);
        if held >= 1.0 && buyer != Actor::Pop(id) {
            sellers.push((Actor::Pop(id), held.floor()));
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
            sellers.push((Actor::Firm(id), held.floor()));
        }
    }
    let need: f64 = sellers.iter().map(|(_, u)| u).sum();
    let cost = crate::game::share::round_coin(need * unit);
    let buyer_coin = match buyer {
        Actor::Pop(id) => state.actors.pops.get(&id).map_or(0.0, |p| p.holding(coin)),
        Actor::Firm(id) => state.actors.firms.get(&id).map_or(0.0, |f| f.holding(coin)),
        _ => 0.0,
    };
    if buyer_coin + 1e-9 < cost {
        return false;
    }
    // Pay sellers and move their shares to the buyer.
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
    for (seller, units) in sellers {
        let pay = crate::game::share::round_coin(units * unit);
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
        firm.listed = false;
        firm.float_shares = 0.0;
        firm.listing_cooldown_until = day + cooldown;
    }
    refresh_outstanding(state, firm_id);
    true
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
/// Updates each live firm's share cap, splits large firms, and lets AI firms
/// list when the evaluation day arrives.
///
/// Firms are visited in ascending id order. Does nothing on days that are
/// not an evaluation day, except refreshing share caps.
pub fn run_listing_day(state: &mut PlayState) {
    let mut ids: Vec<usize> = state.actors.firms.keys().copied().collect();
    ids.sort_unstable();
    for id in &ids {
        let Some(firm) = state.actors.firms.get(id) else { continue };
        if firm.is_dead() {
            continue;
        }
        let cap = share_cap_for_firm(state, firm);
        if let Some(firm) = state.actors.firms.get_mut(id) {
            firm.share_cap = cap;
        }
    }
    let eval = state.factuals.config.market.listing_eval_days.max(1);
    if state.turn % eval != 0 {
        return;
    }
    let median = median_wealth(state);
    let large_ratio = state.factuals.config.market.large_split_ratio;
    let min_age = state.factuals.config.market.listing_min_age_days;
    let min_size = state.factuals.config.market.listing_min_size_ratio;
    let retained = state.factuals.config.market.listing_retained_percent;
    for id in ids {
        let Some(firm) = state.actors.firms.get(&id) else { continue };
        if firm.is_dead() {
            continue;
        }
        let wealth = firm_wealth(firm, &state.market);
        let ratio = if median > 1e-9 { wealth / median } else { 0.0 };
        let total = firm.outstanding_shares() + firm.holding(share_id(id)).max(0.0);
        if !firm.share_split && ratio + 1e-9 >= large_ratio && firm.share_cap + 1e-9 >= total * LISTING_SPLIT {
            split_shares(state, id);
        }
        let Some(firm) = state.actors.firms.get(&id) else { continue };
        if firm.listed || state.player_firm == Some(id) {
            continue;
        }
        if firm.age < min_age {
            continue;
        }
        if firm.profit_avg.unwrap_or(0.0) <= 0.0 {
            continue;
        }
        let coin = state.market.principal().map(|c| firm.holding(c)).unwrap_or(0.0);
        let need = firm.reserve_target.max(0.0) + firm.line_fund.max(0.0);
        let short = if need > 0.0 { coin + 1e-9 < need } else { coin + 1e-9 < wealth * 0.10 };
        if !short {
            continue;
        }
        if ratio + 1e-9 < min_size {
            continue;
        }
        list_firm(state, id, retained);
    }
}

/// # Is Share Good
///
/// Whether `good` is a firm's share good, not the abstract share template.
pub fn is_firm_share_good(good: usize) -> bool {
    good > SHARE_BASE
}
