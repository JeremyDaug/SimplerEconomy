//! The market side of the economic modules: posting asks, buying off the
//! posted offers, and settling the day after the shops.
//!
//! This is the host-level walk. It takes each host's modules out for the
//! duration of a step, so the module can read and write the host without a
//! double borrow, and puts them back. With no module on any firm nothing
//! here does anything.

use std::collections::{BTreeMap};
use crate::game::util::{HashMap, HashSet};

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::{Pop, SellOffer, ShopBook};
use crate::game::trade::{offer_available, offer_price};

use super::constants::{EPS, MIN_LOT};
use super::{BuyOrder, EconomicModule};

/// One offer's share of a planned purchase.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fill {
    /// Index of the offer in the day's offers.
    offer: usize,
    /// Whole units to take.
    take: f64,
    /// The ask a unit costs.
    price: f64,
}

/// # Run Market Phase
///
/// The market-phase step of every host's modules: they post what they sell,
/// then buy what is cheap, off the day's posted offers.
///
/// Runs in [`Market::market_day`] after the morning's offers are posted and
/// before trade across the border, so the border's exports can meet the
/// modules' asks. For each live firm with a module that trades on the market,
/// lowest id first:
///
/// 1. **Open.** The module's books are reconciled against the firm's real
///    holdings, see [`EconomicModule::open_day`].
/// 2. **Sell.** Each sale plan, see [`EconomicModule::sale_plans`], becomes a
///    sell offer of whole units out of the firm's unreserved stock, with the
///    plan's floor as the firm's ask floor for the day. A banned good, and a
///    good `nation` does not charter the firm to sell, is left out.
/// 3. **Ask.** [`Market::post_asks`] sets every seller's ask, so the buys below
///    meet today's real asks.
/// 4. **Buy.** Each buy order, see [`EconomicModule::buy_orders`], takes the
///    cheapest asks at or under its limit price, whole units, cut to what the
///    firm can pay. The firm pays each seller real coin, so the coin ledger
///    balances, and the sale is booked on `sales` and `book` as any buy is. A
///    banned good is not bought. A merchant never buys its own offer.
/// 5. **Re-offer.** Once every merchant has bought, each one lists the units
///    it bought today for sale the same day, see
///    [`EconomicModule::same_day_plans`], on top of any offer it already has
///    in that good, at an ask floor of cost plus margin, and the asks are
///    posted again. Later buyers, the border merchants, the firms and the
///    pops, can then take them the day they were bought, with no night's rot.
///    Merchants re-offer after all the buys, so none buys another's re-offer
///    the same morning.
/// 6. **Store.** Last, each trader that holds stock buys storage services, see
///    [`EconomicModule::storage_orders`], from the cheapest asks at or under
///    its limit, and books the spend, see [`EconomicModule::record_storage`].
///    Tonight's decay step spends the bays it holds, see
///    [`crate::game::storage`]. A short bid counts as a stand-in demand
///    signal for the founder.
///
/// With no principal currency nothing happens.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_market_phase(
    market: &mut Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    offers: &mut Vec<SellOffer>,
    nation: Option<&Nation>,
    banned: &HashSet<usize>,
    sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    book: &mut ShopBook,
) {
    let Some(coin) = market.principal() else {
        return;
    };
    let mut traders: Vec<usize> = (0..firms.len())
        .filter(|&at| !firms[at].is_dead() && firms[at].econ_modules.iter().any(EconomicModule::trades_on_market))
        .collect();
    if traders.is_empty() {
        return;
    }
    traders.sort_by_key(|&at| firms[at].id);
    // Morning: open the books and offer what the plans sell.
    for &at in &traders {
        let id = firms[at].id;
        let mut modules = std::mem::take(&mut firms[at].econ_modules);
        for module in modules.iter_mut().filter(|m| m.trades_on_market()) {
            module.open_day(market, factuals, &|good| firms[at].holding(good));
            for plan in module.sale_plans(market, factuals) {
                let categories = factuals.get_good(plan.good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
                if banned.contains(&plan.good) || nation.is_some_and(|n| !n.may_sell_with_ownership(Actor::Firm(id), plan.good, categories, Some(&market.ownership_graph))) {
                    continue;
                }
                let available = firms[at].property.get(&plan.good).map_or(0.0, |row| row.available());
                // One offer per seller and good: a second listing would let buyers take
                // more than the seller holds, since a sale lowers only the first offer.
                let existing = offers.iter().position(|o| o.seller == Actor::Firm(id) && o.good == plan.good);
                let already = existing.map_or(0.0, |i| offers[i].amount);
                let amount = (already + plan.amount).min(available.floor());
                if amount - already < MIN_LOT {
                    continue;
                }
                let floor = firms[at].deal.ask_floor.get(&plan.good).copied().unwrap_or(0.0).max(plan.floor);
                firms[at].deal.ask_floor.insert(plan.good, floor);
                match existing {
                    Some(i) => offers[i].amount = amount,
                    None => offers.push(SellOffer { seller: Actor::Firm(id), good: plan.good, amount }),
                }
            }
        }
        firms[at].econ_modules = modules;
    }
    // Every seller's ask for the day, so the buys meet real asks.
    market.post_asks(factuals, pops, firms, offers);
    // Day: buy what is cheap. The buyer steps out of the slice while it
    // pays the other sellers.
    let mut bought_today: Vec<(usize, Vec<BTreeMap<usize, f64>>)> = Vec::new();
    for &at in &traders {
        let mut trader = std::mem::replace(&mut firms[at], Firm::new(usize::MAX, String::new()));
        let buyer = Actor::Firm(trader.id);
        let mut modules = std::mem::take(&mut trader.econ_modules);
        let mut bought_by_module: Vec<BTreeMap<usize, f64>> = Vec::new();
        for module in modules.iter_mut().filter(|m| m.trades_on_market()) {
            let mut bought: BTreeMap<usize, f64> = BTreeMap::new();
            let orders = {
                let supply = |good: usize| -> f64 {
                    if banned.contains(&good) {
                        return 0.0;
                    }
                    offers
                        .iter()
                        .filter(|offer| offer.good == good && offer.seller != buyer)
                        .map(|offer| offer_available(offer, pops, firms))
                        .sum()
                };
                match &*module {
                    // A bank buys its clerical work, net of what it holds.
                    EconomicModule::Bank(bank) => {
                        bank.overhead_orders(trader.holding(coin), market, factuals, &|good| trader.holding(good))
                    }
                    EconomicModule::CheckingBank(cb) => {
                        cb.overhead_orders(trader.holding(coin), market, factuals, &|good| trader.holding(good))
                    }
                    EconomicModule::ShareRegistry(reg) => {
                        reg.overhead_orders(trader.holding(coin), market, factuals, &|good| trader.holding(good))
                    }
                    other => other.buy_orders(trader.holding(coin), market, factuals, &supply),
                }
            };
            let is_overhead = matches!(&*module, EconomicModule::Bank(_) | EconomicModule::CheckingBank(_) | EconomicModule::ShareRegistry(_));
            for order in orders {
                let wage = trader.checking_bank_account().is_some() && super::checking_pay::is_wage_good(factuals, order.good);
                let funds = if wage && !is_overhead {
                    trader.holding(coin) + trader.checking_balance()
                } else {
                    trader.holding(coin)
                };
                let fills = plan_buy(market, pops, firms, offers, &order, funds, buyer);
                let (units, paid) = execute_fills_with(coin, &mut trader, pops, firms, offers, order.good, &fills, sales, book, wage);
                if units > 0.0 {
                    trader.receive_good(order.good, units);
                    module.record_buy(order.good, units, paid);
                    *bought.entry(order.good).or_insert(0.0) += units;
                }
                if is_overhead {
                    // A bank's bid shows demand for the goods it needs. The stand-in
                    // bid is at the market price, not the bank's higher limit, so
                    // an unmet bid does not push the price up day after day.
                    let stand_in = BuyOrder { max_price: market.price(order.good), ..order };
                    note_storage_demand(market, offers, book, &stand_in, units, buyer);
                }
            }
            bought_by_module.push(bought);
        }
        trader.econ_modules = modules;
        firms[at] = trader;
        bought_today.push((at, bought_by_module));
    }
    // Re-offer today's purchases the same day, after every merchant has bought.
    let mut reoffered = false;
    for (at, bought_by_module) in bought_today {
        let id = firms[at].id;
        let mut plans = Vec::new();
        for (module, bought) in firms[at].econ_modules.iter().filter(|m| m.trades_on_market()).zip(&bought_by_module) {
            plans.extend(module.same_day_plans(bought, market, factuals));
        }
        for plan in plans {
            let categories = factuals.get_good(plan.good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
            if banned.contains(&plan.good) || nation.is_some_and(|n| !n.may_sell_with_ownership(Actor::Firm(id), plan.good, categories, Some(&market.ownership_graph))) {
                continue;
            }
            let held = firms[at].property.get(&plan.good).map_or(0.0, |row| row.available()).floor();
            let existing = offers.iter().position(|o| o.seller == Actor::Firm(id) && o.good == plan.good);
            let already = existing.map_or(0.0, |i| offers[i].amount);
            let amount = (already + plan.amount).min(held);
            if amount - already < MIN_LOT {
                continue;
            }
            match existing {
                Some(i) => offers[i].amount = amount,
                None => offers.push(SellOffer { seller: Actor::Firm(id), good: plan.good, amount }),
            }
            let floor = firms[at].deal.ask_floor.get(&plan.good).copied().unwrap_or(0.0).max(plan.floor);
            firms[at].deal.ask_floor.insert(plan.good, floor);
            reoffered = true;
        }
    }
    if reoffered {
        // The new offers need their asks before the border and the shops meet them.
        market.post_asks(factuals, pops, firms, offers);
    }
    // Storage: with the day's stock settled, buy the cover that stock needs tonight.
    for &at in &traders {
        let mut trader = std::mem::replace(&mut firms[at], Firm::new(usize::MAX, String::new()));
        let buyer = Actor::Firm(trader.id);
        let mut modules = std::mem::take(&mut trader.econ_modules);
        for module in modules.iter_mut().filter(|m| m.trades_on_market()) {
            let on_hand: HashMap<usize, f64> = trader.property.iter().map(|(&good, row)| (good, row.holding())).collect();
            for order in module.storage_orders(trader.holding(coin), market, factuals, &|good| on_hand.get(&good).copied().unwrap_or(0.0)) {
                let fills = plan_buy(market, pops, firms, offers, &order, trader.holding(coin), buyer);
                let (units, paid) = execute_fills(coin, &mut trader, pops, firms, offers, order.good, &fills, sales, book);
                if units > 0.0 {
                    trader.receive_good(order.good, units);
                    module.record_storage(order.good, units, paid);
                }
                note_storage_demand(market, offers, book, &order, units, buyer);
            }
        }
        trader.econ_modules = modules;
        firms[at] = trader;
    }
}

/// # Note Storage Demand
///
/// Puts a storage order on the day's book, so the market and the firm founder
/// can see demand for a service that has no seller yet.
///
/// What a founder reads depends on why the order fell short. Units filled
/// count as sought and wanted, by a firm. With **no seller at all** the whole
/// order counts, so a service nobody makes yet shows a gap a founder can fill.
/// With a seller asking **over the limit** the short units are priced out at
/// the order's limit price instead, and do not count as sought: the market
/// has supply, the buyer will not pay for it, and a founder should read that
/// as a price too high, not a shortage, see [`crate::game::market::Market::expected_price`].
/// Either way the limit is a stand-in bid, so a price above what the merchant
/// will pay falls toward it. Returns nothing.
pub(super) fn note_storage_demand(
    market: &Market,
    offers: &[SellOffer],
    book: &mut ShopBook,
    order: &BuyOrder,
    filled: f64,
    buyer: Actor,
) {
    let good = order.good;
    let short = (order.units - filled).max(0.0);
    let asked = offers
        .iter()
        .filter(|offer| offer.good == good && offer.amount > 0.0 && offer.seller != buyer)
        .map(|offer| offer_price(market, offer))
        .fold(f64::INFINITY, f64::min);
    let counted = if asked.is_finite() { filled } else { order.units };
    if counted > 0.0 {
        *book.sought.entry(good).or_insert(0.0) += counted;
        *book.firm_sought.entry(good).or_insert(0.0) += counted;
        *book.wanted.entry(good).or_insert(0.0) += counted;
    }
    if short < MIN_LOT {
        return;
    }
    if asked.is_finite() {
        let row = book.deal.priced_out.entry(good).or_insert((0.0, 0.0, 0));
        row.0 += short;
        row.1 += order.max_price;
        row.2 += 1;
    }
    let row = book.deal.stand_in.entry(good).or_insert((0.0, 0));
    row.0 += order.max_price;
    row.1 += 1;
}

/// # Plan Buy
///
/// Plans a purchase of `order` off the posted `offers`.
///
/// Offers go cheapest first, `buyer`'s own offers are skipped, an offer asking
/// more than the order's limit price ends the plan, and `cash` caps the spend.
/// Each take is cut to whole units. Returns the fills. The plan changes nothing.
pub(super) fn plan_buy(
    market: &Market,
    pops: &[Pop],
    firms: &[Firm],
    offers: &[SellOffer],
    order: &BuyOrder,
    cash: f64,
    buyer: Actor,
) -> Vec<Fill> {
    let mut by_price: Vec<(f64, usize)> = offers
        .iter()
        .enumerate()
        .filter(|(_, offer)| offer.good == order.good && offer.amount > 0.0 && offer.seller != buyer)
        .map(|(at, offer)| (offer_price(market, offer), at))
        .collect();
    by_price.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut fills = Vec::new();
    let mut still = order.units;
    let mut cash_left = cash;
    for (price, at) in by_price {
        if still < MIN_LOT || price > order.max_price + EPS {
            break;
        }
        let mut take = still.min(offer_available(&offers[at], pops, firms));
        if price > 0.0 {
            take = take.min(cash_left / price);
        }
        take = take.floor();
        if take < MIN_LOT {
            continue;
        }
        still -= take;
        cash_left -= take * price;
        fills.push(Fill { offer: at, take, price });
    }
    fills
}

/// # Execute Fills
///
/// Carries out a plan: `trader` pays each seller real coin and the units leave
/// the seller.
///
/// The goods are not added to `trader`, the caller adds them. A fill is cut to
/// what the seller still has and the trader can pay, and a fill that cuts to
/// under a whole unit is skipped. Each sale goes onto the day's `sales` and
/// the `book`, as any buy does, and the offer is reduced by what was taken.
/// Returns the units and coin that moved.
/// # Execute Fills
///
/// Pays every fill in coin on hand, see [execute_fills_with]. Returns the
/// units and coin that moved.
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_fills(
    coin: usize,
    trader: &mut Firm,
    pops: &mut [Pop],
    firms: &mut [Firm],
    offers: &mut [SellOffer],
    good: usize,
    fills: &[Fill],
    sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    book: &mut ShopBook,
) -> (f64, f64) {
    execute_fills_with(coin, trader, pops, firms, offers, good, fills, sales, book, false)
}

/// # Execute Fills With Checking
///
/// Carries out a plan as [execute_fills] does. When [use_checking] is set,
/// these fills pay wages from the trader's primary checking account first and
/// its cash for the remainder. Returns the units and coin paid.
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_fills_with(
    coin: usize,
    trader: &mut Firm,
    pops: &mut [Pop],
    firms: &mut [Firm],
    offers: &mut [SellOffer],
    good: usize,
    fills: &[Fill],
    sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    book: &mut ShopBook,
    use_checking: bool,
) -> (f64, f64) {
    let mut units = 0.0;
    let mut spent = 0.0;
    for fill in fills {
        let offer = offers[fill.offer];
        let mut take = fill.take.min(offer_available(&offer, pops, firms));
        let buyer = Actor::Firm(trader.get_id());
        let checking = if use_checking && fill.price > 0.0 {
            super::checking_pay::checking_spendable(
                &super::checking_pay::SliceBooks::detached(pops, firms, trader),
                buyer, offer.seller, take.max(0.0) * fill.price, coin, false,
            )
        } else {
            0.0
        };
        if fill.price > 0.0 {
            let funds = if checking > 0.0 { trader.holding(coin) + checking } else { trader.holding(coin) };
            take = take.min(funds / fill.price);
        }
        take = take.floor();
        if take < MIN_LOT {
            continue;
        }
        // Don't pay when the seller is an unsupported actor kind.
        if use_checking && !matches!(offer.seller, Actor::Pop(_) | Actor::Firm(_)) {
            continue;
        }
        let from_checking = if checking > 0.0 {
            super::checking_pay::pay_checking_portion(
                &mut super::checking_pay::SliceBooks::detached(pops, firms, trader),
                buyer, offer.seller, coin, take * fill.price, false,
            )
        } else {
            0.0
        };
        let cash_want = if from_checking > 0.0 { (take * fill.price - from_checking).max(0.0) } else { take * fill.price };
        let cash_paid = trader.release_good(coin, cash_want);
        let paid = if from_checking > 0.0 { from_checking + cash_paid } else { cash_paid };
        match offer.seller {
            Actor::Pop(id) => {
                let pop = pops.iter_mut().find(|p| p.id == id).expect("seller checked");
                let row = pop.property.get_mut(&good).expect("seller row checked");
                row.spend_aged_first(take);
                row.quantity -= take;
                row.sold += take;
                pop.receive_payment(coin, cash_paid);
            }
            Actor::Firm(id) => {
                let seller = firms.iter_mut().find(|f| f.id == id).expect("seller checked");
                let row = seller.property.get_mut(&good).expect("seller row checked");
                row.spend_aged_first(take);
                row.quantity -= take;
                row.sold += take;
                seller.budget.sold_value += paid;
                seller.receive_good(coin, cash_paid);
            }
            _ => continue,
        }
        offers[fill.offer].amount = (offer.amount - take).max(0.0);
        let entry = sales.entry((offer.seller, good)).or_insert((0.0, 0.0));
        entry.0 += take;
        entry.1 += paid;
        *book.volume.entry(good).or_insert(0.0) += take;
        *book.deal.traded_units.entry(good).or_insert(0.0) += take;
        *book.deal.traded_value.entry(good).or_insert(0.0) += paid;
        units += take;
        spent += paid;
    }
    (units, spent)
}

/// # Settle Market Day
///
/// The settlement of every host's modules after the day's shops.
///
/// `sold` is the units and coin value each seller gave today, see
/// [`crate::game::deal::DealDay::sold`]. Each live firm's modules close their
/// day on what the firm sold, see [`EconomicModule::close_day`], and the cost
/// basis of the goods sold is booked as the firm's input cost, so its
/// profit is revenue less what the stock cost. Returns nothing.
pub(crate) fn settle_market_day(
    market: &Market,
    factuals: &Factuals,
    firms: &mut [Firm],
    sold: &HashMap<(Actor, usize), (f64, f64)>,
) {
    for firm in firms.iter_mut().filter(|firm| !firm.is_dead() && !firm.econ_modules.is_empty()) {
        let id = firm.id;
        let lookup = |good: usize| sold.get(&(Actor::Firm(id), good)).copied().unwrap_or((0.0, 0.0));
        let cash = market.principal().map_or(0.0, |coin| firm.holding(coin));
        let mut cogs = 0.0;
        for module in firm.econ_modules.iter_mut().filter(|m| m.trades_on_market()) {
            cogs += module.close_day(&lookup, market, factuals);
            module.track_capital(cash, market, factuals);
        }
        firm.budget.input_cost += cogs;
    }
}
