//! Auctioned goods.
//!
//! Goods tagged [`crate::game::good::GoodTag::Auctioned`] do not clear on the
//! open bid/ask market. They clear once at the end of the market day by a
//! highest-bid walk. Trade price is the bid (bidders pay what they offer).
//! Overvalued clears count toward the rolling average. On a quiet day the
//! core price still follows unmet bids at a reduced rate. Differentials are
//! not reverted for these goods.
//!
//! Land is the test-bed (good id 47).
//! Planning can supply [`AuctionIntent`]s via [`run_auctions_with`]; absent
//! intents fall back to the synthesized rules (capitalized value, thin-coin
//! reasonable ask, always-on unreasonable ask).

pub mod share_trading;

use rand::RngCore;
use rand::seq::SliceRandom;

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::TIME;
use crate::game::market::{Market, SimEvent};
use crate::game::pop::Pop;
use crate::game::util::FixedHashMap;

/// One bid for an auctioned good.
#[derive(Debug, Clone)]
pub struct AuctionBid {
    pub actor: Actor,
    pub good: usize,
    /// Units wanted (whole units).
    pub amount: f64,
    /// Price per unit the bidder is willing to pay.
    pub price: f64,
}

/// One ask for an auctioned good.
#[derive(Debug, Clone)]
pub struct AuctionAsk {
    pub actor: Actor,
    pub good: usize,
    /// Units offered (whole units).
    pub amount: f64,
    /// Minimum price per unit the seller will accept.
    pub price: f64,
    /// True when this is the deliberately inflated "unreasonable" ask.
    pub unreasonable: bool,
}


/// Intent an actor recorded during planning for an auctioned good.
///
/// Planning pushes these; the end-of-day walk prefers them over the
/// synthesized defaults. Absent intents fall back to the current rules.
#[derive(Debug, Clone)]
pub struct AuctionIntent {
    pub actor: Actor,
    pub good: usize,
    /// Bid price if the actor wants to buy. None means no bid.
    pub bid: Option<f64>,
    /// Reasonable ask price if the actor wants to sell. None means no reasonable ask.
    pub reasonable_ask: Option<f64>,
    /// Unreasonable ask price. None means no unreasonable ask.
    pub unreasonable_ask: Option<f64>,
}
/// Multiple used for the unreasonable ask relative to the reasonable ask.
const UNREASONABLE_MULT: f64 = 3.0;

/// Seed multiple of a notional daily secondary value when no market price
/// exists yet. First pass uses a flat 30 days of rent.
const SEED_DAYS: f64 = 30.0;

/// Notional daily rent used only for the initial seed when a good has no
/// stored AMV. Land uses this until the auction writes a real price.
pub const NOTIONAL_DAILY_RENT: f64 = 0.1;

/// Capitalized value of one unit of an auctioned good.
///
/// First real version: notional daily secondary income × horizon.
/// Later this reads the actual rent/dividend/use stream the good produces.
/// Shaded a little toward the current market price so bids and asks don't
/// leap away from what others are seeing.
fn capitalized_value(market: &Market, factuals: &Factuals, good: usize) -> f64 {
    capitalized_value_with(market, factuals, good, None)
}

/// Like [`capitalized_value`], but prefers a private daily stream when the
/// actor has recorded one. Capital cost of the auctioned good is 0.
pub(crate) fn capitalized_value_with(
    market: &Market,
    factuals: &Factuals,
    good: usize,
    private_daily: Option<f64>,
) -> f64 {
    // Shares use the three-part blend, not the land stream.
    if factuals.get_good(good).is_some_and(|g| g.is_share()) {
        // No firm lookup here; the caller passes a private daily when it has one.
        // Fall through to the market price shaded blend below when no private.
        if let Some(daily) = private_daily {
            let market_price = market.price(good);
            return if market_price <= 0.0 { daily } else { 0.7 * daily + 0.3 * market_price };
        }
    }
    // Private note wins when present; otherwise the process estimate.
    // Baseline is free (capital only), so unsold units are not a cost.
    let daily = private_daily.unwrap_or_else(|| daily_land_stream(market, factuals, good));
    let horizon = SEED_DAYS;
    let private = (daily * horizon).max(factuals.config.market.price_tick);
    let market_price = market.price(good);
    if market_price <= 0.0 {
        private
    } else {
        // 70% private long-term, 30% current market so the book stays anchored.
        0.7 * private + 0.3 * market_price
    }
}

/// Expected daily land-use stream from one unit of auctioned land.
///
/// Uses the Internal process yield times the current land-use price when
/// both exist. Falls back to the notional rent. The free baseline means
/// decay of unsold land-use does not reduce this estimate.

/// Private daily stream an actor has recorded for `good`, if any.
#[allow(dead_code)]
fn private_daily(actor: crate::game::actor::Actor, pops: &[Pop], firms: &[Firm], good: usize) -> Option<f64> {
    match actor {
        crate::game::actor::Actor::Pop(id) => pops.iter().find(|p| p.id == id).and_then(|p| p.auction_notes.get(&good)).map(|n| n.daily),
        crate::game::actor::Actor::Firm(id) => firms.iter().find(|f| f.id == id).and_then(|f| f.auction_notes.get(&good)).map(|n| n.daily),
        _ => None,
    }
}
fn daily_land_stream(market: &Market, factuals: &Factuals, good: usize) -> f64 {
    // Land and shoreline each turn into their own use good by their own process.
    let Some((use_good, process_id)) = crate::game::land_use::use_pair(factuals, good)
    else {
        return NOTIONAL_DAILY_RENT;
    };
    let price = market.price(use_good);
    if price <= 0.0 {
        return NOTIONAL_DAILY_RENT;
    }
    // Prefer the process yield when the land-use process is loaded.
    let yield_per = factuals
        .get_process(process_id)
        .and_then(|p| p.outputs.iter().find(|o| o.good == use_good))
        .map(|o| o.amount)
        .unwrap_or(1.0);
    (price * yield_per).max(NOTIONAL_DAILY_RENT)
}

