//! The market side of managerial complexity: each firm buys the managerial
//! work its complexity needs, uses it, and sets its fulfillment.
//!
//! See [`super::management`] for the score, the need and the fulfillment. This
//! is the day step. It runs in [`crate::game::market::Market::market_day`]
//! right after [`super::run_market_phase`], off the same posted offers.
//!
//! For each live firm that is not exempt, see [`super::management::is_exempt`],
//! lowest id first:
//!
//! 1. **Score.** The firm's [`ManagementState`] gets today's complexity and its
//!    need for managerial work.
//! 2. **In-house stock.** Managerial work the firm already holds, such as
//!    what its own support line made, is used first: up to what is left of
//!    the need after its credit is removed from its holdings with
//!    [`Firm::release_good`], and its own posted offers of the good are cut
//!    to what it still holds, so it never buys from or sells itself.
//! 3. **Buy.** The firm bids for the whole units it is short of, after its
//!    credit, at up to `price_mult` times the market price, and spends no more
//!    than `cash_share` of its coin. Each unit is paid for with real coin to a
//!    real seller, so the coin ledger balances, and the sale goes on the day's
//!    sales and book. The bid shows on the book as demand, at the market price.
//! 4. **Use.** What it bought joins its credit, the day's need is taken from
//!    the credit, and the rest carries over. The good is consumed, never
//!    conjured: the managerial work was someone's stock, and the coin went to
//!    that someone.
//! 5. **Book.** The coin paid is booked as the firm's input cost, so its profit
//!    is after management. Fulfillment is the share of the need met, held
//!    within `min_fulfillment` to 1.
//!
//! A firm with no overhead today spends nothing and has fulfillment 1. A world
//! without managerial work has no overhead, and a banned good is not bought.

use crate::game::util::{HashMap, HashSet};

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::pop::{Pop, SellOffer, ShopBook};

use super::constants::MIN_LOT;
use super::management::{complexity, is_exempt, managerial_work_good, net_demand, oversight_complexity, ManagementState};
use super::market_phase::{execute_fills_with, note_storage_demand, plan_buy};
use super::BuyOrder;

/// # Run Management Phase
///
/// Each firm with managerial overhead buys, uses and settles its managerial
/// work for the day. See the module docs. Does nothing with no principal
/// currency.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_management_phase(
    market: &Market,
    factuals: &Factuals,
    pops: &mut [Pop],
    firms: &mut [Firm],
    offers: &mut Vec<SellOffer>,
    banned: &HashSet<usize>,
    sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    book: &mut ShopBook,
) {
    let Some(coin) = market.principal() else {
        return;
    };
    let cfg = &factuals.config.firm.management;
    let work_good = managerial_work_good(factuals);
    let sub_cfg = &factuals.config.firm.subfirm;
    let mut order: Vec<usize> = (0..firms.len()).filter(|&at| !is_exempt(&firms[at], market)).collect();
    order.sort_by_key(|&at| firms[at].id);
    // Precompute each firm's own complexity (excluding oversight) so parent
    // oversight never double-counts or recurses on cycles.
    let mut own_complexities: HashMap<usize, f64> = HashMap::default();
    for &at in &order {
        own_complexities.insert(firms[at].id, complexity(&firms[at], factuals, None).total);
    }
    for at in order {
        let fid = firms[at].id;
        let own = own_complexities.get(&fid).copied().unwrap_or(0.0);
        let ov = oversight_complexity(fid, &market.ownership_graph, &own_complexities, sub_cfg);
        let total_score = own + ov;
        // The owners' time given today, see `run_owner_management_labor`.
        let buffer = firms[at].management.owner_buffer;
        // A good the world lacks is no need.
        let need = if work_good.is_some() { net_demand(cfg, total_score, buffer) } else { 0.0 };
        {
            let state: &mut ManagementState = &mut firms[at].management;
            state.complexity = total_score;
            state.oversight_complexity = ov;
            state.work_need = need;
            state.paid_today = 0.0;
        }
        let Some(good) = work_good.filter(|_| need > 0.0) else {
            firms[at].management.fulfillment = 1.0;
            continue;
        };
        // Buy: the whole units short of the credit.
        let mut trader = std::mem::replace(&mut firms[at], Firm::new(usize::MAX, String::new()));
        // In-house stock first: managerial work the firm made itself (a
        // support line) is used before any is bought, so a firm never has to
        // buy its own output. It is removed from the firm's holdings, and its
        // own offers of it are trimmed to what is left.
        let own_used = trader
            .holding(good)
            .min((need - trader.management.work_credit).max(0.0))
            .max(0.0);
        let own_used = if own_used > 0.0 { trader.release_good(good, own_used) } else { 0.0 };
        if own_used > 0.0 {
            let left = trader.holding(good);
            for offer in offers.iter_mut().filter(|o| o.good == good && o.seller == Actor::Firm(trader.id)) {
                offer.amount = offer.amount.min(left);
            }
        }
        let buyer = Actor::Firm(trader.id);
        let use_checking = trader.checking_bank_account().is_some();
        let funds = if use_checking {
            trader.holding(coin).max(0.0) + trader.checking_balance()
        } else {
            trader.holding(coin)
        };
        let budget = cfg.cash_share * funds.max(0.0);
        let (mut got, mut paid) = (0.0, 0.0);
        let price = market.price(good);
        let short = (need - trader.management.work_credit - own_used).max(0.0).ceil();
        // A firm that can pay the market price for one unit is not locked out
        // just because price_mult times the price is over its budget: its
        // limit is then its budget, at least the market price.
        let mut max_price = price * cfg.price_mult;
        if short > 0.0 && price > 0.0 && budget >= price && budget < max_price {
            max_price = budget;
        }
        if max_price.is_finite() && max_price > 0.0 && !banned.contains(&good) {
            let units = short.min((budget / max_price).floor());
            if units >= MIN_LOT {
                let buy = BuyOrder { good, max_price, units };
                let fills = plan_buy(market, pops, firms, offers, &buy, funds, buyer);
                let (filled, spent) = execute_fills_with(coin, &mut trader, pops, firms, offers, good, &fills, sales, book, use_checking);
                got += filled;
                paid += spent;
                // An unmet bid goes on the book as a stand-in bid one deal
                // step (deal.step_max) over the market price, so with no
                // seller the price climbs a step a day instead of doubling.
                // It is capped by the firm's limit and by what its daily
                // management budget can bear per unit it needs
                // (budget / short), so a firm short of coin cannot push the
                // price past what it can pay.
                let step_price = price * (1.0 + factuals.config.deal.step_max);
                let mut stand_in_price = step_price.min(buy.max_price);
                if short > 0.0 {
                    stand_in_price = stand_in_price.min(budget / short);
                }
                if stand_in_price.is_finite() && stand_in_price > 0.0 {
                    let stand_in = BuyOrder { max_price: stand_in_price, ..buy };
                    note_storage_demand(market, offers, book, &stand_in, filled, buyer);
                }
            }
        }
        // Use: what was bought joins the credit and the day's need comes off it.
        let state = &mut trader.management;
        let have = state.work_credit + own_used + got;
        let used = have.min(need);
        state.work_credit = (have - used).max(0.0);
        let met = if need > 0.0 { (used / need).min(1.0) } else { 1.0 };
        state.fulfillment = met.clamp(cfg.min_fulfillment, 1.0);
        state.paid_today = paid;
        state.spent_total += paid;
        state.work_used += used;
        if met < 1.0 - 1e-9 {
            state.short_days += 1;
        }
        // Book: the coin is a running cost.
        trader.budget.input_cost += paid;
        firms[at] = trader;
    }
}
