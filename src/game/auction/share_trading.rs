//! Daily trading of listed firm shares.

use rand::RngCore;
use rand::seq::SliceRandom;

use super::{CENTER_PULL, UNREASONABLE_MULT, AuctionAsk, AuctionBid, AuctionIntent, sell_target, transfer, actor_id};
use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::SHARE_BASE;
use crate::game::market::{Market, SimEvent};
use crate::game::pop::Pop;
use crate::game::util::FixedHashMap;

/// Tech feature that lets AI holders sell shares on need or gain and trade
/// a fraction of a holding in one day.
pub const SHARE_TRADING_FEATURE: &str = "share:active_trading";

/// # Is Share Trading Open
///
/// Whether `good` is the share of a firm and the share-trading feature is
/// known to `market`, the issuer in `firms`, or `actor`. Returns that check.
pub(crate) fn is_share_trading_open(
    market: &Market,
    factuals: &Factuals,
    issuer: Option<&Firm>,
    actor: Option<&Firm>,
    good: usize,
) -> bool {
    if good <= SHARE_BASE || !factuals.get_good(good).is_some_and(|g| g.is_share()) {
        return false;
    }
    let mut holders = vec![market.get_tech_state()];
    if let Some(f) = issuer {
        holders.push(f.get_tech_state());
    }
    if let Some(f) = actor {
        holders.push(f.get_tech_state());
    }
    factuals.get_tech_tree().is_feature_open(SHARE_TRADING_FEATURE, &holders)
}

/// # Share Sale Target
///
/// Picks the auction good an actor would sell from `holdings`, leaving out
/// shares that are not listed and the currency. `target` is the value the
/// actor keeps. Returns the chosen good, or None.
pub(crate) fn sale_target(
    market: &Market,
    mut holdings: Vec<(usize, f64)>,
    listed: &crate::game::util::HashSet<usize>,
    target: f64,
) -> Option<usize> {
    holdings.retain(|(g, _)| {
        market.principal() != Some(*g) && (*g <= SHARE_BASE || listed.contains(g))
    });
    let prices: Vec<(usize, f64)> = holdings.iter().map(|&(g, _)| (g, market.price(g))).collect();
    sell_target(&holdings, &prices, target)
}

/// # Adjust Share Intent
///
/// Changes an AI actor's share `intent` for the day.
///
/// `price` is the market price, `daily` the actor's daily value and
/// `horizon` its days of that value; their product, slightly pulled toward
/// the market, is the actor's valuation. `cash_reserve` is the coin the
/// actor needs, or 0 to use a fraction of the valuation. A chosen sale or a
/// price above the valuation withdraws the bid and asks at the valuation.
/// A cash-short holder asks below its valuation, by a discount that grows
/// with the shortage up to the configured maximum. Returns the changed intent.
pub(crate) fn adjust_intent(
    mut intent: AuctionIntent,
    factuals: &Factuals,
    price: f64,
    daily: f64,
    horizon: f64,
    held: f64,
    coin: f64,
    cash_reserve: f64,
    selling: bool,
) -> AuctionIntent {
    if held < 1.0 {
        return intent;
    }
    let cfg = &factuals.config.market;
    let tick = cfg.price_tick;
    let raw = (daily * horizon).max(tick);
    let valuation = raw + CENTER_PULL * (price - raw);
    let Some(mut ask) = intent.reasonable_ask else { return intent; };
    let take_profit = price > valuation * (1.0 + cfg.share_take_profit_ratio);
    if selling || take_profit {
        intent.bid = None;
        ask = ask.min(valuation.max(tick));
    }
    let reserve = if cash_reserve > 0.0 {
        cash_reserve
    } else {
        valuation * cfg.share_cash_reserve_ratio
    };
    if reserve > 0.0 && coin < reserve {
        let shortage = (1.0 - coin.max(0.0) / reserve).clamp(0.0, 1.0);
        let discounted = (valuation * (1.0 - cfg.share_cash_discount_ratio * shortage)).max(tick);
        intent.bid = None;
        ask = ask.min(discounted);
    }
    intent.reasonable_ask = Some(ask);
    if intent.unreasonable_ask.is_some() {
        intent.unreasonable_ask = Some(ask * UNREASONABLE_MULT);
    }
    intent
}

/// # Share Lot
///
/// Whole units that are `ratio` of `units`. At least one whole unit when
/// one is available, and never more than the whole units available.
pub(crate) fn share_lot(units: f64, ratio: f64) -> f64 {
    if !(units >= 1.0) || !(ratio > 0.0) {
        return 0.0;
    }
    (units * ratio + 1e-9).floor().max(1.0).min(units.floor())
}

/// One actor's state at the start of a share auction.
struct ActorState {
    held: f64,
    coin: f64,
    controlled: bool,
}

