//! The market side of managerial complexity: each firm buys the clerical work
//! and paper its complexity needs, uses them, and sets its fulfillment.
//!
//! See [`super::management`] for the score, the need and the fulfillment. This
//! is the day step. It runs in [`crate::game::market::Market::market_day`]
//! right after [`super::run_market_phase`], off the same posted offers.
//!
//! For each live firm that is not exempt, see [`super::management::is_exempt`],
//! lowest id first:
//!
//! 1. **Score.** The firm's [`ManagementState`] gets today's complexity and its
//!    need for clerical work and paper.
//! 2. **Buy.** The firm bids for the whole units it is short of, after its
//!    credit, at up to `price_mult` times the market price, and spends no more
//!    than `cash_share` of its coin. Each unit is paid for with real coin to a
//!    real seller, so the coin ledger balances, and the sale goes on the day's
//!    sales and book. The bid shows on the book as demand, at the market price.
//! 3. **Use.** What it bought joins its credit, the day's need is taken from
//!    the credit, and the rest carries over. The goods are consumed, never
//!    conjured: the clerical work and paper were someone's stock, and the coin
//!    went to that someone.
//! 4. **Book.** The coin paid is booked as the firm's input cost, so its profit
//!    is after management. Fulfillment is the weighted share of the need met,
//!    held within `min_fulfillment` to 1.
//!
//! A firm with no overhead today spends nothing and has fulfillment 1. A good
//! the world does not define counts as met, and a banned good is not bought.
//! A firm that holds clerical work or paper for another use, a bank buying its
//! own overhead for example, is not touched: only what this step bought is
//! used.

use std::collections::{HashMap, HashSet};

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::pop::{Pop, SellOffer, ShopBook};

use super::bank::overhead_goods;
use super::constants::MIN_LOT;
use super::management::{complexity, is_exempt, overhead_need};
use super::market_phase::{execute_fills, note_storage_demand, plan_buy};
use super::BuyOrder;

/// # Run Management Phase
///
/// Each firm with managerial overhead buys, uses and settles its clerical work
/// and paper for the day. See the module docs. Does nothing with no principal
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
    let (clerical_good, paper_good) = overhead_goods(factuals);
    let mut order: Vec<usize> = (0..firms.len()).filter(|&at| !is_exempt(&firms[at], market)).collect();
    order.sort_by_key(|&at| firms[at].id);
    for at in order {
        let score = complexity(&firms[at], factuals, None);
        let (clerical_need, paper_need) = overhead_need(cfg, score.total);
        // A good the world lacks is no need.
        let clerical_need = if clerical_good.is_some() { clerical_need } else { 0.0 };
        let paper_need = if paper_good.is_some() { paper_need } else { 0.0 };
        {
            let state = &mut firms[at].management;
            state.complexity = score.total;
            state.clerical_need = clerical_need;
            state.paper_need = paper_need;
            state.paid_today = 0.0;
        }
        if clerical_need <= 0.0 && paper_need <= 0.0 {
            firms[at].management.fulfillment = 1.0;
            continue;
        }
        // Buy: the whole units short of the credit.
        let mut trader = std::mem::replace(&mut firms[at], Firm::new(usize::MAX, String::new()));
        let buyer = Actor::Firm(trader.id);
        let mut budget = cfg.cash_share * trader.holding(coin).max(0.0);
        let (mut got_clerical, mut got_paper, mut paid) = (0.0, 0.0, 0.0);
        let wants = [
            (clerical_good, clerical_need, trader.management.clerical_credit),
            (paper_good, paper_need, trader.management.paper_credit),
        ];
        for (good, need, credit) in wants {
            let Some(good) = good else { continue };
            let max_price = market.price(good) * cfg.price_mult;
            if !(max_price.is_finite() && max_price > 0.0) || banned.contains(&good) {
                continue;
            }
            let short = (need - credit).max(0.0).ceil();
            let units = short.min((budget / max_price).floor());
            if units < MIN_LOT {
                continue;
            }
            budget -= units * max_price;
            let buy = BuyOrder { good, max_price, units };
            let fills = plan_buy(market, pops, firms, offers, &buy, trader.holding(coin), buyer);
            let (filled, spent) = execute_fills(coin, &mut trader, pops, firms, offers, good, &fills, sales, book);
            if Some(good) == clerical_good {
                got_clerical += filled;
            } else {
                got_paper += filled;
            }
            paid += spent;
            // The bid shows demand for the good at the market price, so an
            // unmet bid does not push the price up day after day.
            let stand_in = BuyOrder { max_price: market.price(good), ..buy };
            note_storage_demand(market, offers, book, &stand_in, filled, buyer);
        }
        // Use: what was bought joins the credit and the day's need comes off it.
        let state = &mut trader.management;
        let clerical_have = state.clerical_credit + got_clerical;
        let paper_have = state.paper_credit + got_paper;
        let clerical_used = if clerical_good.is_some() { clerical_have.min(clerical_need) } else { 0.0 };
        let paper_used = if paper_good.is_some() { paper_have.min(paper_need) } else { 0.0 };
        state.clerical_credit = (clerical_have - clerical_used).max(0.0);
        state.paper_credit = (paper_have - paper_used).max(0.0);
        let met = |used: f64, need: f64| if need > 0.0 { (used / need).min(1.0) } else { 1.0 };
        let clerical_met = met(clerical_used, clerical_need);
        let paper_met = met(paper_used, paper_need);
        let share = cfg.clerical_weight * clerical_met + (1.0 - cfg.clerical_weight) * paper_met;
        state.fulfillment = share.clamp(cfg.min_fulfillment, 1.0);
        state.paid_today = paid;
        state.spent_total += paid;
        state.clerical_used += clerical_used;
        state.paper_used += paper_used;
        if clerical_met < 1.0 - 1e-9 || paper_met < 1.0 - 1e-9 {
            state.short_days += 1;
        }
        // Book: the coin is a running cost.
        trader.budget.input_cost += paid;
        firms[at] = trader;
    }
}
