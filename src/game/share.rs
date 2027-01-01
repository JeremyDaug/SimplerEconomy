//! Firm shares.
//!
//! The abstract template is good [`SHARE_BASE`]. When a firm is founded,
//! or a starting firm opens on the first day, a share good is created at
//! `firm_id + SHARE_BASE`, tagged Share and Auctioned, bulkless. The owner
//! takes one share and the rest sit in the firm's treasury.
//!
//! Every live firm keeps a holder: a pop or another firm holding its
//! shares, or a pop with an ownership row, see [`holders`]. A pop that
//! leaves hands its shares on first, and a dead firm's goods go to its
//! holders, see [`liquidate`].
//!
//! Three values, later:
//! - dividend stream (what was paid)
//! - liquidation value (equal share of the firm's wealth)
//! - market price (the auction trade price)
//!
//! Foreign companies are skipped for now.

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::{Good, GoodTag, SHARE_BASE, SHARES_PER_FIRM};
use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::pop::Pop;

/// # Ensure Abstract
pub fn ensure_abstract(factuals: &mut Factuals) {
    if factuals.goods.contains_key(&SHARE_BASE) {
        return;
    }
    factuals.goods.insert(SHARE_BASE, abstract_share());
}

/// The abstract share template.
pub fn abstract_share() -> Good {
    Good {
        id: SHARE_BASE,
        name: "share".into(),
        class: None,
        decay_rate: 0.0,
        wear_rate: 0.0,
        decay_result: Default::default(),
        mass: 0.0,
        volume: 0.0,
        tags: [GoodTag::Share, GoodTag::Auctioned].into_iter().collect(),
        categories: Default::default(),
        storage: Default::default(),
    }
}

/// Share good id for a firm.
pub fn share_id(firm_id: usize) -> usize {
    firm_id + SHARE_BASE
}

/// # Mint Firm Shares
pub fn mint_for_firm(factuals: &mut Factuals, firm: &mut Firm, owner: &mut Pop) -> usize {
    ensure_abstract(factuals);
    let id = share_id(firm.id);
    if !factuals.goods.contains_key(&id) {
        let mut share = abstract_share();
        share.id = id;
        share.name = format!("share of firm {}", firm.id);
        share.class = Some(SHARE_BASE);
        factuals.goods.insert(id, share);
    }
    let whole = SHARES_PER_FIRM.floor();
    // Owner starts with one share. The rest sit in treasury, so the firm
    // is private until it chooses to sell.
    let row = owner.property.entry(id).or_default();
    row.quantity += 1.0;
    row.produced += 1.0;
    row.fresh += 1.0;
    let treasury = (whole - 1.0).max(0.0);
    firm.property.entry(id).or_default().quantity += treasury;
    firm.shares_outstanding = 1.0;
    id
}

/// # Mint Firm Shares For Firm Owner
///
/// Mints `SHARES_PER_FIRM` whole shares of `child` and gives all of them to
/// `parent`, so `parent` owns 100% of `child` via live share units.
pub fn mint_for_firm_owner(factuals: &mut Factuals, child: &mut Firm, parent: &mut Firm) -> usize {
    ensure_abstract(factuals);
    let id = share_id(child.id);
    if !factuals.goods.contains_key(&id) {
        let mut share = abstract_share();
        share.id = id;
        share.name = format!("share of firm {}", child.id);
        share.class = Some(SHARE_BASE);
        factuals.goods.insert(id, share);
    }
    let whole = SHARES_PER_FIRM.floor().max(1.0);
    parent.property.entry(id).or_default().quantity += whole;
    child.shares_outstanding = whole;
    id
}