/// # Size Share Orders
///
/// Sets the units of each bid and ask for share `good`. An AI seller offers
/// the configured fraction of its holding. An AI buyer bids for that
/// fraction of all the issuer's shares, limited beyond the first unit by the
/// fraction of its coin it spends. An acquiring firm stops at its controlling
/// stake. Controlled actors keep one unit. Changes `bids` and `asks`.
pub(crate) fn size_orders(
    market: &Market,
    factuals: &Factuals,
    pops: &[Pop],
    firms: &[Firm],
    good: usize,
    bids: &mut [AuctionBid],
    asks: &mut [AuctionAsk],
) {
    let cfg = &factuals.config.market;
    let principal = market.principal();
    let issuer = firms.iter().find(|f| crate::game::share::share_id(f.id) == good);
    let company = issuer
        .map(|f| f.outstanding_shares() + f.holding(good))
        .unwrap_or(0.0);
    let mut states: FixedHashMap<Actor, ActorState> = FixedHashMap::default();
    for pop in pops {
        states.insert(Actor::Pop(pop.id), ActorState {
            held: pop.holding(good),
            coin: principal.map(|c| pop.holding(c)).unwrap_or(0.0),
            controlled: pop.is_controlled(),
        });
    }
    for firm in firms {
        states.insert(Actor::Firm(firm.id), ActorState {
            held: firm.holding(good),
            coin: principal.map(|c| firm.holding(c)).unwrap_or(0.0),
            controlled: firm.is_controlled(),
        });
    }
    for ask in asks.iter_mut() {
        if let Some(s) = states.get(&ask.actor) {
            if !s.controlled && s.held >= 1.0 {
                ask.amount = share_lot(s.held, cfg.share_daily_trade_ratio);
            }
        }
    }
    let firm_index: FixedHashMap<usize, &Firm> = firms.iter().map(|f| (f.id, f)).collect();
    for bid in bids.iter_mut() {
        let Some(s) = states.get(&bid.actor) else { continue; };
        if s.controlled {
            continue;
        }
        let wanted = share_lot(company.max(s.held), cfg.share_daily_trade_ratio).max(1.0);
        let budget = if bid.price > 0.0 {
            (s.coin.max(0.0) * cfg.share_buy_cash_ratio / bid.price).floor().max(1.0)
        } else {
            1.0
        };
        let affordable = if bid.price > 0.0 {
            ((s.coin.max(0.0) + 1e-9) / bid.price).floor().max(1.0)
        } else {
            1.0
        };
        let mut amount = wanted.min(budget).min(affordable).max(1.0);
        if let (Actor::Firm(id), Some(target)) = (bid.actor, issuer) {
            if let Some(firm) = firm_index.get(&id) {
                if id != target.id && firm.is_acquiring(target.id) {
                    let cap = (target.outstanding_shares().max(crate::game::good::SHARES_PER_FIRM) * 0.67).ceil();
                    if s.held + 1e-9 < cap {
                        amount = amount.min((cap - s.held).ceil().max(1.0));
                    }
                }
            }
        }
        bid.amount = amount;
    }
}

/// # Actor Holding
///
/// Units of `good` that `actor` holds among `pops` and `firms`. Returns 0
/// for any other actor.
fn actor_holding(pops: &[Pop], firms: &[Firm], actor: Actor, good: usize) -> f64 {
    match actor {
        Actor::Pop(id) => pops.iter().find(|p| p.id == id).map(|p| p.holding(good)).unwrap_or(0.0),
        Actor::Firm(id) => firms.iter().find(|f| f.id == id).map(|f| f.holding(good)).unwrap_or(0.0),
        _ => 0.0,
    }
}

/// # Clear Share Bid
///
/// Fills as many units of `bid` as `asks` and the buyer's coin allow, at
/// the bid price. Both asks of one seller draw from the same daily amount.
/// Returns the units traded and adds each trade to `market`.
pub(crate) fn clear_bid(
    market: &mut Market,
    pops: &mut [Pop],
    firms: &mut [Firm],
    good: usize,
    bid: &AuctionBid,
    asks: &mut [AuctionAsk],
    rng: &mut dyn RngCore,
) -> f64 {
    let Some(principal) = market.principal() else { return 0.0; };
    let mut filled = 0.0;
    while filled < bid.amount {
        let mut candidates: Vec<usize> = asks
            .iter()
            .enumerate()
            .filter(|(_, ask)| {
                ask.amount >= 1.0
                    && ask.actor != bid.actor
                    && bid.price + 1e-9 >= ask.price
            })
            .map(|(i, _)| i)
            .collect();
        if candidates.is_empty() {
            break;
        }
        candidates.shuffle(rng);
        let pick = candidates
            .iter()
            .copied()
            .max_by(|&i, &j| {
                let ai = market.relations.affinity(bid.actor, asks[i].actor);
                let aj = market.relations.affinity(bid.actor, asks[j].actor);
                ai.total_cmp(&aj)
            })
            .unwrap_or(candidates[0]);
        let seller = asks[pick].actor;
        let price = bid.price;
        if transfer(pops, firms, Some(principal), bid.actor, seller, good, price) {
            filled += 1.0;
            for ask in asks.iter_mut() {
                if ask.actor == seller {
                    ask.amount = (ask.amount - 1.0).max(0.0);
                }
            }
            market.record_event(SimEvent::Trade {
                buyer: actor_id(bid.actor),
                buyer_firm: matches!(bid.actor, Actor::Firm(_)),
                seller: actor_id(seller),
                seller_firm: matches!(seller, Actor::Firm(_)),
                good,
                money: price,
            });
        } else if actor_holding(pops, firms, bid.actor, principal) + 1e-9 >= price
            && actor_holding(pops, firms, seller, good) + 1e-9 < 1.0
        {
            for ask in asks.iter_mut() {
                if ask.actor == seller {
                    ask.amount = 0.0;
                }
            }
        } else {
            break;
        }
    }
    filled
}

#[cfg(test)]
mod tests;