/// # Run Auctions
///
/// Highest-bid clearing for every auctioned good, called at the end of
/// [`Market::market_day`].
///
/// Collects stub bids and dual asks, walks bids from highest to lowest,
/// matches a random counterparty among asks the bid covers, trades at the
/// bid, and updates the core price (full weight on trades, quiet-day follow
/// on unmet bids). Returns nothing; side effects are on the market, pops,
/// and firms.
/// Build the default auction intents from current holdings and coin.
///
/// Planning can replace or extend these. The synthesized rules are:
/// bid at 5% over capitalized value if the actor can pay, unreasonable ask
/// always if holding, reasonable ask only when coin is thin.

/// Build one intent from an actor's private note and holdings.
///
/// Bid when the actor can pay. Reasonable ask when holding and coin is thin.
/// Unreasonable ask whenever holding. Uses the private daily when present.
/// Build one intent. Prices follow the market. The valuation is a trigger.
///
/// `price` is the current auction price. `daily` is the private stream
/// (rent or dividend). `horizon` is days of that stream ownership must
/// cover to be worth buying. A buyer posts near the market only when
/// `daily * horizon` beats `price`. A holder posts a reasonable ask only
/// when coin is thin or ownership does not pay back inside the horizon.
/// The unreasonable ask is always posted when holding, at a multiple of
/// the market price.
/// Step a remembered price toward a target.
///
/// Moves 15% of the gap, at least one price tick. Stops at the target.
#[allow(dead_code)]
fn step_price(current: f64, target: f64, tick: f64) -> f64 {
    if current <= 0.0 {
        return target;
    }
    let gap = target - current;
    if gap.abs() < tick {
        return target;
    }
    let step = (gap.abs() * 0.15).max(tick);
    if gap > 0.0 { current + step } else { current - step }
}

/// Build one intent. Prices drift. The valuation is a ceiling and a trigger.
///
/// `last_bid` and `last_ask` are what the actor posted last time. A buyer
/// steps their bid up toward the market while ownership pays back inside
/// the horizon, and stops at that ceiling. A seller steps their ask down
/// toward the market when they want out, and up when they do not. The
/// unreasonable ask stays at 3x the drifted ask.
/// Band half-width around the private center. 50% so uninterested
/// sellers can overprice and poor buyers can underbid.
const BAND: f64 = 0.50;

/// Weak pull of the market price on the private center, per day.
const CENTER_PULL: f64 = 0.05;

/// Daily step size as a fraction of the current price. Small so prices
/// wander rather than jump. Matches the freeform style of regular bids.
const STEP: f64 = 0.02;

/// Build one intent. Bids and asks are absolute remembered prices.
///
/// They step up or down by a small fraction based on pressure. Neutral
/// pressure means no step. The band is a hard edge only: a bid cannot
/// pass the center, an ask cannot fall below it, and neither can leave
/// the ±50% band. There is no target to walk toward.
///
/// Center is `daily * horizon`, nudged slightly toward the market.
/// The one auction good to sell today, if the actor is over its savings target.
///
/// Holdings are valued at the market price. The actor sells from the
/// smallest up, but only a good whose removal leaves the rest above the
/// target. The last good that would drop the total under is kept. One good
/// a day. Returns that good, or None when nothing qualifies.
pub fn sell_target(holdings: &[(usize, f64)], prices: &[(usize, f64)], target: f64) -> Option<usize> {
    let mut valued: Vec<(usize, f64)> = holdings.iter()
        .filter(|(_, qty)| *qty >= 1.0)
        .map(|(id, qty)| {
            let price = prices.iter().find(|(g, _)| g == id).map(|(_, p)| *p).unwrap_or(0.0);
            (*id, price * qty)
        })
        .filter(|(_, v)| *v > 0.0)
        .collect();
    let total: f64 = valued.iter().map(|(_, v)| v).sum();
    if total <= target { return None; }
    // Largest first. Sell the biggest one whose removal stays above target.
    valued.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (id, value) in &valued {
        if total - value >= target {
            return Some(*id);
        }
    }
    None
}

pub fn intent_for(
    actor: Actor,
    good: usize,
    price: f64,
    daily: f64,
    horizon: f64,
    held: f64,
    coin: f64,
    can_pay: bool,
    last_bid: f64,
    last_ask: f64,
    tick: f64,
    selling: bool,
) -> Option<AuctionIntent> {
    if !can_pay && held < 1.0 {
        return None;
    }
    let raw = (daily * horizon).max(tick);
    let center = raw + CENTER_PULL * (price - raw);
    let low = center * (1.0 - BAND);
    let high = center * (1.0 + BAND);
    // Pressure from the savings gap. Positive is buy pressure, negative
    // is sell pressure. Near zero is neutral and steps nothing.
    let reserve = center * 0.5;
    let gap = if reserve > 0.0 { (coin - reserve) / reserve } else { 0.0 };
    let pressure = gap.clamp(-1.0, 1.0);
    let neutral = pressure.abs() < 0.05;
    // Bid: step up on buy pressure, down on sell pressure. Clamp to band.
    let bid = if can_pay {
        let start = if last_bid > 0.0 { last_bid } else { center };
        let next = if neutral { start } else { start * (1.0 + STEP * pressure) };
        Some(next.clamp(low, center).max(tick))
    } else {
        None
    };
    // Ask: step down on sell pressure, up on buy pressure. Clamp to band.
    let ask = if held >= 1.0 {
        let start = if last_ask > 0.0 { last_ask } else { center };
        // A chosen sale steps the ask down even when pressure is neutral.
        let next = if selling {
            start * (1.0 - STEP)
        } else if neutral {
            start
        } else {
            start * (1.0 + STEP * pressure)
        };
        Some(next.clamp(center, high).max(tick))
    } else {
        None
    };
    let unreasonable = ask.map(|a| a * UNREASONABLE_MULT);
    if bid.is_none() && ask.is_none() {
        return None;
    }
    Some(AuctionIntent { actor, good, bid, reasonable_ask: ask, unreasonable_ask: unreasonable })
}