/// # Issue Shares For Capital
///
/// `investor` injects `capital` of `coin` into `target` in exchange for newly
/// issued whole shares priced at `share_price`. Uses `target`'s treasury shares
/// first and mints only up to the target's [`Firm::share_cap`]. Coin moves from
/// `investor` to `target` (strictly conserving coin). At the cap, minting
/// fails, but existing treasury shares can still be sold.
///
/// Returns `(shares_issued, capital_paid)`. Returns `(0.0, 0.0)` if inputs
/// are non-positive or `investor` cannot pay for at least one whole share.
pub fn issue_for_capital(
    factuals: &mut Factuals,
    target: &mut Firm,
    investor: &mut Firm,
    coin: usize,
    capital: f64,
    share_price: f64,
) -> (f64, f64) {
    if target.is_membership_restricted()
        || !(capital.is_finite() && capital > 0.0 && share_price.is_finite() && share_price > 0.0)
    {
        return (0.0, 0.0);
    }
    let affordable = investor.holding(coin).min(capital);
    let shares = (affordable / share_price).floor();
    if shares < 1.0 {
        return (0.0, 0.0);
    }
    let cost = round_coin(shares * share_price);
    if cost <= 0.0 || investor.holding(coin) + 1e-9 < cost {
        return (0.0, 0.0);
    }
    let paid = investor.release_good(coin, cost);
    if paid <= 0.0 {
        return (0.0, 0.0);
    }
    target.receive_good(coin, paid);

    ensure_abstract(factuals);
    let id = share_id(target.id);
    if !factuals.goods.contains_key(&id) {
        let mut share = abstract_share();
        share.id = id;
        share.name = format!("share of firm {}", target.id);
        share.class = Some(SHARE_BASE);
        factuals.goods.insert(id, share);
    }
    let treasury = target.property.get(&id).map(|r| r.quantity).unwrap_or(0.0);
    // Total shares are outstanding shares plus treasury. Minting cannot
    // push that total past the cap; treasury shares can still be sold.
    let total = target.outstanding_shares() + treasury.max(0.0);
    let mint_room = (target.share_cap.floor() - total).max(0.0).floor();
    let allowed = treasury.floor() + mint_room;
    let shares = shares.min(allowed);
    if shares < 1.0 {
        target.release_good(coin, paid);
        investor.receive_good(coin, paid);
        return (0.0, 0.0);
    }
    let cost = round_coin(shares * share_price);
    if cost + 1e-9 < paid {
        let refund = paid - cost;
        target.release_good(coin, refund);
        investor.receive_good(coin, refund);
    }
    let paid = paid.min(cost);
    let from_treasury = shares.min(treasury).floor();
    if from_treasury > 0.0 {
        if let Some(row) = target.property.get_mut(&id) {
            row.quantity = (row.quantity - from_treasury).max(0.0);
        }
    }
    investor.property.entry(id).or_default().quantity += shares;
    target.shares_outstanding += shares;
    (shares, paid)
}

/// Round a coin amount down to the nearest 0.001.
pub fn round_coin(amount: f64) -> f64 {
    (amount * 1000.0).floor() / 1000.0
}

/// Three-part value of one share.
#[derive(Debug, Clone, Copy, Default)]
pub struct ShareValue {
    pub dividend: f64,
    pub liquidation: f64,
    pub market: f64,
}

const W_DIV: f64 = 0.5;
const W_LIQ: f64 = 0.3;
const W_MKT: f64 = 0.2;

pub fn value_share(firm: &Firm, market: &Market, share_good: usize) -> ShareValue {
    let shares = firm.outstanding_shares().max(1.0);
    let div = firm.budget.dividend / shares;
    // Goods in id order, so the sum comes out the same each run.
    let mut goods: Vec<(usize, f64)> = firm.property.iter().map(|(&good, row)| (good, row.quantity)).collect();
    goods.sort_unstable_by_key(|(good, _)| *good);
    let mut wealth = 0.0;
    let own_share = share_id(firm.id);
    for (good, quantity) in goods {
        // Own treasury shares are not firm wealth.
        if good == own_share {
            continue;
        }
        wealth += quantity * market.price(good);
    }
    ShareValue {
        dividend: div * 30.0,
        liquidation: wealth / shares,
        market: market.price(share_good),
    }
}

pub fn blended(v: &ShareValue) -> f64 {
    W_DIV * v.dividend + W_LIQ * v.liquidation + W_MKT * v.market
}

