//! Membership admission, share caps, and exit/death redemption for
//! membership-restricted firms (`Cooperative`, `Association`, `Trust`, `Guild`).
//!
//! Restricted shares never trade on open auctions. Members receive shares up to
//! `Firm::max_shares_per_member` via admission, and when a member exits or dies
//! its shares are redeemed back to the firm's treasury (updating
//! `shares_outstanding`) rather than leaking to non-member outsiders.

use crate::game::util::HashMap;

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::SHARE_BASE;
use crate::game::pop::Pop;
use crate::game::share::{abstract_share, ensure_abstract, round_coin, share_id};

/// Ensures the share good for `firm` exists in `factuals`.
pub fn ensure_share_good(factuals: &mut Factuals, firm_id: usize) -> usize {
    ensure_abstract(factuals);
    let id = share_id(firm_id);
    if !factuals.goods.contains_key(&id) {
        let mut share = abstract_share();
        share.id = id;
        share.name = format!("share of firm {}", firm_id);
        share.class = Some(SHARE_BASE);
        factuals.goods.insert(id, share);
    }
    id
}

/// Issues up to `requested_shares` whole membership shares of `group` to `pop`,
/// respecting `group.max_shares_per_member` (when `> 0`). Optionally transfers
/// `capital` of `coin` from `pop` to `group` (strictly conserving coin).
///
/// Returns `(shares_issued, coin_paid)`.
pub fn admit_member_pop(
    factuals: &mut Factuals,
    group: &mut Firm,
    pop: &mut Pop,
    requested_shares: f64,
    capital: f64,
    coin: Option<usize>,
) -> (f64, f64) {
    let sg = ensure_share_good(factuals, group.id);
    let current = pop.holding(sg);
    let room = if group.max_shares_per_member > 0.0 {
        (group.max_shares_per_member - current).max(0.0).floor()
    } else {
        requested_shares.max(0.0).floor()
    };
    let issue = requested_shares.max(0.0).floor().min(room);
    let treasury = group.property.get(&sg).map(|r| r.quantity).unwrap_or(0.0);
    let total = group.outstanding_shares() + treasury.max(0.0);
    let mint_room = (group.share_cap.floor() - total).max(0.0).floor();
    let issue = issue.min(treasury.floor() + mint_room);
    if issue < 1.0 {
        return (0.0, 0.0);
    }

    let mut paid = 0.0;
    if capital > 0.0 {
        if let Some(c) = coin {
            let want = round_coin(capital);
            if want > 0.0 {
                if pop.holding(c) + 1e-9 < want {
                    return (0.0, 0.0);
                }
                pop.pay_out(c, want);
                group.receive_good(c, want);
                paid = want;
            }
        }
    }

    let treasury = group.property.get(&sg).map(|r| r.quantity).unwrap_or(0.0);
    let from_treasury = issue.min(treasury).floor();
    if from_treasury > 0.0 {
        if let Some(row) = group.property.get_mut(&sg) {
            row.quantity = (row.quantity - from_treasury).max(0.0);
        }
    }
    let row = pop.property.entry(sg).or_default();
    row.quantity += issue;
    row.fresh += issue;
    group.shares_outstanding += issue;
    (issue, paid)
}

/// Issues up to `requested_shares` whole membership shares of `group` to `member`
/// firm, respecting `group.max_shares_per_member` (when `> 0`). Optionally
/// transfers `capital` of `coin` from `member` to `group` (strictly conserving coin).
///
/// Returns `(shares_issued, coin_paid)`.
pub fn admit_member_firm(
    factuals: &mut Factuals,
    group: &mut Firm,
    member: &mut Firm,
    requested_shares: f64,
    capital: f64,
    coin: Option<usize>,
) -> (f64, f64) {
    if group.id == member.id {
        return (0.0, 0.0);
    }
    let sg = ensure_share_good(factuals, group.id);
    let current = member.holding(sg);
    let room = if group.max_shares_per_member > 0.0 {
        (group.max_shares_per_member - current).max(0.0).floor()
    } else {
        requested_shares.max(0.0).floor()
    };
    let issue = requested_shares.max(0.0).floor().min(room);
    let treasury = group.property.get(&sg).map(|r| r.quantity).unwrap_or(0.0);
    let total = group.outstanding_shares() + treasury.max(0.0);
    let mint_room = (group.share_cap.floor() - total).max(0.0).floor();
    let issue = issue.min(treasury.floor() + mint_room);
    if issue < 1.0 {
        return (0.0, 0.0);
    }

    let mut paid = 0.0;
    if capital > 0.0 {
        if let Some(c) = coin {
            let want = round_coin(capital);
            if want > 0.0 {
                if member.holding(c) + 1e-9 < want {
                    return (0.0, 0.0);
                }
                let taken = member.release_good(c, want);
                if taken + 1e-9 < want {
                    if taken > 0.0 {
                        member.receive_good(c, taken);
                    }
                    return (0.0, 0.0);
                }
                group.receive_good(c, taken);
                paid = taken;
            }
        }
    }

    let treasury = group.property.get(&sg).map(|r| r.quantity).unwrap_or(0.0);
    let from_treasury = issue.min(treasury).floor();
    if from_treasury > 0.0 {
        if let Some(row) = group.property.get_mut(&sg) {
            row.quantity = (row.quantity - from_treasury).max(0.0);
        }
    }
    member.property.entry(sg).or_default().quantity += issue;
    group.shares_outstanding += issue;
    (issue, paid)
}

