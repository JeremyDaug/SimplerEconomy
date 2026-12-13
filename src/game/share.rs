//! Firm shares.
//!
//! The abstract template is good [`SHARE_BASE`]. When a firm is founded,
//! a share good is created at `firm_id + SHARE_BASE`, tagged Share and
//! Auctioned, bulkless, and the shares are given to the owner.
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
use crate::game::market::Market;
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
    let shares = SHARES_PER_FIRM.max(1.0);
    let div = firm.budget.dividend / shares;
    let mut wealth = 0.0;
    for (&good, row) in &firm.property {
        wealth += row.quantity * market.price(good);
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
    pops: &mut std::collections::HashMap<usize, Pop>,
    firms: &std::collections::HashMap<usize, Firm>,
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

/// # Liquidate
///
/// Moves every good a dead firm holds to its shareholders, proportional
/// to shares. The last holder takes the remainder so nothing is lost.
/// Shares are zeroed. A firm with no shareholders is left as-is.
pub fn liquidate(firm: &mut Firm, _market: &Market, pops: &mut [Pop], _principal: usize) {
    let holders = share_holders(firm.id, pops);
    let outstanding: f64 = holders.iter().map(|(_, n)| n).sum();
    let share_good = share_id(firm.id);
    if outstanding >= 1.0 && !holders.is_empty() {
        let goods: Vec<(usize, f64)> = firm.property.iter().map(|(&g, r)| (g, r.quantity)).collect();
        for (good, qty) in goods {
            if qty <= 0.0 || good == share_good {
                continue;
            }
            let mut left = qty;
            for (i, (pop_id, shares)) in holders.iter().enumerate() {
                // Last holder takes the remainder so nothing is lost to rounding.
                let share = if i + 1 == holders.len() {
                    left
                } else {
                    (qty * shares / outstanding * 1000.0).ceil() / 1000.0
                };
                let give = share.min(left);
                if give > 0.0 {
                    if let Some(pop) = pops.iter_mut().find(|p| p.id == *pop_id) {
                        pop.property.entry(good).or_default().quantity += give;
                    }
                    left -= give;
                }
            }
        }
    }
    // Zero every holding of this firm's shares, holder or not.
    for pop in pops.iter_mut() {
        if let Some(row) = pop.property.get_mut(&share_good) {
            row.quantity = 0.0;
            row.fresh = 0.0;
        }
    }
    firm.property.clear();
    firm.shares_outstanding = 0.0;
    firm.dead = true;
}

/// # Reissue
///
/// Moves treasury shares back out, then mints up to the cap.
pub fn reissue(firm: &mut Firm, owner: &mut Pop) -> f64 {
    let room = (SHARES_PER_FIRM - firm.shares_outstanding).max(0.0).floor();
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
    use crate::game::firm::{Firm, FirmBudget, FirmPRow};
    use crate::game::market::{Market, OwnershipSubject};
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;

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
        firm.shares_outstanding = 10.0;
        market.issue_ownership(OwnershipSubject::Firm(1), 1, 1.0);
        (factuals, market, owner, firm)
    }

    #[test]
    fn dividend_pays_shareholders_from_profit() {
        let (factuals, market, mut owner, mut firm) = setup();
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
        let (mut factuals, market, mut owner, mut firm) = setup();
        // Second holder with 0 shares should get nothing.
        let other = Pop::new(2);
        firm.dead = true;
        firm.property.insert(2, FirmPRow::new().with_quantity(7.0)); // a good
        factuals.goods.insert(2, crate::game::good::Good {
            id: 2, name: "widget".into(), class: None, decay_rate: 0.0, wear_rate: 0.0,
            decay_result: Default::default(), mass: 1.0, volume: 0.0,
            tags: Default::default(), categories: Default::default(),
        });
        let mut pops = vec![owner, other];
        let coin_before = pops[0].holding(1);
        liquidate(&mut firm, &market, &mut pops, 1);
        // Owner had all shares, so they get the coin and the widget.
        assert!(pops[0].holding(1) > coin_before, "coin should move to the shareholder");
        assert!(pops[0].holding(2) > 0.0, "goods should move to the shareholder");
        assert_eq!(pops[0].holding(share_id(1)), 0.0, "shares should be zeroed");
        assert_eq!(firm.shares_outstanding, 0.0);
        assert!(firm.property.is_empty());
        // Nothing lost: 100 coin + 7 widget all went to the one holder.
        assert!((pops[0].holding(1) - coin_before - 100.0).abs() < 1e-6);
        assert!((pops[0].holding(2) - 7.0).abs() < 1e-6);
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
        // Reissue moves one treasury share back out.
        let n = reissue(&mut firm, &mut owner);
        assert_eq!(n, 1.0);
        assert_eq!(owner.holding(id), 1.0);
        assert_eq!(firm.shares_outstanding, 1.0);
        assert_eq!(firm.holding(id), 9.0);
    }
}