pub fn note_share_values(
    market: &Market,
    factuals: &Factuals,
    pops: &mut crate::game::util::HashMap<usize, Pop>,
    firms: &crate::game::util::HashMap<usize, Firm>,
) {
    for firm in firms.values() {
        let id = share_id(firm.id);
        if !factuals.goods.contains_key(&id) {
            continue;
        }
        let v = value_share(firm, market, id);
        let blended_daily = blended(&v) / 30.0;
        for pop in pops.values_mut() {
            if pop.holding(id) >= 1.0 {
                let note = pop.auction_notes.entry(id).or_default();
                note.daily = note.daily + 0.25 * (blended_daily - note.daily);
                note.days = note.days.saturating_add(1);
            }
        }
    }
}

/// Who holds `firm`'s shares, and how many. Whole units only.
pub fn share_holders(firm_id: usize, pops: &[Pop]) -> Vec<(usize, f64)> {
    let id = share_id(firm_id);
    pops.iter()
        .filter_map(|pop| {
            let held = pop.holding(id).floor();
            (held >= 1.0).then_some((pop.id, held))
        })
        .collect()
}

pub fn shares_outstanding(firm_id: usize, pops: &[Pop]) -> f64 {
    share_holders(firm_id, pops).into_iter().map(|(_, n)| n).sum()
}

/// # Holders
///
/// Who holds firm `firm_id`, and how much.
///
/// Each pop in `pops` and each live firm in `firms` other than `firm_id`
/// that holds units of its share good is a holder, weighted by those
/// units. Each pop with an ownership row for the firm on `market` is a
/// holder too. When no one holds a share unit, a row's weight is its
/// fraction. Otherwise a pop with only a row weighs 0, so goods follow
/// the share units. The firm's own treasury is not a holder. Returns each
/// holder and its weight, pops before firms, each by id.
pub fn holders(
    firm_id: usize, pops: &HashMap<usize, Pop>, firms: &HashMap<usize, Firm>, market: &Market,
) -> Vec<(Actor, f64)> {
    let id = share_id(firm_id);
    let mut by_pop: Vec<(usize, f64)> = pops
        .values()
        .filter_map(|pop| {
            let held = pop.holding(id);
            (held > 1e-9).then_some((pop.id, held))
        })
        .collect();
    let mut by_firm: Vec<(usize, f64)> = firms
        .values()
        .filter(|firm| firm.id != firm_id && !firm.is_dead())
        .filter_map(|firm| {
            let held = firm.holding(id);
            (held > 1e-9).then_some((firm.id, held))
        })
        .collect();
    let units = !by_pop.is_empty() || !by_firm.is_empty();
    for pop in market.owners_of(OwnershipSubject::Firm(firm_id)) {
        if by_pop.iter().any(|(held, _)| *held == pop) {
            continue;
        }
        let weight = if units {
            0.0
        } else {
            market.ownership_of(OwnershipSubject::Firm(firm_id), Actor::Pop(pop))
        };
        by_pop.push((pop, weight));
    }
    let mut by_nation: Vec<(usize, f64)> = market
        .ownership
        .iter()
        .filter_map(|row| match row.holder {
            Actor::Nation(id) if row.subject == OwnershipSubject::Firm(firm_id) && row.fraction > 0.0 => {
                Some((id, if units { 0.0 } else { row.fraction }))
            }
            _ => None,
        })
        .collect();
    by_pop.sort_by_key(|(pop, _)| *pop);
    by_firm.sort_by_key(|(firm, _)| *firm);
    by_nation.sort_by_key(|(nation, _)| *nation);
    by_pop
        .into_iter()
        .map(|(pop, weight)| (Actor::Pop(pop), weight))
        .chain(by_firm.into_iter().map(|(firm, weight)| (Actor::Firm(firm), weight)))
        .chain(by_nation.into_iter().map(|(nation, weight)| (Actor::Nation(nation), weight)))
        .collect()
}