/// Redeems all membership shares of `group` held by `pop` back into `group`'s
/// treasury and lowers `group.shares_outstanding`.
pub fn redeem_member_pop(group: &mut Firm, pop: &mut Pop) -> f64 {
    let sg = share_id(group.id);
    let Some(row) = pop.property.get_mut(&sg) else {
        return 0.0;
    };
    let held = row.quantity;
    if held <= 1e-9 {
        return 0.0;
    }
    row.quantity = 0.0;
    row.fresh = 0.0;
    group.property.entry(sg).or_default().quantity += held;
    group.shares_outstanding = (group.shares_outstanding - held).max(0.0);
    held
}

/// Redeems all membership shares of `group` held by `member` firm back into
/// `group`'s treasury and lowers `group.shares_outstanding`.
pub fn redeem_member_firm(group: &mut Firm, member: &mut Firm) -> f64 {
    if group.id == member.id {
        return 0.0;
    }
    let sg = share_id(group.id);
    let held = member.holding(sg);
    if held <= 1e-9 {
        return 0.0;
    }
    let taken = member.release_good(sg, held);
    if taken <= 0.0 {
        return 0.0;
    }
    group.property.entry(sg).or_default().quantity += taken;
    group.shares_outstanding = (group.shares_outstanding - taken).max(0.0);
    taken
}

/// Redeems any membership-restricted shares held by `dying_firm` back into
/// each live restricted firm's treasury before liquidation distributes property
/// to `dying_firm`'s holders.
///
/// If a group firm ends up with zero outstanding shares (its last member died),
/// it is marked `dead = true` so it winds down cleanly on the same liquidation pass.
pub fn redeem_restricted_shares_of_firm(
    dying_firm: &mut Firm,
    live_firms: &mut HashMap<usize, Firm>,
) -> usize {
    let mut target_ids: Vec<usize> = live_firms
        .iter()
        .filter(|(id, f)| **id != dying_firm.id && !f.is_dead() && f.is_membership_restricted())
        .map(|(&id, _)| id)
        .collect();
    target_ids.sort_unstable();
    let mut redeemed_count = 0usize;
    for tid in target_ids {
        if let Some(group) = live_firms.get_mut(&tid) {
            let taken = redeem_member_firm(group, dying_firm);
            if taken > 0.0 {
                redeemed_count += 1;
                if group.shares_outstanding <= 1e-9 {
                    group.dead = true;
                }
            }
        }
    }
    redeemed_count
}

/// Caps the membership-restricted shares held by `holder` after it absorbed
/// another firm: for every live membership-restricted firm whose shares
/// `holder` now holds above that firm's `max_shares_per_member`, the excess is
/// redeemed back into the restricted firm's treasury and its
/// `shares_outstanding` is lowered by the same amount. No coin moves.
///
/// If a restricted firm ends up with zero outstanding shares it is marked dead.
/// Returns the total shares redeemed.
pub fn cap_restricted_shares_after_merge(
    holder_id: usize,
    firms: &mut HashMap<usize, Firm>,
) -> f64 {
    let mut targets: Vec<usize> = firms
        .iter()
        .filter(|(id, f)| **id != holder_id && !f.is_dead() && f.is_membership_restricted())
        .map(|(&id, _)| id)
        .collect();
    targets.sort_unstable();
    let mut redeemed = 0.0;
    for tid in targets {
        let (cap, sg) = {
            let g = &firms[&tid];
            (g.max_shares_per_member, share_id(tid))
        };
        if cap <= 0.0 {
            continue;
        }
        let held = firms.get(&holder_id).map(|h| h.holding(sg)).unwrap_or(0.0);
        let excess = held - cap;
        if excess <= 1e-9 {
            continue;
        }
        let taken = firms.get_mut(&holder_id).map(|h| h.release_good(sg, excess)).unwrap_or(0.0);
        if taken <= 0.0 {
            continue;
        }
        if let Some(group) = firms.get_mut(&tid) {
            group.property.entry(sg).or_default().quantity += taken;
            group.shares_outstanding = (group.shares_outstanding - taken).max(0.0);
            if group.shares_outstanding <= 1e-9 {
                group.dead = true;
            }
        }
        redeemed += taken;
    }
    redeemed
}