/// Daily stream for one auction good.
///
/// Shares use the firm's dividend per share. Other goods use the note's
/// daily, or the market price over the horizon when the note is empty, so
/// the center is at least the market price and bids have room to move.
pub fn daily_for(market: &Market, factuals: &Factuals, good: usize, note_daily: f64, horizon: f64) -> f64 {
    // Prefer the central record's revenue. It is the dividend for a share
    // and the land-use stream for land. Fall back to the note, then a
    // fixed notional, never the price, so the center cannot circle.
    if let Some(rec) = market.auction_records.get(&good) {
        if rec.revenue > 0.0 {
            return rec.revenue;
        }
    }
    if note_daily > 0.0 {
        return note_daily;
    }
    let _ = (factuals, horizon);
    crate::game::auction::NOTIONAL_DAILY_RENT
}

pub fn default_intents(
    market: &Market,
    factuals: &Factuals,
    pops: &[Pop],
    firms: &[Firm],
) -> Vec<AuctionIntent> {
    let mut intents = Vec::new();
    // Goods in id order, so the auctions draw from the day's rng the same
    // way each run.
    let mut auctioned: Vec<usize> = factuals
        .each_good()
        .filter(|g| g.is_auctioned())
        .map(|g| g.id)
        .collect();
    auctioned.sort_unstable();
    let principal = market.principal();
    // Each actor's coin is read once for the day, not once per good.
    let pop_coin: Vec<f64> = pops.iter().map(|pop| principal.map(|c| pop.holding(c)).unwrap_or(0.0)).collect();
    let firm_coin: Vec<f64> = firms.iter().map(|firm| principal.map(|c| firm.holding(c)).unwrap_or(0.0)).collect();
    let restricted_shares: crate::game::util::HashSet<usize> = firms
        .iter()
        .filter(|f| f.is_membership_restricted())
        .map(|f| crate::game::share::share_id(f.id))
        .collect();
    // Only a live listed firm's shares trade in an auction. An unlisted
    // firm's owner and firm move shares between themselves outside it, and
    // a dead or retired firm's shares do not trade at all.
    let listed_share_goods: crate::game::util::HashSet<usize> = firms
        .iter()
        .filter(|f| f.is_listed() && !f.is_dead())
        .map(|f| crate::game::share::share_id(f.id))
        .collect();
    intents.reserve(auctioned.len() * (pops.len() + firms.len()) / 2);
    // Each AI actor's sale choice and cash need are read once for the day.
    let mut pop_sales: Vec<(Option<usize>, f64)> = Vec::new();
    let mut firm_sales: Vec<(Option<usize>, f64)> = Vec::new();
    let mut issuer_index: FixedHashMap<usize, usize> = FixedHashMap::default();
    if !listed_share_goods.is_empty() {
        let cfg = &factuals.config.market;
        pop_sales = pops.iter().map(|pop| {
            if pop.is_controlled() {
                return (None, 0.0);
            }
            let target = cfg.auction_horizon * pop.get_time_preference();
            let sale = share_trading::sale_target(market, pop.auction_holdings(factuals), &listed_share_goods, target);
            (sale, pop.day_savings(market).max(0.0) * cfg.share_cash_reserve_days)
        }).collect();
        firm_sales = firms.iter().map(|firm| {
            if firm.is_controlled() || firm.is_foreign_trader() {
                return (None, 0.0);
            }
            let target = cfg.auction_horizon * firm.get_time_preference();
            let sale = share_trading::sale_target(market, firm.auction_holdings(factuals), &listed_share_goods, target);
            (sale, firm.get_reserve_target().max(0.0))
        }).collect();
        issuer_index = firms.iter().enumerate()
            .map(|(i, f)| (crate::game::share::share_id(f.id), i))
            .collect();
    }
    for good in auctioned {
        if good == TIME || principal == Some(good) || restricted_shares.contains(&good) {
            continue;
        }
        if good > crate::game::good::SHARE_BASE && !listed_share_goods.contains(&good) {
            continue;
        }
        let price = market.price(good).max(factuals.config.market.price_tick);
        let horizon = factuals.config.market.auction_horizon * factuals.config.market.time_preference;
        let tick = factuals.config.market.price_tick;
        // The land stream is the same for every actor without a note, so it
        // is read once per good.
        let land_daily = daily_land_stream(market, factuals, good);
        let shared_sale = good > crate::game::good::SHARE_BASE
            && share_trading::is_share_trading_open(
                market,
                factuals,
                issuer_index.get(&good).map(|&i| &firms[i]),
                None,
                good,
            );
        for (pop_i, (pop, &coin)) in pops.iter().zip(&pop_coin).enumerate() {
            // The player owner pop does not trade auction goods on its own.
            if pop.controlled {
                continue;
            }
            let note = pop.auction_notes.get(&good);
            let daily = note.map(|n| n.daily).unwrap_or(land_daily);
            let last_bid = note.map(|n| n.bid).unwrap_or(0.0);
            let last_ask = note.map(|n| n.ask).unwrap_or(0.0);
            let can_pay = principal.is_some() && coin + 1e-9 >= price;
            let held = pop.holding(good);
            let (sale, reserve) = if shared_sale { pop_sales.get(pop_i).copied().unwrap_or((None, 0.0)) } else { (None, 0.0) };
            let selling = shared_sale && sale == Some(good);
            if let Some(mut intent) = intent_for(Actor::Pop(pop.id), good, price, daily, horizon, held, coin, can_pay, last_bid, last_ask, tick, selling) {
                if shared_sale {
                    intent = share_trading::adjust_intent(intent, factuals, price, daily, horizon, held, coin, reserve, selling);
                }
                intents.push(intent);
            }
        }
        for (firm_i, (firm, &coin)) in firms.iter().zip(&firm_coin).enumerate() {
            // The foreign trader never joins a domestic property auction.
            if firm.is_foreign_trader() {
                continue;
            }
            // A controlled firm only bids for auctioned inputs its active
            // production lines require. It never buys shares or other
            // auctioned property on its own, and never auto-sells holdings.
            if firm.controlled {
                let needed = !factuals.goods.get(&good).is_some_and(|g| g.is_share())
                    && firm.production_lines().any(|line| {
                        factuals.get_process(line.process).is_some_and(|proc| {
                            proc.inputs.iter().any(|inp| inp.good == good && !inp.is_optional())
                        })
                    });
                if needed {
                    let note = firm.auction_notes.get(&good);
                    let daily = daily_for(market, factuals, good, note.map(|n| n.daily).unwrap_or(0.0), horizon);
                    let last_bid = note.map(|n| n.bid).unwrap_or(0.0);
                    let can_pay = principal.is_some() && coin + 1e-9 >= price;
                    if can_pay {
                        if let Some(mut intent) = intent_for(Actor::Firm(firm.id), good, price, daily, horizon, firm.holding(good), coin, can_pay, last_bid, last_bid, tick, false) {
                            intent.reasonable_ask = None;
                            intent.unreasonable_ask = None;
                            if intent.bid.is_some() {
                                intents.push(intent);
                            }
                        }
                    }
                }
                continue;
            }
            // Upgraded FirmGoal::Acquire: bid for target firm's shares based on
            // blended value vs market price and aggression, up to controlling stake.
            if let Some(crate::game::personality::FirmGoal::Acquire { firm: target_id }) = firm.plan.active() {
                if good == crate::game::share::share_id(*target_id) && *target_id != firm.id {
                    if let Some(target_firm) = firms.iter().find(|f| f.id == *target_id && !f.is_dead() && !f.is_membership_restricted()) {
                        let target_cap = (target_firm.shares_outstanding.max(crate::game::good::SHARES_PER_FIRM) * 0.67).ceil();
                        if firm.holding(good) + 1e-9 < target_cap {
                            let val = crate::game::share::blended(&crate::game::share::value_share(target_firm, market, good));
                            let agg = firm.personality.aggression.clamp(-1.0, 1.0);
                            let mult = 1.0 + 0.15 * agg.max(0.0) + 0.05 * (agg + 1.0);
                            let desired_bid = (val.max(price) * mult).max(tick);
                            let keep = firm.reserve_target + firm.line_fund + firm.plan.fund + firm.bank().map(|b| b.reserve_need(coin)).unwrap_or(0.0);
                            let spare = (coin - keep).max(0.0);
                            let bid_price = desired_bid.min(spare);
                            if principal.is_some() && bid_price + 1e-9 >= tick && bid_price <= coin + 1e-9 {
                                intents.push(AuctionIntent {
                                    actor: Actor::Firm(firm.id),
                                    good,
                                    bid: Some(bid_price),
                                    reasonable_ask: None,
                                    unreasonable_ask: None,
                                });
                                continue;
                            }
                        }
                    }
                }
            }
            let note = firm.auction_notes.get(&good);
            let daily = note.map(|n| n.daily).unwrap_or(land_daily);
            let last_bid = note.map(|n| n.bid).unwrap_or(0.0);
            let last_ask = note.map(|n| n.ask).unwrap_or(0.0);
            let can_pay = principal.is_some() && coin + 1e-9 >= price;
            let held = firm.holding(good);
            let (sale, reserve) = if shared_sale { firm_sales.get(firm_i).copied().unwrap_or((None, 0.0)) } else { (None, 0.0) };
            let selling = shared_sale && sale == Some(good);
            if let Some(mut intent) = intent_for(Actor::Firm(firm.id), good, price, daily, horizon, held, coin, can_pay, last_bid, last_ask, tick, selling) {
                if shared_sale {
                    intent = share_trading::adjust_intent(intent, factuals, price, daily, horizon, held, coin, reserve, selling);
                }
                intents.push(intent);
            }
        }
    }
    intents
}