/// # Listed Outstanding Shares
///
/// Counts the shares held outside the treasury of every live listed firm,
/// in one pass over the pops, firms, and ownership rows.
///
/// Uses the same weights as [holders]: units when someone holds units,
/// otherwise ownership fractions. Returns firm id to outstanding shares.
pub fn listed_outstanding(pops: &HashMap<usize, Pop>, firms: &HashMap<usize, Firm>, market: &Market) -> std::collections::BTreeMap<usize, f64> {
    #[derive(Default)]
    struct Held {
        units: f64,
        any: bool,
        fallback: f64,
    }
    let mut held: std::collections::BTreeMap<usize, Held> = firms
        .values()
        .filter(|f| !f.is_dead() && f.is_listed())
        .map(|f| (f.id, Held::default()))
        .collect();
    if held.is_empty() {
        return std::collections::BTreeMap::new();
    }
    // Share units held by pops, in property and savings.
    for pop in pops.values() {
        let savings = pop.savings();
        for (&good, row) in &pop.property {
            if good < SHARE_BASE {
                continue;
            }
            if let Some(h) = held.get_mut(&(good - SHARE_BASE)) {
                let units = row.holding() + if savings.is_empty() { 0.0 } else { savings.get(&good).copied().unwrap_or(0.0) };
                if units > 1e-9 {
                    h.units += units;
                    h.any = true;
                }
            }
        }
        for (&good, &units) in savings {
            if good >= SHARE_BASE && units > 1e-9 && !pop.property.contains_key(&good) {
                if let Some(h) = held.get_mut(&(good - SHARE_BASE)) {
                    h.units += units;
                    h.any = true;
                }
            }
        }
    }
    // Share units held by other live firms.
    for firm in firms.values().filter(|f| !f.is_dead()) {
        for (&good, row) in &firm.property {
            if good < SHARE_BASE || good - SHARE_BASE == firm.id {
                continue;
            }
            let units = row.holding();
            if units > 1e-9 {
                if let Some(h) = held.get_mut(&(good - SHARE_BASE)) {
                    h.units += units;
                    h.any = true;
                }
            }
        }
    }
    // Ownership fractions count only for firms whose shares no one holds.
    for row in &market.ownership {
        let OwnershipSubject::Firm(id) = row.subject;
        if row.fraction > 0.0 && matches!(row.holder, Actor::Pop(_) | Actor::Nation(_)) {
            if let Some(h) = held.get_mut(&id) {
                if !h.any {
                    h.fallback += row.fraction;
                }
            }
        }
    }
    held.into_iter().map(|(id, h)| (id, if h.any { h.units } else { h.fallback })).collect()
}

/// # Give To
///
/// Adds `units` of `good` to `holder`'s property.
///
/// A firm given its own share good takes it into treasury, so its
/// outstanding count falls by the same units. A holder missing from `pops`
/// or `firms` takes nothing. Returns whether the units landed.
fn give_to(
    holder: Actor, good: usize, units: f64, pops: &mut HashMap<usize, Pop>, firms: &mut HashMap<usize, Firm>,
) -> bool {
    match holder {
        Actor::Pop(id) => match pops.get_mut(&id) {
            Some(pop) => {
                pop.property.entry(good).or_default().quantity += units;
                true
            }
            None => false,
        },
        Actor::Firm(id) => match firms.get_mut(&id) {
            Some(firm) => {
                firm.property.entry(good).or_default().quantity += units;
                if good == share_id(id) {
                    firm.shares_outstanding = (firm.shares_outstanding - units).max(0.0);
                }
                true
            }
            None => false,
        },
        _ => false,
    }
}

