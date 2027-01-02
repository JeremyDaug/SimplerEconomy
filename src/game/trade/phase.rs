//! The working state of one day's trade phase and the buy, import and export
//! steps it takes.

use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::{Pop, SellOffer, ShopBook};

use super::*;

/// One offer's share of a planned purchase.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fill {
    pub(super) offer: usize,
    pub(super) take: f64,
    pub(super) price: f64,
}

/// A good the phase will try to trade today.
#[derive(Debug, Clone, Copy)]
pub(super) struct Candidate {
    pub(super) op: Opportunity,
    pub(super) left: f64,
}

/// # Offer Available
///
/// Units `offer`'s seller can give: the offer, held to the seller's unreserved
/// stock. 0 for a seller that is not in `pops` or `firms`.
pub(crate) fn offer_available(offer: &SellOffer, pops: &[Pop], firms: &[Firm]) -> f64 {
    let held = match offer.seller {
        Actor::Pop(id) => pops
            .iter()
            .find(|p| p.id == id)
            .and_then(|p| p.property.get(&offer.good))
            .map(|row| (row.quantity - row.reserved).max(0.0)),
        Actor::Firm(id) => firms
            .iter()
            .find(|f| f.id == id)
            .and_then(|f| f.property.get(&offer.good))
            .map(|row| (row.quantity - row.reserve).max(0.0)),
        _ => None,
    };
    held.unwrap_or(0.0).min(offer.amount).max(0.0)
}

/// # Offer Price
///
/// What a buyer pays one unit from `offer`: the seller's posted ask, or the
/// market price when it has none. Time costs [`Market::time_price`].
pub(crate) fn offer_price(market: &Market, offer: &SellOffer) -> f64 {
    if offer.good == TIME {
        return market.time_price;
    }
    market
        .deal_asks
        .get(&(offer.seller, offer.good))
        .copied()
        .unwrap_or_else(|| market.price(offer.good))
        .max(MIN_PRICE)
}

/// Everything a day's trade reads and writes.
pub(super) struct Phase<'a> {
    pub(super) market: &'a Market,
    pub(super) factuals: &'a Factuals,
    pub(super) ext: &'a mut ExternalMarket,
    pub(super) pops: &'a mut [Pop],
    pub(super) firms: &'a mut [Firm],
    pub(super) offers: &'a mut Vec<SellOffer>,
    pub(super) nation: Option<&'a mut Nation>,
    pub(super) sales: &'a mut HashMap<(Actor, usize), (f64, f64)>,
    pub(super) book: &'a mut ShopBook,
    pub(super) coin: usize,
}