pub fn run_auctions(
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    rng: &mut dyn RngCore,
) {
    // Prefer intents planning stored. Fall back to defaults for the rest.
    let mut intents: Vec<AuctionIntent> = Vec::new();
    for pop in pops.iter() {
        intents.extend(pop.auction_intent.iter().cloned());
    }
    for firm in firms.iter() {
        intents.extend(firm.auction_intent.iter().cloned());
    }
    if intents.is_empty() {
        intents = default_intents(market, factuals, pops, firms);
    }
    run_auctions_with(market, factuals, pops, firms, rng, &intents);
}

/// Same as [`run_auctions`], but planning-supplied intents override the
/// synthesized bids and asks for the goods they name.
pub fn run_auctions_with(
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    rng: &mut dyn RngCore,
    intents: &[AuctionIntent],
) {
    // Goods in id order, so the auctions draw from the day's rng the same
    // way each run.
    let mut auctioned: Vec<usize> = factuals
        .each_good()
        .filter(|g| g.is_auctioned())
        .map(|g| g.id)
        .collect();
    auctioned.sort_unstable();
    // The intents for each good, grouped once, in the order they were given,
    // so each good's auction reads only its own.
    let mut by_good: FixedHashMap<usize, Vec<&AuctionIntent>> = FixedHashMap::default();
    // The foreign trader is banned from domestic auctions, so any intent in
    // its name is dropped, whoever supplied it.
    let foreign: Vec<usize> = firms.iter().filter(|f| f.is_foreign_trader()).map(|f| f.id).collect();
    for intent in intents {
        if matches!(intent.actor, Actor::Firm(id) if foreign.contains(&id)) {
            continue;
        }
        by_good.entry(intent.good).or_default().push(intent);
    }

    let restricted_shares: crate::game::util::HashSet<usize> = firms
        .iter()
        .filter(|f| f.is_membership_restricted())
        .map(|f| crate::game::share::share_id(f.id))
        .collect();
    // Listed share goods, looked up once per share good below.
    let listed_shares: crate::game::util::HashSet<usize> = firms
        .iter()
        .filter(|f| f.is_listed())
        .map(|f| crate::game::share::share_id(f.id))
        .collect();
    // Volume is today's traded units: every auctioned good starts the auction
    // phase at 0, so a good that is skipped (time, principal, or a
    // membership-restricted share) or does not clear today reads 0 rather than
    // carrying a prior day's volume.
    for &good in &auctioned {
        if let Some(row) = market.goods.get_mut(&good) {
            row.volume = 0.0;
        }
    }
    for good in auctioned {
        if good == TIME || market.principal() == Some(good) || restricted_shares.contains(&good) {
            continue;
        }
        // Unlisted firms do not sell their own shares to outsiders.
        // Holders can still trade other firms' shares once those firms list.
        if good > crate::game::good::SHARE_BASE {
            let listed = listed_shares.contains(&good);
            if !listed {
                continue;
            }
        }
        // Seed a starting price if none exists so the first bids have something
        // to shade against.
        if !market.amv.contains_key(&good) {
            let seed = NOTIONAL_DAILY_RENT * SEED_DAYS;
            market.amv.insert(good, seed.max(factuals.config.market.price_tick));
        }
        let mine: &[&AuctionIntent] = by_good.get(&good).map(|v| v.as_slice()).unwrap_or(&[]);
        let mut bids = collect_bids(market, factuals, pops, firms, good, mine);
        let mut asks = collect_asks(market, factuals, pops, firms, good, mine);
        if !bids.is_empty() && !asks.is_empty() && good > crate::game::good::SHARE_BASE {
            let issuer = firms.iter().find(|f| crate::game::share::share_id(f.id) == good);
            if share_trading::is_share_trading_open(market, factuals, issuer, None, good) {
                share_trading::size_orders(market, factuals, pops, firms, good, &mut bids, &mut asks);
            }
        }
        if bids.is_empty() || asks.is_empty() {
            continue;
        }
        clear(market, factuals, pops, firms, good, bids, &mut asks, rng);
    }
}