/// # Liquidate
///
/// Moves every good a dead firm holds to its holders, then retires its
/// shares.
///
/// `firms` does not hold `firm`. The holders are [`holders`], and each
/// good is split by their weights, so shares the firm held in other firms
/// pass on like any good. The last holder with weight takes the remainder
/// so nothing is lost to rounding. With no holder, or none with weight,
/// pop `heir` takes it all. Every unit of the firm's own share good, held
/// by a pop, by a firm, or in its treasury, is zeroed. The firm is left
/// dead with no property and nothing outstanding. Returns the goods no one
/// took, by good, lowest id first. The caller books their coin.
pub fn liquidate(
    firm: &mut Firm, market: &Market, pops: &mut HashMap<usize, Pop>, firms: &mut HashMap<usize, Firm>,
    heir: Option<usize>,
) -> Vec<(usize, f64)> {
    debug_assert!(!firms.contains_key(&firm.id), "the dying firm is out of firms");
    // Redeem any membership-restricted shares held by this dying firm back into
    // each live restricted firm's treasury before distributing remaining property.
    crate::game::membership::redeem_restricted_shares_of_firm(firm, firms);
    let share_good = share_id(firm.id);
    let mut takers: Vec<(Actor, f64)> =
        holders(firm.id, pops, firms, market).into_iter().filter(|(_, weight)| *weight > 0.0).collect();
    if takers.is_empty() {
        if let Some(heir) = heir.filter(|heir| pops.contains_key(heir)) {
            takers.push((Actor::Pop(heir), 1.0));
        }
    }
    let total: f64 = takers.iter().map(|(_, weight)| weight).sum();
    let mut goods: Vec<(usize, f64)> = firm
        .property
        .iter()
        .filter(|(good, row)| **good != share_good && row.quantity > 0.0)
        .map(|(&good, row)| (good, row.quantity))
        .collect();
    goods.sort_by_key(|(good, _)| *good);
    let mut left_over = Vec::new();
    for (good, qty) in goods {
        let mut left = qty;
        for (index, (holder, weight)) in takers.iter().enumerate() {
            let part = if index + 1 == takers.len() { left } else { (qty * weight / total).min(left) };
            if part > 0.0 && give_to(*holder, good, part, pops, firms) {
                left -= part;
            }
        }
        if left > 0.0 {
            left_over.push((good, left));
        }
    }
    for pop in pops.values_mut() {
        if let Some(row) = pop.property.get_mut(&share_good) {
            row.quantity = 0.0;
            row.fresh = 0.0;
        }
    }
    for other in firms.values_mut() {
        if let Some(row) = other.property.get_mut(&share_good) {
            row.quantity = 0.0;
        }
    }
    firm.property.clear();
    firm.shares_outstanding = 0.0;
    firm.dead = true;
    left_over
}