impl Phase<'_> {
    /// # Plan Buy
    ///
    /// Plans a purchase of up to `want` units of `good` off the posted offers.
    ///
    /// Offers go cheapest first, an offer of `buyer` itself is skipped, and
    /// an offer asking more than `max_price` is left. `cash` caps the spend.
    /// With `whole`, each take is cut to whole units. Returns the fills. The
    /// plan changes nothing.
    fn plan_buy(&self, good: usize, want: f64, max_price: Option<f64>, cash: f64, buyer: Actor, whole: bool) -> Vec<Fill> {
        let mut order: Vec<(f64, usize)> = self
            .offers
            .iter()
            .enumerate()
            .filter(|(_, offer)| offer.good == good && offer.amount > 0.0 && offer.seller != buyer)
            .map(|(at, offer)| (offer_price(self.market, offer), at))
            .collect();
        order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        let mut fills = Vec::new();
        let mut still = want;
        let mut cash_left = cash;
        for (price, at) in order {
            if still <= EPS_TIGHT {
                break;
            }
            if max_price.is_some_and(|max| price > max + EPS_TIGHT) {
                break;
            }
            let mut take = still.min(offer_available(&self.offers[at], self.pops, self.firms));
            if price > 0.0 {
                take = take.min(cash_left / price);
            }
            if whole {
                take = take.floor();
            }
            if take <= EPS_TIGHT {
                continue;
            }
            still -= take;
            cash_left -= take * price;
            fills.push(Fill { offer: at, take, price });
        }
        fills
    }

    /// # Fills Cost
    ///
    /// The coin and units a plan comes to.
    fn fills_total(fills: &[Fill]) -> (f64, f64) {
        fills.iter().fold((0.0, 0.0), |(units, cost), fill| (units + fill.take, cost + fill.take * fill.price))
    }

    /// # Supply
    ///
    /// Units of `good` the posted offers can give `buyer`.
    fn supply(&self, good: usize, buyer: Actor) -> f64 {
        self.offers
            .iter()
            .filter(|offer| offer.good == good && offer.seller != buyer)
            .map(|offer| offer_available(offer, self.pops, self.firms))
            .sum()
    }

    /// # Execute Fills
    ///
    /// Carries out a plan: `trader` pays each seller and the units leave
    /// them.
    ///
    /// The goods are not added to `trader`, so a caller that keeps them adds
    /// them. A foreign `trader` is paid in from the border for each fill,
    /// booked on `border_in`. A local one pays from its purse, and a fill it
    /// cannot pay is cut. Each sale goes onto the day's `sales` and the
    /// book, as the nation's buys do. Returns the units and coin that moved.
    fn execute_fills(&mut self, trader: &mut Firm, good: usize, fills: &[Fill], foreign: bool) -> (f64, f64) {
        let coin = self.coin;
        let mut units = 0.0;
        let mut spent = 0.0;
        for fill in fills {
            let offer = self.offers[fill.offer];
            let mut take = fill.take.min(offer_available(&offer, self.pops, self.firms));
            if !foreign && fill.price > 0.0 {
                take = take.min(trader.holding(coin) / fill.price);
            }
            if take <= EPS_TIGHT {
                continue;
            }
            let paid = take * fill.price;
            if foreign {
                trader.receive_good(coin, paid);
                *self.ext.today.border_in.entry(coin).or_insert(0.0) += paid;
            }
            // A domestic merchant pays crew wages from checking first.
            let from_checking = if !foreign && good == crate::game::good::TIME
                && trader.checking_bank_account().is_some()
                && matches!(offer.seller, Actor::Pop(_) | Actor::Firm(_))
            {
                let payer = Actor::Firm(trader.get_id());
                crate::game::econ_module::checking_pay::pay_checking_portion(
                    &mut crate::game::econ_module::checking_pay::SliceBooks::detached(self.pops, self.firms, trader),
                    payer, offer.seller, coin, paid, false,
                )
            } else {
                0.0
            };
            let cash_want = if from_checking > 0.0 { (paid - from_checking).max(0.0) } else { paid };
            let cash_paid = trader.release_good(coin, cash_want);
            let paid = if from_checking > 0.0 { from_checking + cash_paid } else { cash_paid };
            match offer.seller {
                Actor::Pop(id) => {
                    let pop = self.pops.iter_mut().find(|p| p.id == id).expect("seller checked");
                    let row = pop.property.get_mut(&good).expect("seller row checked");
                    row.spend_aged_first(take);
                    row.quantity -= take;
                    row.sold += take;
                    pop.receive_payment(coin, cash_paid);
                }
                Actor::Firm(id) => {
                    let seller = self.firms.iter_mut().find(|f| f.id == id).expect("seller checked");
                    let row = seller.property.get_mut(&good).expect("seller row checked");
                    row.spend_aged_first(take);
                    row.quantity -= take;
                    row.sold += take;
                    seller.budget.sold_value += paid;
                    seller.receive_good(coin, cash_paid);
                }
                _ => continue,
            }
            self.offers[fill.offer].amount = (offer.amount - take).max(0.0);
            let entry = self.sales.entry((offer.seller, good)).or_insert((0.0, 0.0));
            entry.0 += take;
            entry.1 += paid;
            *self.book.volume.entry(good).or_insert(0.0) += take;
            *self.book.deal.traded_units.entry(good).or_insert(0.0) += take;
            *self.book.deal.traded_value.entry(good).or_insert(0.0) += paid;
            units += take;
            spent += paid;
        }
        (units, spent)
    }

    /// # Pay Tariff
    ///
    /// `trader` pays the nation `amount` coin of tariff on `good`.
    ///
    /// A foreign trader is paid in from the border first. The coin goes to
    /// the nation's treasury and onto its tariff revenue, see
    /// [`Nation::receive_tariff`]. With no nation nothing is owed. Returns
    /// the coin paid.
    fn pay_tariff(&mut self, trader: &mut Firm, good: usize, amount: f64, import: bool, foreign: bool) -> f64 {
        if amount <= 0.0 {
            return 0.0;
        }
        let coin = self.coin;
        let Some(nation) = self.nation.as_deref_mut() else {
            return 0.0;
        };
        if foreign {
            trader.receive_good(coin, amount);
            *self.ext.today.border_in.entry(coin).or_insert(0.0) += amount;
        }
        let paid = trader.release_good(coin, amount);
        if paid > 0.0 {
            let categories = self.factuals.get_good(good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
            nation.receive_tariff(coin, good, categories, import, paid);
            if import {
                self.ext.today.import_tariffs += paid;
            } else {
                self.ext.today.export_tariffs += paid;
            }
        }
        paid
    }

    /// # Pay Subvention
    ///
    /// The nation pays `trader` up to `amount` coin of subvention on `good`.
    ///
    /// The mirror of [`Self::pay_tariff`]: the coin comes out of the treasury
    /// (only what it holds, see [`Nation::pay_subvention`]) and goes into the
    /// trader's holdings. A local merchant keeps it, a domestic transfer. A
    /// foreign trader's holding is swept back across the border at the end of
    /// the day and booked as `border_out`, so the coin ledger stays balanced.
    /// With no nation nothing is paid. Returns the coin paid.
    fn pay_subvention(&mut self, trader: &mut Firm, good: usize, amount: f64, import: bool) -> f64 {
        if amount <= 0.0 {
            return 0.0;
        }
        let coin = self.coin;
        let Some(nation) = self.nation.as_deref_mut() else {
            return 0.0;
        };
        let categories = self.factuals.get_good(good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
        let paid = nation.pay_subvention(coin, good, categories, import, amount);
        if paid > 0.0 {
            trader.receive_good(coin, paid);
            if import {
                self.ext.today.import_subventions += paid;
            } else {
                self.ext.today.export_subventions += paid;
            }
        }
        paid
    }

    /// Most units the treasury can still pay `per_unit` coin of subvention on,
    /// or infinite when none is owed. A subsidy never counts on coin that is
    /// not there.
    fn subvention_units(&self, per_unit: f64) -> f64 {
        if per_unit <= 0.0 {
            return f64::INFINITY;
        }
        let treasury = self.nation.as_deref().map_or(0.0, |n| n.holding(self.coin));
        (treasury / per_unit).floor()
    }

    /// # Trade One
    ///
    /// `trader` (the firm at `at`) trades up to `max_units` of one
    /// candidate. Returns the units traded.
    pub(super) fn trade_one(&mut self, at: usize, cand: &Candidate, max_units: f64) -> f64 {
        if let Some(m) = self.firms[at].border_merchant() {
            if !m.enabled || (!m.allowed_goods.is_empty() && !m.allowed_goods.contains(&cand.op.good)) {
                return 0.0;
            }
        }
        let mut trader = std::mem::replace(&mut self.firms[at], Firm::new(usize::MAX, String::new()));
        let done = match cand.op.direction {
            TradeDirection::Import => self.import_inner(&mut trader, cand, max_units),
            TradeDirection::Export => self.export_inner(&mut trader, cand, max_units),
        };
        self.firms[at] = trader;
        done
    }

    /// # Crew Units
    ///
    /// Crew days `trader` needs per unit of a good that takes `handling`
    /// units of port handling. A foreign crew is not local, so it is 0.
    fn foreign_rep_blend(&self, trader_id: usize) -> f64 {
        let merchant_rep = self.market.relations.effective_foreign_reputation(Actor::Firm(trader_id));
        let nation_rep = self
            .nation
            .as_deref()
            .map_or(0.0, |n| self.market.relations.effective_foreign_reputation(Actor::Nation(n.id)));
        (0.6 * merchant_rep + 0.4 * nation_rep).clamp(-1.0, 1.0)
    }

    fn foreign_rep_import_mult(&self, trader_id: usize) -> f64 {
        let scale = self.factuals.config.relations.foreign_trade_price_scale.clamp(0.0, 0.5);
        (1.0 - self.foreign_rep_blend(trader_id) * scale).clamp(0.88, 1.12)
    }

    fn foreign_rep_export_mult(&self, trader_id: usize) -> f64 {
        let scale = self.factuals.config.relations.foreign_trade_price_scale.clamp(0.0, 0.5);
        (1.0 + self.foreign_rep_blend(trader_id) * scale).clamp(0.88, 1.12)
    }

    fn crew_per_unit(&self, foreign: bool, handling: f64) -> f64 {
        if foreign { 0.0 } else { handling * self.ext.crew_per_handling }
    }

    /// # Buy Handling And Crew
    ///
    /// Buys the port handling for `units` of a good, and the crew to work it.
    ///
    /// Returns `(handling_cost, crew_cost)` in coin. A plan that cannot be
    /// filled in full buys nothing and returns `None`.
    fn buy_handling_and_crew(
        &mut self,
        trader: &mut Firm,
        units: f64,
        handling: f64,
        foreign: bool,
    ) -> Option<(f64, f64)> {
        let buyer = Actor::Firm(trader.id);
        let need_h = units * handling;
        let cash = if foreign {
            f64::INFINITY
        } else {
            let cap = trader.border_merchant().and_then(|m| m.capital_budget).unwrap_or(f64::INFINITY).max(0.0);
            trader.holding(self.coin).min(cap)
        };
        let plan_h = self.plan_buy(PORT_HANDLING, need_h, None, cash, buyer, false);
        let (got_h, cost_h) = Self::fills_total(&plan_h);
        if got_h + EPS < need_h {
            return None;
        }
        let need_c = units * self.crew_per_unit(foreign, handling);
        let plan_c = if need_c > 0.0 {
            let plan = self.plan_buy(TIME, need_c, None, f64::INFINITY, buyer, false);
            let (got_c, _) = Self::fills_total(&plan);
            if got_c + EPS < need_c {
                return None;
            }
            plan
        } else {
            Vec::new()
        };
        let (_, cost_c) = Self::fills_total(&plan_c);
        if !foreign && cost_h + cost_c > cash + EPS {
            return None;
        }
        let (h_units, h_paid) = self.execute_fills(trader, PORT_HANDLING, &plan_h, foreign);
        let (_, c_paid) = self.execute_fills(trader, TIME, &plan_c, foreign);
        self.ext.today.handling_units += h_units;
        self.ext.today.handling_paid += h_paid;
        self.ext.today.crew_wages += c_paid;
        trader.budget.input_cost += h_paid + c_paid;
        *self.book.wanted.entry(PORT_HANDLING).or_insert(0.0) += 0.0;
        Some((h_paid, c_paid))
    }

    /// # Import Inner
    ///
    /// `trader` imports up to `max_units` of the candidate good.
    ///
    /// The units are capped by the port handling and crew on offer, by the
    /// trader's purse (a foreign trader has the border's), and by whether the
    /// landed cost beats the local price. The trader buys the handling and
    /// crew, pays the external price and transport over the border (a local
    /// merchant's `border_out`; a foreign trader's goods are paid for abroad),
    /// pays the tariff to the nation, takes the goods and posts them for sale
    /// with an ask no lower than what they cost. Returns the units imported.
    fn import_inner(&mut self, trader: &mut Firm, cand: &Candidate, max_units: f64) -> f64 {
        let good = cand.op.good;
        let band = cand.op.band;
        let foreign = trader.is_foreign_trader();
        let buyer = Actor::Firm(trader.id);
        if let Some(nation) = self.nation.as_deref() {
            let categories = self.factuals.get_good(good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
            if !nation.may_sell_with_ownership(buyer, good, categories, Some(&self.market.ownership_graph)) {
                return 0.0;
            }
        }
        let h = band.handling_units;
        let crew = self.crew_per_unit(foreign, h);
        let supply_h = if h > 0.0 { (self.supply(PORT_HANDLING, buyer) / h).floor() } else { f64::INFINITY };
        let supply_c = if crew > 0.0 { (self.supply(TIME, buyer) / crew).floor() } else { f64::INFINITY };
        let mut units = max_units.min(supply_h).min(supply_c).floor();
        if units < 1.0 {
            return 0.0;
        }
        // The landed cost of a unit at today's cheapest handling and crew.
        let rep_mult = if foreign { 1.0 } else { self.foreign_rep_import_mult(trader.id) };
        let ext_unit = band.ext_price * (1.0 + band.transport_rate) * rep_mult;
        let tariff_unit = band.ext_price * band.import_tariff;
        let subvention_unit = band.ext_price * band.import_subvention;
        let crew_price = self.market.time_price * crew;
        let unit_cost = if foreign {
            band.import_cost
        } else {
            (ext_unit + tariff_unit - subvention_unit).max(MIN_PRICE) + band.handling_price * h + crew_price
        };
        if cand.op.local_price <= unit_cost * (1.0 + self.ext.min_margin * MARGIN_HURDLE_SHARE) {
            return 0.0;
        }
        // The treasury pays the subvention only on the units it has coin for.
        units = units.min(self.subvention_units(subvention_unit));
        if units < 1.0 {
            return 0.0;
        }
        if !foreign {
            let cap = trader.border_merchant().and_then(|m| m.capital_budget).unwrap_or(f64::INFINITY).max(0.0);
            let cash = trader.holding(self.coin).min(cap);
            // A unit also costs the handling and crew; the plan checks them in full.
            // The subsidy comes after the purchase, so it is not counted on to pay for it.
            let cash_unit = (unit_cost + subvention_unit).max(MIN_PRICE);
            units = units.min((cash / cash_unit).floor());
            if units < 1.0 {
                return 0.0;
            }
        }
        // Shrink the run until handling and crew can be had in full.
        let mut bought = None;
        for _ in 0..4 {
            if units < 1.0 {
                return 0.0;
            }
            let ext_cost = ext_unit * units;
            let tariff = tariff_unit * units;
            if !foreign && ext_cost + tariff > trader.holding(self.coin) {
                units = ((trader.holding(self.coin)) / (unit_cost + subvention_unit).max(MIN_PRICE)).floor() - 1.0;
                continue;
            }
            match self.buy_handling_and_crew(trader, units, h, foreign) {
                Some(costs) => {
                    bought = Some(costs);
                    break;
                }
                None => units -= 1.0,
            }
        }
        let Some((h_paid, c_paid)) = bought else {
            return 0.0;
        };
        let coin = self.coin;
        let ext_cost = ext_unit * units;
        let mut spent = h_paid + c_paid;
        if !foreign {
            // The goods are paid for over the border.
            let out = trader.release_good(coin, ext_cost);
            if out > 0.0 {
                *self.ext.today.border_out.entry(coin).or_insert(0.0) += out;
            }
            spent += out;
        }
        let tariff = self.pay_tariff(trader, good, tariff_unit * units, true, foreign);
        spent += tariff;
        // The subvention comes back from the treasury and cuts the landed cost.
        let subsidy = self.pay_subvention(trader, good, subvention_unit * units, true);
        trader.budget.input_cost += (spent - h_paid - c_paid - subsidy).max(0.0);
        // Land the goods, and post all that the trader holds for sale.
        trader.receive_good(good, units);
        // A foreign trader's goods were paid for abroad, but they still cost that much to land.
        let landed = ((spent - subsidy + if foreign { ext_cost } else { 0.0 }) / units).max(MIN_PRICE);
        let floor = trader.deal.ask_floor.entry(good).or_insert(landed);
        *floor = landed.max(MIN_PRICE);
        if foreign {
            // Foreign traders price imports competitively near external landed
            // cost + margin rather than piggybacking on an inflated local price
            // and repatriating the entire domestic spread abroad.
            let parity_ask = (landed * (1.0 + self.ext.min_margin)).max(MIN_PRICE);
            trader.deal.ask_abs.insert(good, parity_ask);
        }
        let held = trader.property.get(&good).map(|row| row.available()).unwrap_or(0.0);
        // One offer per seller and good: a second listing would let buyers take
        // more than the seller holds, since a sale lowers only the first offer.
        match self.offers.iter().position(|o| o.seller == buyer && o.good == good) {
            Some(at) => self.offers[at].amount = self.offers[at].amount.max(held),
            None => self.offers.push(SellOffer { seller: buyer, good, amount: held }),
        }
        let stats = &mut self.ext.today;
        stats.import_units += units;
        stats.import_value += band.ext_price * units;
        if foreign { stats.foreign_units += units } else { stats.local_units += units }
        stats.by_good.entry(good).or_default().import_units += units;
        if let Some(m) = trader.border_merchant_mut() {
            m.imported += units;
            m.day_imported += units;
            m.idle_days = 0;
        }
        units
    }

    /// # Export Inner
    ///
    /// `trader` exports up to `max_units` of the candidate good.
    ///
    /// The trader buys the goods off the cheapest posted offers, at an ask
    /// that leaves a margin under the net the external market pays, buys the
    /// handling and crew, pays the tariff, and sells the goods abroad. A
    /// local merchant is paid the external price less transport, booked as
    /// `border_in`. A foreign trader is paid abroad, and everything it spent
    /// here came in from the border. Returns the units exported.
    fn export_inner(&mut self, trader: &mut Firm, cand: &Candidate, max_units: f64) -> f64 {
        let good = cand.op.good;
        let band = cand.op.band;
        let foreign = trader.is_foreign_trader();
        let buyer = Actor::Firm(trader.id);
        let h = band.handling_units;
        let crew = self.crew_per_unit(foreign, h);
        let supply_h = if h > 0.0 { (self.supply(PORT_HANDLING, buyer) / h).floor() } else { f64::INFINITY };
        let supply_c = if crew > 0.0 { (self.supply(TIME, buyer) / crew).floor() } else { f64::INFINITY };
        let supply_g = self.supply(good, buyer).floor();
        let mut units = max_units.min(supply_h).min(supply_c).min(supply_g).floor();
        if units < 1.0 {
            return 0.0;
        }
        // The treasury pays the subvention only on the units it has coin for.
        let subvention_unit = band.ext_price * band.export_subvention;
        units = units.min(self.subvention_units(subvention_unit));
        if units < 1.0 {
            return 0.0;
        }
        let tariff_unit = band.ext_price * band.export_tariff;
        let crew_price = self.market.time_price * crew;
        // The most a unit may cost here for the export still to pay.
        let rep_mult = if foreign { 1.0 } else { self.foreign_rep_export_mult(trader.id) };
        let sell_unit = band.ext_price * (1.0 - band.transport_rate) * rep_mult;
        // What a unit costs up front; the subvention comes only after the sale.
        let overhead = tariff_unit + band.handling_price * h + crew_price;
        let net_overhead = overhead - subvention_unit;
        let max_price = (sell_unit - net_overhead) / (1.0 + self.ext.min_margin * MARGIN_HURDLE_SHARE);
        if max_price <= MIN_PRICE {
            return 0.0;
        }
        let cash = if foreign { f64::INFINITY } else { trader.holding(self.coin) };
        let mut done = None;
        for _ in 0..4 {
            if units < 1.0 {
                return 0.0;
            }
            let plan = self.plan_buy(good, units, Some(max_price), cash - overhead * units, buyer, true);
            let (got, cost) = Self::fills_total(&plan);
            if got < 1.0 {
                return 0.0;
            }
            if got < units {
                units = got;
            }
            if !foreign && cost + overhead * units > cash + EPS {
                units -= 1.0;
                continue;
            }
            // Handling and crew first: if they cannot be had in full, the trade shrinks.
            match self.buy_handling_and_crew(trader, units, h, foreign) {
                Some((h_paid, c_paid)) => {
                    done = Some((plan, h_paid, c_paid));
                    break;
                }
                None => units -= 1.0,
            }
        }
        let Some((mut plan, h_paid, c_paid)) = done else {
            return 0.0;
        };
        if foreign {
            // Foreign exporters bid competitively near external net parity
            // instead of taking collapsed local asks and sweeping the entire
            // export spread out of the economy.
            let parity_bid = ((sell_unit - net_overhead) / (1.0 + self.ext.min_margin)).max(MIN_PRICE);
            for fill in &mut plan {
                fill.price = fill.price.max(parity_bid);
            }
        }
        let (taken, paid) = self.execute_fills(trader, good, &plan, foreign);
        if taken < 1.0 {
            return 0.0;
        }
        let tariff = self.pay_tariff(trader, good, tariff_unit * taken, false, foreign);
        let subsidy = self.pay_subvention(trader, good, subvention_unit * taken, false);
        trader.budget.input_cost += (paid + tariff - subsidy).max(0.0);
        let coin = self.coin;
        if !foreign {
            // The goods are sold abroad, and the price comes in over the border.
            let revenue = sell_unit * taken;
            trader.receive_good(coin, revenue);
            *self.ext.today.border_in.entry(coin).or_insert(0.0) += revenue;
            trader.budget.sold_value += revenue;
        }
        let _ = (h_paid, c_paid);
        let stats = &mut self.ext.today;
        stats.export_units += taken;
        stats.export_value += band.ext_price * taken;
        if foreign { stats.foreign_units += taken } else { stats.local_units += taken }
        stats.by_good.entry(good).or_default().export_units += taken;
        if let Some(m) = trader.border_merchant_mut() {
            m.exported += taken;
            m.day_exported += taken;
            m.idle_days = 0;
        }
        taken
    }
}