fn collect_bids(
    market: &Market,
    factuals: &Factuals,
    pops: &[Pop],
    firms: &[Firm],
    good: usize,
    intents: &[&AuctionIntent],
) -> Vec<AuctionBid> {
    let value = capitalized_value(market, factuals, good);
    let bid_price = value * 1.05; // slight overbid so a match can clear
    let principal = market.principal();
    let mut bids = Vec::new();
    let from_intent: Vec<_> = intents.iter().copied().filter(|i| i.good == good && i.bid.is_some()).collect();
    if !from_intent.is_empty() {
        for intent in from_intent {
            bids.push(AuctionBid {
                actor: intent.actor,
                good,
                amount: 1.0,
                price: intent.bid.unwrap(),
            });
        }
        return bids;
    }
    for pop in pops {
        let can_pay = principal.map(|c| pop.holding(c) + 1e-9 >= bid_price).unwrap_or(false);
        if can_pay {
            bids.push(AuctionBid {
                actor: Actor::Pop(pop.id),
                good,
                amount: 1.0,
                price: bid_price,
            });
        }
    }
    for firm in firms {
        if firm.is_foreign_trader() {
            continue;
        }
        let can_pay = principal.map(|c| firm.holding(c) + 1e-9 >= bid_price).unwrap_or(false);
        if can_pay {
            bids.push(AuctionBid {
                actor: Actor::Firm(firm.id),
                good,
                amount: 1.0,
                price: bid_price,
            });
        }
    }
    bids
}

fn collect_asks(
    market: &Market,
    factuals: &Factuals,
    pops: &[Pop],
    firms: &[Firm],
    good: usize,
    intents: &[&AuctionIntent],
) -> Vec<AuctionAsk> {
    let value = capitalized_value(market, factuals, good);
    let reasonable = value;
    let unreasonable = value * UNREASONABLE_MULT;
    let mut asks = Vec::new();
    let from_intent: Vec<_> = intents.iter().copied().filter(|i| i.good == good).collect();
    if !from_intent.is_empty() {
        for intent in from_intent {
            if let Some(price) = intent.unreasonable_ask {
                asks.push(AuctionAsk {
                    actor: intent.actor,
                    good,
                    amount: 1.0,
                    price,
                    unreasonable: true,
                });
            }
            if let Some(price) = intent.reasonable_ask {
                asks.push(AuctionAsk {
                    actor: intent.actor,
                    good,
                    amount: 1.0,
                    price,
                    unreasonable: false,
                });
            }
        }
        return asks;
    }
    let principal = market.principal();
    // Unreasonable ask always (aggressive buyers can still hit it).
    // Reasonable ask only when the holder wants to liquidate.
    // First rule: liquidate when coin is thin relative to the capitalized value.
    for pop in pops {
        let held = pop.property.get(&good).map_or(0.0, |row| row.quantity);
        if held < 1.0 {
            continue;
        }
        asks.push(AuctionAsk {
            actor: Actor::Pop(pop.id),
            good,
            amount: 1.0,
            price: unreasonable,
            unreasonable: true,
        });
        let coin = principal.map(|c| pop.holding(c)).unwrap_or(0.0);
        if coin + 1e-9 < reasonable * 0.5 {
            asks.push(AuctionAsk {
                actor: Actor::Pop(pop.id),
                good,
                amount: 1.0,
                price: reasonable,
                unreasonable: false,
            });
        }
    }
    for firm in firms {
        if firm.is_foreign_trader() {
            continue;
        }
        let held = firm.property.get(&good).map_or(0.0, |row| row.quantity);
        if held < 1.0 {
            continue;
        }
        asks.push(AuctionAsk {
            actor: Actor::Firm(firm.id),
            good,
            amount: 1.0,
            price: unreasonable,
            unreasonable: true,
        });
        let coin = principal.map(|c| firm.holding(c)).unwrap_or(0.0);
        if coin + 1e-9 < reasonable * 0.5 {
            asks.push(AuctionAsk {
                actor: Actor::Firm(firm.id),
                good,
                amount: 1.0,
                price: reasonable,
                unreasonable: false,
            });
        }
    }
    asks
}