/// # Reissue
///
/// Moves treasury shares back out, then mints up to the firm's share cap.
pub fn reissue(firm: &mut Firm, owner: &mut Pop) -> f64 {
    let room = (firm.share_cap.floor() - firm.outstanding_shares()).max(0.0).floor();
    if room < 1.0 {
        return 0.0;
    }
    let id = share_id(firm.id);
    let treasury = firm.property.get(&id).map(|r| r.quantity).unwrap_or(0.0);
    let from_treasury = room.min(treasury).floor();
    if from_treasury > 0.0 {
        if let Some(row) = firm.property.get_mut(&id) {
            row.quantity -= from_treasury;
        }
    }
    let mint = room - from_treasury;
    let row = owner.property.entry(id).or_default();
    row.quantity += from_treasury + mint;
    if mint > 0.0 {
        row.produced += mint;
        row.fresh += mint;
    }
    firm.shares_outstanding += room;
    room
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::firm::{Firm, FirmPRow};
    use crate::game::market::{Market, OwnershipSubject};
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;
    use crate::game::util::HashMap;

    fn setup() -> (Factuals, Market, Pop, Firm) {
        let mut factuals = Factuals::new();
        ensure_abstract(&mut factuals);
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(1, 1.0);
        let mut owner = Pop::new(1);
        owner.property.insert(1, PopPRow::new(10.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        mint_for_firm(&mut factuals, &mut firm, &mut owner);
        market.issue_ownership(OwnershipSubject::Firm(1), 1, 1.0);
        (factuals, market, owner, firm)
    }

    #[test]
    fn dividend_pays_shareholders_from_profit() {
        let (factuals, market, owner, mut firm) = setup();
        // Firm sold 20 worth, no costs. Profit is 20.
        firm.budget.sold_value = 20.0;
        let mut pops = vec![owner];
        let mut firms = vec![firm];
        let before = pops[0].holding(1);
        market.pay_owners(&factuals, &mut pops, &mut firms);
        let after = pops[0].holding(1);
        // Owner holds all 10 shares, so they get the profit dividend.
        assert!(after > before, "owner should receive a dividend, {before} -> {after}");
        assert!(firms[0].budget.dividend > 0.0, "firm should record the dividend");
    }

    #[test]
    fn liquidation_splits_goods_and_zeros_shares() {
        let (mut factuals, market, owner, mut firm) = setup();
        // Second pop with 0 shares gets nothing.
        let other = Pop::new(2);
        firm.dead = true;
        firm.property.insert(2, FirmPRow::new().with_quantity(7.0)); // a good
        factuals.goods.insert(2, crate::game::good::Good {
            id: 2, name: "widget".into(), class: None, decay_rate: 0.0, wear_rate: 0.0,
            decay_result: Default::default(), mass: 1.0, volume: 0.0,
            tags: Default::default(), categories: Default::default(), storage: Default::default(),
        });
        let mut pops: HashMap<usize, Pop> = [(1, owner), (2, other)].into_iter().collect();
        let mut firms = HashMap::default();
        let coin_before = pops[&1].holding(1);
        let left = liquidate(&mut firm, &market, &mut pops, &mut firms, Some(2));
        assert!(left.is_empty(), "{left:?}");
        // Owner had all shares, so they get the coin and the widget.
        assert_eq!(pops[&1].holding(share_id(1)), 0.0, "shares should be zeroed");
        assert_eq!(firm.shares_outstanding, 0.0);
        assert!(firm.property.is_empty());
        // Nothing lost: 100 coin + 7 widget all went to the one holder.
        assert!((pops[&1].holding(1) - coin_before - 100.0).abs() < 1e-6);
        assert!((pops[&1].holding(2) - 7.0).abs() < 1e-6);
        assert_eq!(pops[&2].holding(1), 0.0);
    }

    #[test]
    fn liquidate_a_firm_without_losing_coin() {
        // Pop 1 holds 1 share and firm 2 holds 3, so the 100 coin splits
        // 25 and 75, and firm 2's shares of firm 1 leave its property.
        let (_factuals, market, owner, mut firm) = setup();
        let id = share_id(1);
        firm.property.get_mut(&id).expect("treasury").quantity -= 3.0;
        let mut holder = Firm::new(2, "holding".into());
        holder.property.insert(id, FirmPRow::new().with_quantity(3.0));
        let mut pops: HashMap<usize, Pop> = [(1, owner)].into_iter().collect();
        let mut firms: HashMap<usize, Firm> = [(2, holder)].into_iter().collect();
        let held = |pops: &HashMap<usize, Pop>, firms: &HashMap<usize, Firm>, firm: &Firm| {
            pops.values().map(|pop| pop.holding(1)).sum::<f64>()
                + firms.values().map(|firm| firm.holding(1)).sum::<f64>()
                + firm.holding(1)
        };
        let before = held(&pops, &firms, &firm);
        firm.dead = true;
        let left = liquidate(&mut firm, &market, &mut pops, &mut firms, None);
        assert!(left.is_empty(), "{left:?}");
        assert!((held(&pops, &firms, &firm) - before).abs() < 1e-9);
        assert!((pops[&1].holding(1) - 10.0 - 25.0).abs() < 1e-9);
        assert!((firms[&2].holding(1) - 75.0).abs() < 1e-9);
        assert_eq!(firms[&2].holding(id), 0.0);
        // With no holder the heir takes it all, and with no heir the coin
        // comes back for the caller to book.
        let (_factuals, mut market, _owner, mut firm) = setup();
        market.release_ownership(1, &[1]);
        let mut pops: HashMap<usize, Pop> = [(2, Pop::new(2))].into_iter().collect();
        let mut empty = HashMap::default();
        let left = liquidate(&mut firm, &market, &mut pops, &mut empty, Some(2));
        assert!(left.is_empty(), "{left:?}");
        assert!((pops[&2].holding(1) - 100.0).abs() < 1e-9);
        let (_factuals, mut market, _owner, mut firm) = setup();
        market.release_ownership(1, &[1]);
        let mut none = HashMap::default();
        let left = liquidate(&mut firm, &market, &mut none, &mut empty, None);
        assert_eq!(left, vec![(1, 100.0)]);
    }

    #[test]
    fn count_pops_firms_and_ownership_rows_as_holders() {
        let (_factuals, mut market, owner, _firm) = setup();
        let mut pops: HashMap<usize, Pop> = [(1, owner)].into_iter().collect();
        let mut firms = HashMap::default();
        assert_eq!(holders(1, &pops, &firms, &market), vec![(Actor::Pop(1), 1.0)]);
        // A row alone still holds the firm.
        pops.get_mut(&1).expect("owner").property.remove(&share_id(1));
        assert_eq!(holders(1, &pops, &firms, &market), vec![(Actor::Pop(1), 1.0)]);
        market.release_ownership(1, &[1]);
        assert!(holders(1, &pops, &firms, &market).is_empty());
        // So does another firm with its shares.
        let mut holder = Firm::new(2, "holding".into());
        holder.property.insert(share_id(1), FirmPRow::new().with_quantity(2.0));
        firms.insert(2, holder);
        assert_eq!(holders(1, &pops, &firms, &market), vec![(Actor::Firm(2), 2.0)]);
    }

    #[test]
    fn buyback_stores_treasury_and_drops_outstanding() {
        let (_factuals, _market, mut owner, mut firm) = setup();
        // Simulate the auction buyback result.
        let id = share_id(1);
        owner.property.get_mut(&id).unwrap().quantity -= 1.0;
        firm.shares_outstanding -= 1.0;
        firm.property.entry(id).or_default().quantity += 1.0;
        assert_eq!(owner.holding(id), 0.0);
        assert_eq!(firm.shares_outstanding, 0.0);
        assert_eq!(firm.holding(id), 10.0);
        // Reissue moves treasury back out up to the cap.
        let n = reissue(&mut firm, &mut owner);
        assert_eq!(n, 10.0);
        assert_eq!(owner.holding(id), 10.0);
        assert_eq!(firm.shares_outstanding, 10.0);
        assert_eq!(firm.holding(id), 0.0);
    }

    #[test]
    fn pay_owners_pays_firm_shareholder_and_respects_draw_toggle() {
        let (mut factuals, market, owner, mut parent) = setup();
        let mut child = Firm::new(2, "sub".into());
        child.property.insert(1, FirmPRow::new().with_quantity(100.0));
        mint_for_firm_owner(&mut factuals, &mut child, &mut parent);
        assert_eq!(parent.holding(share_id(2)), SHARES_PER_FIRM);
        assert_eq!(child.shares_outstanding, SHARES_PER_FIRM);

        // Child earned profit 20. Parent draws dividends by default.
        child.budget.sold_value = 20.0;
        let mut pops = vec![owner];
        let mut firms = vec![parent, child];
        let parent_before = firms[0].holding(1);
        market.pay_owners(&factuals, &mut pops, &mut firms);
        let parent_after = firms[0].holding(1);
        assert!(parent_after > parent_before, "parent firm should receive dividend");
        assert!(firms[0].budget.dividend_income > 0.0, "parent should book dividend_income");
        assert!(firms[1].budget.dividend > 0.0, "child should book dividend paid");

        // Now turn off draw_subfirm_dividends on parent: child retains its earnings.
        firms[0].draw_subfirm_dividends = false;
        firms[1].budget.sold_value = 20.0;
        let parent_coin_before = firms[0].holding(1);
        let child_coin_before = firms[1].holding(1);
        market.pay_owners(&factuals, &mut pops, &mut firms);
        assert_eq!(firms[0].holding(1), parent_coin_before, "parent with draw off takes no dividend");
        assert_eq!(firms[1].holding(1), child_coin_before, "child retains earnings when parent draw is off");
    }

    #[test]
    fn issue_for_capital_sells_treasury_and_does_not_mint_past_cap() {
        let (mut factuals, _market, _owner, mut target) = setup();
        let mut investor = Firm::new(2, "investor".into());
        investor.property.insert(1, FirmPRow::new().with_quantity(500.0));
        let before_total = target.holding(1) + investor.holding(1);

        // Target has 1 outstanding, 9 in treasury, cap 10. A request for 12
        // shares sells the 9 treasury shares and mints none past the cap.
        let (issued, paid) = issue_for_capital(&mut factuals, &mut target, &mut investor, 1, 120.0, 10.0);
        assert_eq!(issued, 9.0);
        assert!((paid - 90.0).abs() < 1e-9);
        assert_eq!(target.shares_outstanding, 10.0);
        assert_eq!(target.holding(share_id(1)), 0.0);
        assert_eq!(investor.holding(share_id(1)), 9.0);
        assert!(((target.holding(1) + investor.holding(1)) - before_total).abs() < 1e-9);
    }
}
