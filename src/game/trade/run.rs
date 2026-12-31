//! The trade phase itself: local merchants first, then the foreign trader.

use std::collections::{BTreeMap};
use crate::game::util::{HashMap, HashSet};

use crate::game::actor::Actor;
use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::{Pop, SellOffer, ShopBook};

use super::phase::{offer_available, offer_price, Candidate, Phase};
use super::*;

/// # Run Trade Phase
///
/// Runs one day of trade across the border, in the market day after the
/// offers are posted and the nation has bought early.
///
/// With no [`Market::external`], no principal currency, or no
/// [`PORT_HANDLING`] good, nothing happens. Otherwise, for each good the
/// external market prices that [`is_tradeable`], is not banned and has a local
/// price, the band is built from the nation's tariffs and the cheapest port
/// handling posted, see [`PriceBand`]. A local price over the import edge,
/// or under the export edge, is a chance to trade, and its size is the
/// good's recent depth (the larger of what was sought on average and what
/// traded) scaled by how far outside the band the price is, at least one
/// unit. An export also takes at most half of what is on offer.
///
/// Chances are worked best gap first. First every local merchant, lowest id
/// first, takes what it can, then the foreign trader fills what is left, see
/// [`Merchant`]. Port handling wanted past the docks' supply is booked on
/// `book` as sought and wanted, so the price and founding see the demand.
/// Merchants that traded nothing and hold nothing for
/// [`ExternalMarket::merchant_idle_days`] days are marked dead. Last the
/// external prices step one day, see [`ExternalMarket::step_prices`]. The
/// day's border coin is on [`ExternalMarket::today`], for the caller to book
/// on the ledger.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_trade_phase(
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    offers: &mut Vec<SellOffer>,
    nation: Option<&mut Nation>,
    banned: &HashSet<usize>,
    sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    book: &mut ShopBook,
) {
    let Some(mut ext) = market.external.take() else {
        return;
    };
    let nation_id = nation.as_deref().map(|n| n.id);
    let Some(coin) = market.principal() else {
        market.external = Some(ext);
        return;
    };
    if !factuals.goods.contains_key(&PORT_HANDLING) {
        market.external = Some(ext);
        return;
    }
    if ext.days > ext.imbalance_days {
        ext.update_trade_imbalance(ext.today.border_in_total(), ext.today.border_out_total());
        ext.imbalance_days = ext.days;
    }
    ext.today = TradeDayStats::default();
    ext.opportunities.clear();
    // Merchants hold unsold imports from yesterday: list them again, and let a
    // stuck ask drift down so old stock clears.
    for firm in firms.iter_mut() {
        if firm.is_dead() || !firm.is_local_border_merchant() {
            continue;
        }
        let mut goods: Vec<usize> = firm.property.keys().copied().collect();
        goods.sort_unstable();
        for good in goods {
            if good == TIME || good == PORT_HANDLING || market.currencies.contains(&good) || !is_tradeable(factuals, market, good) {
                continue;
            }
            let held = firm.property.get(&good).map(|row| row.available()).unwrap_or(0.0);
            if held >= 1.0 {
                if let Some(floor) = firm.deal.ask_floor.get_mut(&good) {
                    *floor = (*floor * FLOOR_DECAY).max(MIN_PRICE);
                }
                // One offer per seller and good: a second listing would let buyers take
                // more than the seller holds, since a sale lowers only the first offer.
                match offers.iter().position(|o| o.seller == Actor::Firm(firm.id) && o.good == good) {
                    Some(at) => offers[at].amount = offers[at].amount.max(held),
                    None => offers.push(SellOffer { seller: Actor::Firm(firm.id), good, amount: held }),
                }
            }
        }
    }
    // Asks first, so every purchase below meets the day's real asks.
    market.post_asks(factuals, pops, firms, offers);
    let handling_supply_before: f64 = offers
        .iter()
        .filter(|offer| offer.good == PORT_HANDLING && offer.amount > 0.0)
        .map(|offer| offer_available(offer, pops, firms))
        .sum();
    let handling_price = offers
        .iter()
        .filter(|offer| offer.good == PORT_HANDLING && offer.amount > 0.0)
        .map(|offer| offer_price(market, offer))
        .fold(f64::INFINITY, f64::min);
    let handling_price = if handling_price.is_finite() { handling_price } else { market.price(PORT_HANDLING) };
    // Work out the day's chances to trade.
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut wanted_handling = 0.0;
    let good_ids: Vec<usize> = ext.goods.keys().copied().collect();
    for good in good_ids {
        if banned.contains(&good) || !is_tradeable(factuals, market, good) || market.stored_amv(good).is_none() {
            continue;
        }
        let Some(row) = factuals.get_good(good) else {
            continue;
        };
        let local_price = market.price(good);
        let (import_tariff, export_tariff) = nation.as_deref().map_or((0.0, 0.0), |n| n.tariff_rates(good, &row.categories));
        // An empty treasury pays nothing, so no one counts on a subvention then.
        let (import_subvention, export_subvention) = nation
            .as_deref()
            .filter(|n| n.holding(coin) > 0.0)
            .map_or((0.0, 0.0), |n| n.subvention_rates(good, &row.categories));
        let Some(band) = ext.band_with_subvention(
            good,
            import_tariff,
            export_tariff,
            import_subvention,
            export_subvention,
            handling_price,
            row.bulk(),
        ) else {
            continue;
        };
        let depth = market.goods.get(&good).map_or(1.0, |m| m.sought_avg.max(m.volume)).max(1.0);
        let margin = 1.0 + ext.min_margin;
        if local_price > band.import_cost * margin && band.import_cost > 0.0 {
            let gap = local_price / band.import_cost - 1.0;
            let units = (depth * (gap / GAP_FULL).min(1.0)).floor().max(1.0);
            let op = Opportunity { good, direction: TradeDirection::Import, gap, local_price, band, units };
            wanted_handling += units * band.handling_units;
            candidates.push(Candidate { op, left: units });
        } else if band.export_net > 0.0 && local_price * margin < band.export_net {
            let gap = band.export_net / local_price - 1.0;
            let on_offer: f64 = offers
                .iter()
                .filter(|offer| offer.good == good && !matches!(offer.seller, Actor::Firm(id) if firms.iter().any(|f| f.id == id && f.is_border_merchant())))
                .map(|offer| offer.amount)
                .sum();
            let units = (depth * (gap / GAP_FULL).min(1.0)).min(on_offer * EXPORT_SHARE).floor();
            let op = Opportunity { good, direction: TradeDirection::Export, gap, local_price, band, units };
            if units >= 1.0 {
                wanted_handling += units * band.handling_units;
                candidates.push(Candidate { op, left: units });
            }
            ext.opportunities.push(op);
            continue;
        } else {
            continue;
        }
        let op = candidates.last().expect("pushed").op;
        ext.opportunities.push(op);
    }
    candidates.sort_by(|a, b| {
        b.op.gap.partial_cmp(&a.op.gap).unwrap_or(std::cmp::Ordering::Equal).then(a.op.good.cmp(&b.op.good))
    });
    ext.opportunities.sort_by(|a, b| {
        b.gap.partial_cmp(&a.gap).unwrap_or(std::cmp::Ordering::Equal).then(a.good.cmp(&b.good))
    });
    // The most any trade today could pay per unit of handling, before the fee:
    // half the best gross margin per unit of handling, over every good with a
    // positive one. It is what keeps a runaway price visible when the fee
    // itself has choked every candidate off.
    let mut best_affordable: Option<f64> = None;
    for (&good, _) in ext.goods.iter() {
        if banned.contains(&good) || !is_tradeable(factuals, market, good) || market.stored_amv(good).is_none() {
            continue;
        }
        let Some(row) = factuals.get_good(good) else {
            continue;
        };
        let local_price = market.price(good);
        let (import_tariff, export_tariff) = nation.as_deref().map_or((0.0, 0.0), |n| n.tariff_rates(good, &row.categories));
        // An empty treasury pays nothing, so no one counts on a subvention then.
        let (import_subvention, export_subvention) = nation
            .as_deref()
            .filter(|n| n.holding(coin) > 0.0)
            .map_or((0.0, 0.0), |n| n.subvention_rates(good, &row.categories));
        let Some(band) = ext.band_with_subvention(
            good,
            import_tariff,
            export_tariff,
            import_subvention,
            export_subvention,
            0.0,
            row.bulk(),
        ) else {
            continue;
        };
        let import_margin = local_price - band.import_before_fee();
        let export_margin = band.export_before_fee() - local_price;
        let on_offer: f64 = offers.iter().filter(|offer| offer.good == good).map(|offer| offer.amount).sum();
        let gross = if export_margin > import_margin && on_offer * EXPORT_SHARE >= 1.0 { export_margin } else { import_margin };
        let afford = max_affordable_handling(gross, band.handling_units);
        if afford > 0.0 {
            best_affordable = Some(best_affordable.map_or(afford, |b| b.max(afford)));
        }
    }
    // Port handling wanted is demand the docks and founders can see.
    if wanted_handling > 0.0 {
        *book.sought.entry(PORT_HANDLING).or_insert(0.0) += wanted_handling;
        *book.wanted.entry(PORT_HANDLING).or_insert(0.0) += wanted_handling;
    }
    // Local merchants first, lowest id first, then the foreign trader.
    for firm in firms.iter_mut() {
        if let Some(m) = firm.border_merchant_mut() {
            m.day_imported = 0.0;
            m.day_exported = 0.0;
        }
    }
    let mut locals: Vec<usize> = (0..firms.len())
        .filter(|&at| {
            !firms[at].is_dead()
                && firms[at].is_local_border_merchant()
                && firms[at].border_merchant().is_some_and(|m| m.enabled)
        })
        .collect();
    locals.sort_by_key(|&at| firms[at].id);
    let foreign_at = firms.iter().position(|f| f.id == FOREIGN_TRADER_ID);
    let traded_before: HashMap<usize, f64> = locals
        .iter()
        .map(|&at| (firms[at].id, firms[at].border_merchant().map_or(0.0, |m| m.traded())))
        .collect();
    {
        let mut phase = Phase { market, factuals, ext: &mut ext, pops, firms, offers, nation, sales, book, coin };
        for cand in candidates.iter_mut() {
            for &at in &locals {
                if cand.left < 1.0 {
                    break;
                }
                let done = phase.trade_one(at, cand, cand.left);
                cand.left -= done;
            }
        }
        if let Some(at) = foreign_at {
            for cand in candidates.iter_mut() {
                if cand.left < 1.0 {
                    continue;
                }
                let done = phase.trade_one(at, cand, cand.left);
                cand.left -= done;
            }
        }
    }
    // Fix B: price port_handling from what the trade can afford. A shortage
    // steps the price up gently, never past half the best candidate's gross
    // margin per unit of handling, and only while a dock exists to answer it.
    // A price above everything any trade could pay, on a day nothing cleared,
    // steps down instead, so it can never lock the trade out for good.
    let has_dock = ext.total.handling_units > 0.0
        || firms.iter().any(|f| {
            !f.is_dead()
                && f.production_lines().any(|line| {
                    factuals
                        .processes
                        .get(&line.process)
                        .is_some_and(|p| p.outputs.iter().any(|o| o.good == PORT_HANDLING))
                })
        });
    let unmet_handling = (wanted_handling - ext.today.handling_units).max(0.0);
    {
        let deal_step = factuals.config.deal.step.max(MIN_DEAL_STEP);
        let mut ups: Vec<(f64, f64)> = Vec::new();
        if unmet_handling > EPS_LOOSE {
            for cand in &candidates {
                if cand.left < 1.0 || cand.op.band.handling_units <= 0.0 {
                    continue;
                }
                let gross_margin = match cand.op.direction {
                    TradeDirection::Import => {
                        cand.op.local_price
                            - cand.op.band.import_before_fee()
                    }
                    TradeDirection::Export => {
                        cand.op.band.export_before_fee()
                            - cand.op.local_price
                    }
                };
                let max_affordable = max_affordable_handling(gross_margin, cand.op.band.handling_units);
                ups.push((max_affordable, cand.left * cand.op.band.handling_units));
            }
        }
        if let Some((bid, raise)) =
            port_handling_bid(handling_price, deal_step, has_dock, &ups, best_affordable, ext.today.handling_units)
        {
            let entry = book.deal.stand_in.entry(PORT_HANDLING).or_insert((0.0, 0));
            entry.0 += bid;
            entry.1 += 1;
            if raise {
                for &at in &locals {
                    let buyer = Actor::Firm(firms[at].id);
                    let out = book.deal.outcomes.entry((buyer, PORT_HANDLING)).or_default();
                    out.wanted += unmet_handling / locals.len().max(1) as f64;
                    out.raise = true;
                    out.no_seller = true;
                }
            }
        }
    }
    // Fix C: A merchant with nothing to do for long enough winds up, except on
    // a port dry spell (opportunities existed, but zero port_handling was
    // available in the market that day).
    let port_dry_spell = has_dock && !candidates.is_empty() && handling_supply_before <= EPS_LOOSE;
    let idle_limit = ext.merchant_idle_days;
    for &at in &locals {
        let firm = &mut firms[at];
        let before_units = traded_before.get(&firm.id).copied().unwrap_or(0.0);
        let after_units = firm.border_merchant().map_or(0.0, |m| m.traded());
        let traded_units = (after_units - before_units).max(0.0);
        let traded = traded_units > 0.0;
        if traded {
            let boost = (0.01 * (1.0 + traded_units.ln_1p() * 0.25)).min(0.04);
            market.relations.add_foreign_reputation(Actor::Firm(firm.id), boost);
            if let Some(nid) = nation_id {
                market.relations.add_foreign_reputation(Actor::Nation(nid), boost * 0.5);
            }
        }
        let stock: f64 = firm
            .property
            .iter()
            .filter(|(good, _)| **good != TIME && is_tradeable(factuals, market, **good))
            .map(|(_, row)| row.quantity)
            .sum();
        let Some(m) = firm.border_merchant_mut() else {
            continue;
        };
        m.idle_limit = idle_limit;
        if traded || stock >= 1.0 {
            m.idle_days = 0;
        } else if !port_dry_spell {
            m.idle_days += 1;
            if m.should_close() {
                // The module's own wind-down rule; the firm has no line, so
                // dropping the closed module marks it dead the same day.
                firm.review_econ_modules();
            }
        }
    }
    // The external prices step on the net trade.
    let mut net_import: BTreeMap<usize, f64> = BTreeMap::new();
    let mut depth: BTreeMap<usize, f64> = BTreeMap::new();
    for (&good, flow) in &ext.today.by_good {
        net_import.insert(good, flow.import_units - flow.export_units);
    }
    for cand in &candidates {
        depth.insert(cand.op.good, (cand.op.units).max(1.0));
    }
    ext.step_prices(market.day_seed ^ 0xE87E_1A00_5EED, &net_import, &depth);
    let today = ext.today.clone();
    ext.total.add(&today);
    ext.days += 1;
    ext.last_trade_potential = ext.trade_potential(market.time_price);
    market.external = Some(ext);
}