fn clear(
    market: &mut Market,
    _factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    good: usize,
    mut bids: Vec<AuctionBid>,
    asks: &mut Vec<AuctionAsk>,
    rng: &mut dyn RngCore,
) {
    bids.sort_by(|a, b| b.price.partial_cmp(&a.price).unwrap_or(std::cmp::Ordering::Equal));
    let mut traded_value = 0.0;
    let mut traded_units = 0.0;
    let share_lots = good > crate::game::good::SHARE_BASE
        && share_trading::is_share_trading_open(
            market,
            _factuals,
            firms.iter().find(|f| crate::game::share::share_id(f.id) == good),
            None,
            good,
        );

    for bid in &bids {
        if bid.amount < 1.0 {
            continue;
        }
        if share_lots {
            let units = share_trading::clear_bid(market, pops, firms, good, bid, asks, rng);
            traded_value += bid.price * units;
            traded_units += units;
            continue;
        }
        let mut candidates: Vec<usize> = asks
            .iter()
            .enumerate()
            .filter(|(_, ask)| ask.amount >= 1.0 && bid.price + 1e-9 >= ask.price)
            .map(|(i, _)| i)
            .collect();
        if candidates.is_empty() {
            continue;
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
        let ask = &mut asks[pick];
        // Trade one unit at the bid.
        let price = bid.price;
        if transfer(pops, firms, market.principal(), bid.actor, ask.actor, good, price) {
            traded_value += price;
            traded_units += 1.0;
            ask.amount -= 1.0;
            market.record_event(SimEvent::Trade {
                    buyer: actor_id(bid.actor),
                    buyer_firm: matches!(bid.actor, Actor::Firm(_)),
                    seller: actor_id(ask.actor),
                    seller_firm: matches!(ask.actor, Actor::Firm(_)),
                    good,
                    money: price,
            });
        }
    }

    // Always write volume, so a quiet day shows 0 instead of yesterday.
    if let Some(row) = market.goods.get_mut(&good) {
        row.volume = traded_units;
    }
    if traded_units > 0.0 {
        let eff = traded_value / traded_units;
        update_price(market, good, eff, 0.5);
    }
}

fn update_price(market: &mut Market, good: usize, target: f64, rate: f64) {
    let current = market.amv.get(&good).copied().unwrap_or(target);
    let next = current + rate * (target - current);
    market.amv.insert(good, next.max(1e-9));
    if let Some(row) = market.goods.get_mut(&good) {
        row.recent_price = next;
        if rate >= 1.0 {
            row.deal.traded_value += target;
            row.deal.traded_units += 1.0;
        }
    }
}

fn actor_id(actor: Actor) -> usize {
    match actor {
        Actor::Pop(id) | Actor::Firm(id) | Actor::Institution(id) | Actor::Nation(id) => id,
    }
}

fn transfer(
    pops: &mut [Pop],
    firms: &mut [Firm],
    principal: Option<usize>,
    buyer: Actor,
    seller: Actor,
    good: usize,
    price: f64,
) -> bool {
    let Some(principal) = principal else { return false; };
    // The foreign trader never takes part in a domestic property auction,
    // on either side, so no permanent property crosses to or from it.
    let foreign = |actor: Actor| match actor {
        Actor::Firm(id) => firms.iter().any(|f| f.id == id && f.is_foreign_trader()),
        _ => false,
    };
    if foreign(buyer) || foreign(seller) {
        return false;
    }
    let take = |actor: Actor, pops: &mut [Pop], firms: &mut [Firm], g: usize, amt: f64| -> bool {
        match actor {
            Actor::Pop(id) => pops.iter_mut().find(|p| p.id == id).is_some_and(|pop| {
                if pop.holding(g) + 1e-9 < amt { return false; }
                // pay_out takes from property first, then savings, so coin
                // parked as savings is actually spent.
                pop.pay_out(g, amt);
                true
            }),
            Actor::Firm(id) => firms.iter_mut().find(|f| f.id == id).is_some_and(|firm| {
                if firm.holding(g) + 1e-9 < amt { return false; }
                if let Some(row) = firm.property.get_mut(&g) {
                    row.quantity = (row.quantity - amt).max(0.0);
                }
                true
            }),
            _ => false,
        }
    };
    let give = |actor: Actor, pops: &mut [Pop], firms: &mut [Firm], g: usize, amt: f64| {
        match actor {
            Actor::Pop(id) => {
                if let Some(pop) = pops.iter_mut().find(|p| p.id == id) {
                    pop.property.entry(g).or_default().quantity += amt;
                }
            }
            Actor::Firm(id) => {
                if let Some(firm) = firms.iter_mut().find(|f| f.id == id) {
                    firm.property.entry(g).or_default().quantity += amt;
                }
            }
            _ => {}
        }
    };
    if !take(seller, pops, firms, good, 1.0) { return false; }
    if !take(buyer, pops, firms, principal, price) {
        give(seller, pops, firms, good, 1.0);
        return false;
    }
    // A firm buying its own share stores it as treasury and drops it from
    // outstanding. Never leave zero outstanding (at least one shareholder).
    let buyback = match buyer {
        Actor::Firm(id) if good == crate::game::share::share_id(id) => Some(id),
        _ => None,
    };
    if let Some(id) = buyback {
        let ok = firms.iter().find(|f| f.id == id).is_some_and(|f| f.shares_outstanding > 1.0);
        if !ok {
            give(seller, pops, firms, good, 1.0);
            give(buyer, pops, firms, principal, price);
            return false;
        }
        if let Some(firm) = firms.iter_mut().find(|f| f.id == id) {
            firm.shares_outstanding -= 1.0;
            // Store as treasury. Not outstanding, so no dividend.
            firm.property.entry(good).or_default().quantity += 1.0;
        }
    } else {
        give(buyer, pops, firms, good, 1.0);
    }
    give(seller, pops, firms, principal, price);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::good::{Good, GoodTag};
    use crate::game::factuals::Factuals;

    fn land_factuals() -> Factuals {
        let mut f = Factuals::new();
        let land = Good {
            id: 68,
            name: "land".into(),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 0.0,
            volume: 0.0,
            tags: [GoodTag::Auctioned].into_iter().collect(),
            categories: Default::default(),
            storage: Default::default(),
        };
        f.goods.insert(68, land);
        f
    }

    fn pop_with(id: usize, good: usize, qty: f64, coin: f64) -> Pop {
        let mut pop = Pop::new(id);
        if qty > 0.0 {
            pop.property.entry(good).or_default().quantity = qty;
        }
        if coin > 0.0 {
            pop.property.entry(1).or_default().quantity = coin; // treat 1 as principal stand-in
        }
        pop
    }

    #[test]
    fn thin_coin_holder_posts_reasonable_ask() {
        let factuals = land_factuals();
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(68, 3.0);
        // Holder with almost no coin.
        let pops = vec![pop_with(1, 68, 1.0, 0.1)];
        let firms = vec![];
        let intents = default_intents(&market, &factuals, &pops, &firms);
        let ask = intents.iter().find(|i| i.actor == Actor::Pop(1)).expect("intent");
        assert!(ask.reasonable_ask.is_some(), "thin coin should post reasonable ask");
        assert!(ask.unreasonable_ask.is_some(), "unreasonable ask always present");
    }

    #[test]
    fn flush_holder_asks_over_a_thin_one() {
        // Every holder posts a reasonable ask. Coin over the reserve is buy
        // pressure, which steps the ask up from the center, so a flush holder
        // overprices; a thin holder's sell pressure holds it at the center.
        let factuals = land_factuals();
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(68, 3.0);
        let pops = vec![pop_with(1, 68, 1.0, 1000.0), pop_with(2, 68, 1.0, 0.1)];
        let firms = vec![];
        let intents = default_intents(&market, &factuals, &pops, &firms);
        let ask = |id| intents.iter().find(|i| i.actor == Actor::Pop(id)).expect("intent").reasonable_ask.expect("ask");
        assert!(ask(1) > ask(2), "flush holder should ask over a thin one, {} vs {}", ask(1), ask(2));
        let flush = intents.iter().find(|i| i.actor == Actor::Pop(1)).expect("intent");
        assert!(flush.unreasonable_ask.is_some());
    }

    #[test]
    fn sell_target_keeps_the_one_that_would_drop_below() {
        let holdings = vec![(1, 1.0), (2, 1.0), (3, 1.0)];
        let prices = vec![(1, 100.0), (2, 50.0), (3, 25.0)];
        // Target 99. Largest that keeps the rest above is the 50.
        assert_eq!(sell_target(&holdings, &prices, 99.0), Some(2));
        // Target 101. The 50 leaves 125, above. The 100 leaves 75, under.
        assert_eq!(sell_target(&holdings, &prices, 101.0), Some(2));
        // Target 200. Total is 175, under. Sell nothing.
        assert_eq!(sell_target(&holdings, &prices, 200.0), None);
    }

    /// A cash-rich foreign trader, a thin-coin pop holding the plots, and the
    /// plots' good id (68 stands in for shoreline or land).
    fn foreign_trader_with_cash() -> Firm {
        let mut trader = crate::game::trade::foreign_trader();
        trader.property.entry(1).or_default().quantity = 1.0e6;
        trader
    }

    #[test]
    fn foreign_trader_gets_no_auction_intent() {
        let factuals = land_factuals();
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(68, 3.0);
        let pops = vec![pop_with(1, 68, 5.0, 0.1)];
        let firms = vec![foreign_trader_with_cash()];
        let intents = default_intents(&market, &factuals, &pops, &firms);
        assert!(
            intents.iter().all(|i| i.actor != Actor::Firm(firms[0].id)),
            "the foreign trader must not bid or ask in a domestic auction"
        );
        assert!(intents.iter().any(|i| i.actor == Actor::Pop(1)), "domestic holders still post");
    }

    #[test]
    fn foreign_trader_never_buys_plots_even_with_a_forged_bid_or_no_intents() {
        use rand::SeedableRng;
        let factuals = land_factuals();
        for forged in [false, true] {
            let mut market = Market::new(1);
            market.currencies.push(1);
            market.set_amv(68, 3.0);
            let mut pops = vec![pop_with(1, 68, 5.0, 0.1)];
            let mut firms = vec![foreign_trader_with_cash()];
            let trader_id = firms[0].id;
            let mut rng = rand::rngs::StdRng::seed_from_u64(7);
            // Forged: an intent in the trader's name, bidding well over any ask.
            let intents = if forged {
                vec![AuctionIntent {
                    actor: Actor::Firm(trader_id),
                    good: 1,
                    bid: Some(1000.0),
                    reasonable_ask: None,
                    unreasonable_ask: None,
                }]
            } else {
                Vec::new()
            };
            for _ in 0..10 {
                run_auctions_with(&mut market, &factuals, &mut pops, &mut firms, &mut rng, &intents);
            }
            assert_eq!(firms[0].holding(68), 0.0, "the foreign trader bought a plot (forged: {forged})");
            assert_eq!(pops[0].holding(68), 5.0, "every plot stays in domestic hands (forged: {forged})");
            assert_eq!(firms[0].holding(1), 1.0e6, "the foreign trader's coin is untouched (forged: {forged})");
        }
    }

    #[test]
    fn transfer_refuses_the_foreign_trader_on_either_side() {
        let mut pops = vec![pop_with(1, 68, 5.0, 100.0)];
        let mut firms = vec![foreign_trader_with_cash()];
        let id = firms[0].id;
        assert!(!transfer(&mut pops, &mut firms, Some(1), Actor::Firm(id), Actor::Pop(1), 1, 5.0));
        assert!(!transfer(&mut pops, &mut firms, Some(1), Actor::Pop(1), Actor::Firm(id), 1, 5.0));
        assert_eq!(pops[0].holding(68), 5.0);
        assert_eq!(firms[0].holding(68), 0.0);
    }

    #[test]
    fn acquire_goal_submits_real_auction_bid_and_buys_past_fifty_percent() {
        let mut factuals = Factuals::new();
        let coin = 1;
        factuals.goods.insert(coin, Good {
            id: coin, name: "coin".into(), class: None, decay_rate: 0.0, wear_rate: 0.0,
            decay_result: Default::default(), mass: 0.0, volume: 0.0,
            tags: Default::default(), categories: Default::default(), storage: Default::default(),
        });
        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(coin, 1.0);

        let mut seller = Pop::new(1);
        seller.property.insert(coin, crate::game::pop_property::PopPRow::new(0.0));
        let mut target = Firm::new(2, "Target".into());
        target.property.insert(coin, crate::game::firm::FirmPRow::new().with_quantity(100.0));
        let share_good = crate::game::share::mint_for_firm(&mut factuals, &mut target, &mut seller);
        // Give seller 5 shares and acquirer 5 shares (50% already), so buying 1 more crosses 50%.
        seller.property.get_mut(&share_good).unwrap().quantity = 5.0;
        target.property.get_mut(&share_good).unwrap().quantity = 0.0;
        target.shares_outstanding = 10.0;
        target.econ_modules.push(crate::game::econ_module::EconomicModule::new_share_registry(crate::game::econ_module::ShareRegistry::default_new()));
        target.budget.dividend = 10.0;
        market.set_amv(share_good, 20.0);
        seller.auction_notes.insert(share_good, crate::game::auction_note::AuctionNote { daily: 0.05, days: 5, bid: 15.0, ask: 18.0, ..Default::default() });

        let mut acquirer = Firm::new(1, "Acquirer".into());
        acquirer.personality.aggression = 0.8;
        acquirer.property.insert(coin, crate::game::firm::FirmPRow::new().with_quantity(1000.0));
        acquirer.property.insert(share_good, crate::game::firm::FirmPRow::new().with_quantity(5.0));
        acquirer.plan.steps = vec![crate::game::personality::FirmGoal::Acquire { firm: 2 }];
        acquirer.plan.current = 0;

        let mut pops = vec![seller];
        let mut firms = vec![acquirer, target];
        let intents = default_intents(&market, &factuals, &pops, &firms);
        let acq_intent = intents.iter().find(|i| i.actor == Actor::Firm(1) && i.good == share_good);
        assert!(acq_intent.and_then(|i| i.bid).is_some(), "Acquire goal must emit a real auction bid");

        use rand::SeedableRng;
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        run_auctions_with(&mut market, &factuals, &mut pops, &mut firms, &mut rng, &intents);
        assert!(firms[0].holding(share_good) >= 6.0, "Acquirer should buy past 50% (got {})", firms[0].holding(share_good));
    }

    #[test]
    fn default_intents_skip_shares_of_unlisted_dead_or_missing_firms() {
        let mut factuals = Factuals::new();
        let coin = 1;
        factuals.goods.insert(coin, Good {
            id: coin, name: "coin".into(), class: None, decay_rate: 0.0, wear_rate: 0.0,
            decay_result: Default::default(), mass: 0.0, volume: 0.0,
            tags: Default::default(), categories: Default::default(), storage: Default::default(),
        });
        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(coin, 1.0);

        let mut owner = Pop::new(1);
        let mut listed = Firm::new(2, "Listed".into());
        let mut unlisted = Firm::new(3, "Unlisted".into());
        let mut dead = Firm::new(4, "Dead listed".into());
        let listed_share = crate::game::share::mint_for_firm(&mut factuals, &mut listed, &mut owner);
        let unlisted_share = crate::game::share::mint_for_firm(&mut factuals, &mut unlisted, &mut owner);
        let dead_share = crate::game::share::mint_for_firm(&mut factuals, &mut dead, &mut owner);
        let registry = || crate::game::econ_module::EconomicModule::new_share_registry(
            crate::game::econ_module::ShareRegistry::default_new(),
        );
        listed.econ_modules.push(registry());
        dead.econ_modules.push(registry());
        dead.dead = true;
        // A retired firm's share good stays in the book after the firm is gone.
        let gone_share = crate::game::share::share_id(5);
        let mut gone = crate::game::share::abstract_share();
        gone.id = gone_share;
        factuals.goods.insert(gone_share, gone);
        owner.property.entry(coin).or_default().quantity = 100.0;

        let pops = vec![owner];
        let firms = vec![listed, unlisted, dead];
        let intents = default_intents(&market, &factuals, &pops, &firms);
        assert!(intents.iter().any(|i| i.good == listed_share), "a listed firm's shares still get intents");
        assert!(!intents.iter().any(|i| i.good == unlisted_share), "an unlisted firm's shares get no intents");
        assert!(!intents.iter().any(|i| i.good == dead_share), "a dead firm's shares get no intents");
        assert!(!intents.iter().any(|i| i.good == gone_share), "a retired firm's shares get no intents");
        let again = default_intents(&market, &factuals, &pops, &firms);
        assert_eq!(intents.len(), again.len());
        assert!(intents.iter().zip(&again).all(|(x, y)| x.actor == y.actor && x.good == y.good));
    }

    #[test]
    fn default_intents_skip_shares_of_dead_or_missing_firms() {
        let mut factuals = Factuals::new();
        let coin = 1;
        factuals.goods.insert(coin, Good {
            id: coin, name: "coin".into(), class: None, decay_rate: 0.0, wear_rate: 0.0,
            decay_result: Default::default(), mass: 0.0, volume: 0.0,
            tags: Default::default(), categories: Default::default(), storage: Default::default(),
        });
        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(coin, 1.0);

        let mut owner = Pop::new(1);
        let mut live = Firm::new(2, "Live".into());
        let mut dead = Firm::new(3, "Dead".into());
        let live_share = crate::game::share::mint_for_firm(&mut factuals, &mut live, &mut owner);
        let dead_share = crate::game::share::mint_for_firm(&mut factuals, &mut dead, &mut owner);
        // List both firms so this test isolates the dead and retired cases.
        for firm in [&mut live, &mut dead] {
            firm.econ_modules.push(crate::game::econ_module::EconomicModule::new_share_registry(
                crate::game::econ_module::ShareRegistry::default_new(),
            ));
        }
        dead.dead = true;
        // A retired firm's share good stays in the book after the firm is gone.
        let gone_share = crate::game::share::share_id(4);
        let mut gone = crate::game::share::abstract_share();
        gone.id = gone_share;
        factuals.goods.insert(gone_share, gone);
        owner.property.entry(coin).or_default().quantity = 100.0;
        owner.property.entry(dead_share).or_default().quantity = 2.0;
        owner.property.entry(gone_share).or_default().quantity = 2.0;

        let pops = vec![owner];
        let firms = vec![live, dead];
        let intents = default_intents(&market, &factuals, &pops, &firms);
        assert!(intents.iter().any(|i| i.good == live_share), "a live firm's shares still get intents");
        assert!(!intents.iter().any(|i| i.good == dead_share), "a dead firm's shares get no intents");
        assert!(!intents.iter().any(|i| i.good == gone_share), "a retired firm's shares get no intents");
        // Same inputs, same intents.
        let again = default_intents(&market, &factuals, &pops, &firms);
        assert_eq!(intents.len(), again.len());
        assert!(intents.iter().zip(&again).all(|(x, y)| x.actor == y.actor && x.good == y.good));
    }
}
