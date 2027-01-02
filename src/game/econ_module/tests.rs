//! Tests for economic modules and the domestic merchant.

use crate::game::util::{HashMap, HashSet};

use crate::game::actor::Actor;
use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, FirmPRow};
use crate::game::good::{Good, GoodTag, TIME};
use crate::game::market::{Market, MarketGood};
use crate::game::pop::{Pop, SellOffer, ShopBook};
use crate::game::pop_property::PopPRow;
use crate::game::trade::offer_price;

use super::*;

const COIN: usize = 1;
const IRON: usize = 2;
const ROT: usize = 3;
const LABOR: usize = 4;
const LAND: usize = 5;
const SERVICE: usize = 6;
const PORT: usize = 7;
const TOKEN: usize = 8;
const HEAVY: usize = 9;
const AIR: usize = 11;
const SELLER: usize = 100;
const MERCHANT: usize = 200;
/// Goods that must never be stored.
const NOT_STORABLE: [usize; 7] = [ROT, LABOR, LAND, SERVICE, PORT, TOKEN, AIR];

fn good(id: usize, mass: f64, decay_rate: f64, tags: &[GoodTag]) -> Good {
    Good {
        id,
        name: format!("g{id}"),
        class: None,
        decay_rate,
        wear_rate: 0.0,
        decay_result: HashMap::default(),
        mass,
        volume: 0.0,
        tags: tags.iter().cloned().collect(),
        categories: vec![],
        storage: Default::default(),
    }
}

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} is not {expected}");
}

/// An iron market: one pop with coin to buy with and a seller firm holding
/// iron. Iron sells at the given price, its recent price is 1.0, 100 units
/// are on offer in the book and 20 are sought a day.
struct World {
    factuals: Factuals,
    market: Market,
    pops: Vec<Pop>,
    firms: Vec<Firm>,
    offers: Vec<SellOffer>,
}

fn world(price: f64) -> World {
    let mut factuals = Factuals::new();
    factuals.goods.insert(TIME, good(TIME, 0.0, 1.0, &[]));
    factuals.goods.insert(COIN, good(COIN, 1.0, 0.0, &[GoodTag::Money]));
    factuals.goods.insert(IRON, good(IRON, 1.0, 0.005, &[]));
    factuals.goods.insert(ROT, good(ROT, 1.0, 0.5, &[]));
    factuals.goods.insert(LABOR, good(LABOR, 0.0, 1.0, &[GoodTag::Restricted]));
    factuals.goods.insert(LAND, good(LAND, 0.0, 0.0, &[GoodTag::Auctioned, GoodTag::Restricted, GoodTag::Immobile]));
    factuals.goods.insert(SERVICE, good(SERVICE, 0.0, 1.0, &[GoodTag::Untradeable]));
    factuals.goods.insert(PORT, good(PORT, 0.0, 1.0, &[GoodTag::Restricted]));
    factuals.goods.insert(TOKEN, good(TOKEN, 0.01, 0.01, &[GoodTag::Token(IRON)]));
    factuals.goods.insert(HEAVY, good(HEAVY, 100.0, 0.0, &[]));
    factuals.goods.insert(AIR, good(AIR, 0.0, 0.0, &[]));
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    market.set_amv(IRON, price);
    let mut row = MarketGood::new();
    row.recent_price = 1.0;
    row.offered = 100.0;
    row.sought_avg = 20.0;
    market.goods.insert(IRON, row);
    let mut pop = Pop::new(1);
    pop.property.insert(COIN, PopPRow::new(1_000.0));
    let mut seller = Firm::new(SELLER, "iron mine".into());
    seller.property.insert(IRON, FirmPRow::new().with_quantity(200.0));
    market.pops.insert(1);
    market.firms.insert(SELLER);
    market.firms.insert(MERCHANT);
    World { factuals, market, pops: vec![pop], firms: vec![seller], offers: Vec::new() }
}

impl World {
    /// A domestic merchant firm with no production line, holding the given
    /// cash, and a reference price of 1.0 for iron. It is added after the
    /// seller, so it is firm 1.
    fn with_merchant(mut self, cash: f64) -> Self {
        let mut firm = Firm::new(MERCHANT, "domestic merchants".into());
        firm.property.insert(COIN, FirmPRow::new().with_quantity(cash));
        let mut module = DomesticMerchant::new();
        module.references.insert(IRON, 1.0);
        firm.econ_modules.push(EconomicModule::DomesticMerchant(module));
        self.firms.push(firm);
        self
    }

    /// The seller posts the given amount of its iron.
    fn with_iron_on_offer(mut self, amount: f64) -> Self {
        self.offers.push(SellOffer { seller: Actor::Firm(SELLER), good: IRON, amount });
        self
    }

    fn coin(&self) -> f64 {
        self.pops.iter().map(|p| p.holding(COIN)).sum::<f64>() + self.firms.iter().map(|f| f.holding(COIN)).sum::<f64>()
    }

    fn merchant(&self) -> &Firm {
        self.firms.iter().find(|f| f.id == MERCHANT).expect("merchant")
    }

    fn module(&self) -> &DomesticMerchant {
        match &self.merchant().econ_modules[0] {
            EconomicModule::DomesticMerchant(m) => m,
            EconomicModule::Bank(_) | EconomicModule::CheckingBank(_) | EconomicModule::BorderMerchant(_) | EconomicModule::Production(_) | EconomicModule::ShareRegistry(_) => unreachable!("expected domestic merchant"),
        }
    }

    fn module_mut(&mut self) -> &mut DomesticMerchant {
        match &mut self.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant").econ_modules[0] {
            EconomicModule::DomesticMerchant(m) => m,
            EconomicModule::Bank(_) | EconomicModule::CheckingBank(_) | EconomicModule::BorderMerchant(_) | EconomicModule::Production(_) | EconomicModule::ShareRegistry(_) => unreachable!("expected domestic merchant"),
        }
    }

    /// Runs the market phase for the day with these goods banned, as the
    /// market day does. Returns the sales it booked.
    fn market_phase_banning(&mut self, banned: &HashSet<usize>) -> HashMap<(Actor, usize), (f64, f64)> {
        let mut sales = HashMap::default();
        let mut book = ShopBook::default();
        run_market_phase(
            &mut self.market,
            &self.factuals,
            &mut self.pops,
            &mut self.firms,
            &mut self.offers,
            None,
            banned,
            &mut sales,
            &mut book,
        );
        sales
    }

    fn market_phase(&mut self) -> HashMap<(Actor, usize), (f64, f64)> {
        self.market_phase_banning(&HashSet::default())
    }

    /// The pop buys everything the merchant posted, at the merchant's ask, as
    /// the shops would. Returns what the merchant sold, by seller and good.
    fn pop_buys_from_merchant(&mut self) -> HashMap<(Actor, usize), (f64, f64)> {
        let mut sold = HashMap::default();
        let offers: Vec<SellOffer> = self.offers.iter().copied().filter(|o| o.seller == Actor::Firm(MERCHANT)).collect();
        for offer in offers {
            let price = offer_price(&self.market, &offer);
            let paid = price * offer.amount;
            self.pops[0].pay_out(COIN, paid);
            let firm = self.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
            firm.release_good(offer.good, offer.amount);
            firm.property.get_mut(&offer.good).expect("row").sold += offer.amount;
            firm.receive_good(COIN, paid);
            firm.budget.sold_value += paid;
            self.pops[0].property.entry(offer.good).or_insert_with(|| PopPRow::new(0.0)).quantity += offer.amount;
            let entry = sold.entry((offer.seller, offer.good)).or_insert((0.0, 0.0));
            entry.0 += offer.amount;
            entry.1 += paid;
        }
        sold
    }

    fn settle(&mut self, sold: &HashMap<(Actor, usize), (f64, f64)>) {
        settle_market_day(&self.market, &self.factuals, &mut self.firms, sold);
    }
}

#[test]
fn keep_labor_services_land_and_fast_rot_out_of_storage() {
    let w = world(0.6);
    let storable = |good| is_storable(&w.factuals, &w.market, good);
    assert!(storable(IRON), "iron keeps");
    assert!(storable(HEAVY), "a heavy good is stored, bulk limits it");
    assert!(!storable(ROT), "a good that rots at half a day is not stored");
    assert!(!storable(LABOR), "labor is local and gone by night");
    assert!(!storable(LAND), "land is auctioned and immobile");
    assert!(!storable(SERVICE), "an untradeable service is not stored");
    assert!(!storable(PORT), "port handling is a local service");
    assert!(!storable(TOKEN), "a token is a claim, not stock");
    assert!(!storable(AIR), "a good with no bulk has nothing to store");
    assert!(!storable(TIME), "time is not stored");
    assert!(!storable(COIN), "the market's currency is not a trade good");
    assert!(!storable(999), "an unknown good is not stored");
}

#[test]
fn seed_references_only_for_storable_priced_goods() {
    let mut w = world(0.6);
    for id in NOT_STORABLE {
        w.market.set_amv(id, 0.1);
    }
    w.market.set_amv(HEAVY, 2.0);
    let mut module = DomesticMerchant::new();
    module.open_day(&w.market, &w.factuals, &|_| 0.0);
    let seeded: Vec<usize> = module.references.keys().copied().collect();
    assert_eq!(seeded, vec![IRON, HEAVY]);
    // Seeded from the market's reference price, the higher of its price and its recent price.
    near(module.references[&IRON], 1.0);
    near(module.references[&HEAVY], 2.0);
}

#[test]
fn price_a_hurdle_that_grows_with_rot() {
    let calm = DomesticMerchant::carry_hurdle(0.0);
    let rots = DomesticMerchant::carry_hurdle(0.05);
    near(calm, MIN_MARGIN + STORAGE_COST_RATE * EXPECTED_HOLD_DAYS);
    near(rots - calm, 0.05 * EXPECTED_HOLD_DAYS);
    near(DomesticMerchant::max_buy_price(1.1, 0.1), 1.0);
    assert!(DomesticMerchant::max_buy_price(1.0, -1.0) <= 1.0, "a negative hurdle is not a bonus");
}

#[test]
fn answer_the_lifecycle_questions_of_a_new_module() {
    let w = world(0.6);
    let module = EconomicModule::new_domestic_merchant();
    assert_eq!(module.label(), "domestic merchant");
    assert!(module.summary().contains("stock 0 units"), "{}", module.summary());
    near(module.daily_net(), 0.0);
    assert!(module.is_active() && !module.should_close());
    assert!(module.trades_on_market());
    // No stock: the reserve is its share of the cash.
    near(module.reserve_need(100.0, &w.market, &w.factuals), RESERVE_SHARE * 100.0);
    near(module.reserve_need(0.0, &w.market, &w.factuals), 0.0);
    near(module.reserve_need(-5.0, &w.market, &w.factuals), 0.0);
}

#[test]
fn reserve_working_capital_for_stock_without_passing_the_cash() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    module.record_buy(IRON, 100.0, 60.0);
    // 100 iron at 0.6 is 60 of stock. With 40 cash the share of 100 is 75, over the cash: all the cash.
    near(module.reserve_need(40.0, &w.market, &w.factuals), 40.0);
    near(module.reserve_need(1_000.0, &w.market, &w.factuals), RESERVE_SHARE * 1_060.0);
    // A lot of a good the world does not know counts for nothing.
    let mut odd = DomesticMerchant::new();
    odd.record_buy(777, 10.0, 5.0);
    near(odd.reserve_need(100.0, &w.market, &w.factuals), RESERVE_SHARE * 100.0);
}

#[test]
fn close_after_a_long_idle_spell_and_not_before() {
    let w = world(0.6);
    let mut inner = DomesticMerchant::new();
    for _ in 0..IDLE_GRACE_DAYS - 1 {
        inner.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    }
    let module = EconomicModule::DomesticMerchant(inner.clone());
    assert!(module.is_active(), "still inside the grace window");
    inner.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    let module = EconomicModule::DomesticMerchant(inner);
    assert!(module.should_close() && !module.is_active());
}

#[test]
fn not_idle_while_holding_stock_or_trading() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    module.idle_days = IDLE_GRACE_DAYS - 1;
    module.record_buy(IRON, 5.0, 3.0);
    module.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    assert_eq!(module.idle_days, 0, "a buy and held stock are not idle");
    // Stock held with no trade is not idle either.
    module.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    assert_eq!(module.idle_days, 0);
    // Sell it all: a sale is a trade, and then it idles.
    module.close_day(&|_| (5.0, 4.0), &w.market, &w.factuals);
    assert_eq!(module.idle_days, 0, "a sale is a trade");
    module.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    assert_eq!(module.idle_days, 1);
}

#[test]
fn close_a_losing_module_only_once_its_stock_is_gone() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    // Bought at 1.0, sold at 0.5: a loss.
    module.record_buy(IRON, 10.0, 10.0);
    module.close_day(&|_| (10.0, 5.0), &w.market, &w.factuals);
    assert!(module.day_net < 0.0 && module.ema_profit < 0.0 && module.lifetime_net < 0.0);
    assert_eq!(module.loss_days, 1);
    module.loss_days = LOSS_GRACE_DAYS;
    assert!(module.should_close(), "a sustained loss with no stock closes it");
    module.record_buy(IRON, 10.0, 6.0);
    assert!(!module.should_close(), "stock still to run down keeps it open");
}

#[test]
fn buy_the_dip_hold_it_and_sell_the_recovery_with_every_coin_booked() {
    let mut w = world(0.6).with_merchant(100.0).with_iron_on_offer(100.0);
    let coin = w.coin();
    let sales = w.market_phase();
    near(w.coin(), coin);
    // The merchant bought at most its share of the supply, at the ask.
    let held = w.merchant().holding(IRON);
    assert!((1.0..=100.0 * MAX_SUPPLY_SHARE).contains(&held), "bought {held}");
    near(w.module().lots[&IRON].held_qty, held);
    near(w.module().lots[&IRON].cost_basis, 0.6);
    near(w.merchant().holding(COIN), 100.0 - 0.6 * held);
    near(w.firms[0].holding(COIN), 0.6 * held);
    near(w.firms[0].holding(IRON), 200.0 - held);
    near(w.offers[0].amount, 100.0 - held);
    near(sales[&(Actor::Firm(SELLER), IRON)].0, held);
    near(sales[&(Actor::Firm(SELLER), IRON)].1, 0.6 * held);
    // Nothing sold yet: the day nets nothing, and the buy is not a cost yet.
    w.settle(&HashMap::default());
    near(w.module().day_net, 0.0);
    near(w.merchant().budget.input_cost, 0.0);
    // The price recovers. The merchant offers a slice of its stock.
    w.market.set_amv(IRON, 0.9);
    w.offers.clear();
    w.market_phase();
    let offered = w.offers.iter().find(|o| o.seller == Actor::Firm(MERCHANT) && o.good == IRON).expect("offer").amount;
    assert!(offered >= 1.0 && offered <= held, "offered {offered} of {held}");
    assert!(w.merchant().deal.ask_floor[&IRON] >= 0.6 * (1.0 + MIN_MARGIN) - 1e-9, "never asks under cost plus margin");
    let before_sale = w.coin();
    let sold = w.pop_buys_from_merchant();
    w.settle(&sold);
    near(w.coin(), before_sale);
    // Revenue less the cost basis of what sold.
    near(w.module().day_net, offered * (0.9 - 0.6));
    near(w.merchant().budget.input_cost, offered * 0.6);
    near(w.module().sold_units, offered);
    near(w.module().lots[&IRON].held_qty, held - offered);
    near(w.module().lifetime_net, offered * 0.3);
    near(w.merchant().econ_modules[0].daily_net(), offered * 0.3);
}

#[test]
fn leave_a_flat_market_alone() {
    let mut w = world(1.0).with_merchant(100.0).with_iron_on_offer(100.0);
    w.market_phase();
    near(w.merchant().holding(IRON), 0.0);
    near(w.merchant().holding(COIN), 100.0);
    // A dip too small to cover the carry hurdle is no dip.
    let mut w = world(0.97).with_merchant(100.0).with_iron_on_offer(100.0);
    w.market_phase();
    near(w.merchant().holding(IRON), 0.0);
}

#[test]
fn never_buy_what_is_not_storable_whatever_the_dip() {
    let mut w = world(0.6).with_merchant(100.0);
    for id in NOT_STORABLE {
        w.market.set_amv(id, 0.1);
        w.module_mut().references.insert(id, 10.0);
        w.firms[0].property.insert(id, FirmPRow::new().with_quantity(100.0));
        w.offers.push(SellOffer { seller: Actor::Firm(SELLER), good: id, amount: 100.0 });
    }
    let coin = w.coin();
    w.market_phase();
    near(w.coin(), coin);
    for id in NOT_STORABLE {
        near(w.merchant().holding(id), 0.0);
    }
}

#[test]
fn size_a_buy_to_the_cash_it_has() {
    let mut w = world(0.6).with_merchant(5.0).with_iron_on_offer(100.0);
    w.market_phase();
    // The limit price, not the ask, is reserved, so 5 coin buys at most 5 units.
    let held = w.merchant().holding(IRON);
    assert!((1.0..=5.0).contains(&held), "bought {held}");
    assert!(w.merchant().holding(COIN) >= -1e-9);
    near(w.merchant().holding(COIN), 5.0 - 0.6 * held);
    // Nothing to spend, nothing bought.
    let mut w = world(0.6).with_merchant(0.0).with_iron_on_offer(100.0);
    w.market_phase();
    near(w.merchant().holding(IRON), 0.0);
}

#[test]
fn hold_no_more_of_one_good_than_its_share_of_capital() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    module.references.insert(IRON, 1.0);
    let limit = DomesticMerchant::max_buy_price(1.0, DomesticMerchant::carry_hurdle(0.005));
    // 1000 coin: at most MAX_GOOD_SHARE of it in iron, at the limit price.
    let orders = module.buy_orders(1_000.0, &w.market, &w.factuals, &|_| 1_000_000.0);
    assert_eq!(orders.len(), 1);
    near(orders[0].units, (MAX_GOOD_SHARE * 1_000.0 / limit).floor());
    // Stock already held counts against the share.
    module.record_buy(IRON, 400.0, 240.0);
    let more = module.buy_orders(760.0, &w.market, &w.factuals, &|_| 1_000_000.0);
    let total: f64 = more.iter().map(|o| o.units * limit).sum();
    assert!(240.0 + total <= MAX_GOOD_SHARE * (760.0 + 240.0) + 1e-9, "{more:?}");
}

#[test]
fn cap_a_heavy_good_by_warehouse_bulk() {
    let mut w = world(0.6);
    w.market.set_amv(HEAVY, 0.5);
    let mut module = DomesticMerchant::new();
    module.references.insert(HEAVY, 1.0);
    let orders = module.buy_orders(1_000_000.0, &w.market, &w.factuals, &|_| 1_000_000.0);
    assert_eq!(orders.len(), 1);
    // 100 bulk a unit against the warehouse.
    near(orders[0].units, (STORAGE_BULK_CAPACITY / 100.0).floor());
}

#[test]
fn leave_the_supply_a_share_to_the_rest_of_the_market() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    module.references.insert(IRON, 1.0);
    let orders = module.buy_orders(1_000_000.0, &w.market, &w.factuals, &|_| 40.0);
    near(orders[0].units, (40.0 * MAX_SUPPLY_SHARE).floor());
    // A thin market still allows one unit, and an empty one none.
    assert_eq!(module.buy_orders(1_000_000.0, &w.market, &w.factuals, &|_| 2.0)[0].units, 1.0);
    assert!(module.buy_orders(1_000_000.0, &w.market, &w.factuals, &|_| 0.0).is_empty());
}

#[test]
fn buy_the_deepest_dip_first() {
    let mut w = world(0.6);
    w.market.set_amv(HEAVY, 0.9);
    let mut module = DomesticMerchant::new();
    module.references.insert(IRON, 1.0);
    module.references.insert(HEAVY, 2.0);
    let orders = module.buy_orders(10_000.0, &w.market, &w.factuals, &|_| 100.0);
    let goods: Vec<usize> = orders.iter().map(|o| o.good).collect();
    assert_eq!(goods, vec![HEAVY, IRON], "heavy is 0.9 against 2.0, iron 0.6 against 1.0");
}

#[test]
fn hold_a_lot_for_a_better_price_while_it_is_fresh() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    module.record_buy(IRON, 10.0, 10.0);
    // Cost 1.0 a unit, price 0.6: underwater and fresh, nothing is offered.
    assert!(module.sale_plans(&w.market, &w.factuals).is_empty());
    // At cost plus margin it sells a slice, with that as its floor.
    let mut w = world(1.0 + MIN_MARGIN);
    let plans = module.sale_plans(&w.market, &w.factuals);
    assert_eq!(plans.len(), 1);
    near(plans[0].floor, 1.0 + MIN_MARGIN);
    near(plans[0].amount, (10.0 * SELL_SHARE_PER_DAY).floor());
    // A price under cost plus margin holds it again.
    w.market.set_amv(IRON, 1.0 + MIN_MARGIN - 0.01);
    assert!(module.sale_plans(&w.market, &w.factuals).is_empty());
}

#[test]
fn run_down_stale_stock_whatever_the_price() {
    let w = world(0.4);
    let mut module = DomesticMerchant::new();
    module.record_buy(IRON, 10.0, 10.0);
    module.lots.get_mut(&IRON).expect("lot").age_days = MAX_HOLD_DAYS;
    assert!(module.sale_plans(&w.market, &w.factuals).is_empty(), "at the limit it is not yet stale");
    assert!(!module.is_stale(IRON));
    // One day over: it offers, at a floor still near cost plus margin.
    module.lots.get_mut(&IRON).expect("lot").age_days = MAX_HOLD_DAYS + 1.0;
    assert!(module.is_stale(IRON));
    let first = module.sale_plans(&w.market, &w.factuals)[0];
    let clear = 1.0 + MIN_MARGIN;
    assert!(first.floor < clear && first.floor > 0.8 * clear, "{first:?}");
    // The floor falls and the share rises each day, to the price floor and all of it.
    module.lots.get_mut(&IRON).expect("lot").age_days = MAX_HOLD_DAYS + LIQUIDATION_DAYS / 2.0;
    let mid = module.sale_plans(&w.market, &w.factuals)[0];
    assert!(mid.floor < first.floor && mid.amount >= first.amount, "{mid:?} after {first:?}");
    module.lots.get_mut(&IRON).expect("lot").age_days = MAX_HOLD_DAYS + LIQUIDATION_DAYS;
    let last = module.sale_plans(&w.market, &w.factuals)[0];
    near(last.floor, MIN_PRICE);
    near(last.amount, 10.0);
    // A stale lot is not bought again.
    module.references.insert(IRON, 5.0);
    assert!(module.buy_orders(100.0, &w.market, &w.factuals, &|_| 100.0).is_empty());
}

#[test]
fn liquidate_stale_stock_through_the_market_for_real_coin() {
    let mut w = world(0.4).with_merchant(100.0);
    w.module_mut().record_buy(IRON, 10.0, 10.0);
    w.firms[1].property.insert(IRON, FirmPRow::new().with_quantity(10.0));
    w.module_mut().lots.get_mut(&IRON).expect("lot").age_days = MAX_HOLD_DAYS + LIQUIDATION_DAYS;
    w.market_phase();
    let offered = w.offers.iter().find(|o| o.seller == Actor::Firm(MERCHANT)).expect("offer").amount;
    near(offered, 10.0);
    near(w.merchant().deal.ask_floor[&IRON], MIN_PRICE);
    let coin = w.coin();
    let sold = w.pop_buys_from_merchant();
    w.settle(&sold);
    near(w.coin(), coin);
    near(w.merchant().holding(IRON), 0.0);
    // Sold at 0.4 against a cost of 1.0.
    near(w.module().day_net, 10.0 * (0.4 - 1.0));
    assert!(w.module().stock_units() < 1.0);
}

#[test]
fn write_off_what_rotted_and_dust_as_a_loss() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    module.record_buy(IRON, 10.0, 10.0);
    // The host really holds 7: three rotted.
    module.open_day(&w.market, &w.factuals, &|_| 7.0);
    near(module.lots[&IRON].held_qty, 7.0);
    near(module.lots[&IRON].age_days, 1.0);
    module.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    near(module.day_net, -3.0);
    // Under one whole unit is dust that cannot be offered, and the rest of the lot went with the rot.
    module.open_day(&w.market, &w.factuals, &|_| 0.4);
    assert!(module.lots.is_empty());
    module.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    near(module.day_net, -7.0);
    // Dust alone, bought at 1.0 a unit, writes off at its cost.
    let mut dusty = DomesticMerchant::new();
    dusty.record_buy(IRON, 0.4, 0.4);
    dusty.open_day(&w.market, &w.factuals, &|_| 0.4);
    assert!(dusty.lots.is_empty());
    dusty.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    near(dusty.day_net, -0.4);
}

#[test]
fn average_the_cost_and_age_of_stock_bought_in_slices() {
    let mut module = DomesticMerchant::new();
    module.record_buy(IRON, 10.0, 10.0);
    module.lots.get_mut(&IRON).expect("lot").age_days = 8.0;
    module.record_buy(IRON, 10.0, 6.0);
    let lot = &module.lots[&IRON];
    near(lot.held_qty, 20.0);
    near(lot.cost_basis, 0.8);
    near(lot.age_days, 4.0);
    // A buy of nothing changes nothing.
    module.record_buy(IRON, 0.0, 0.0);
    near(module.lots[&IRON].held_qty, 20.0);
}

#[test]
fn follow_the_price_slowly_with_the_reference() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    module.references.insert(IRON, 1.0);
    module.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    near(module.references[&IRON], 1.0 + REFERENCE_ALPHA * (0.6 - 1.0));
}

#[test]
fn score_a_dip_in_the_market_as_a_founding_candidate() {
    let w = world(0.6);
    let all = |_: usize| true;
    let terms = DomesticMerchant::founding_terms(&w.market, &w.factuals, &all).expect("a dip");
    assert_eq!(terms.opportunities, 1);
    let edge = 1.0 - 0.6 * (1.0 + DomesticMerchant::carry_hurdle(0.005));
    // 100 on offer, 20 sought: a surplus of 0.8 scales the quarter share up.
    let scale = SURPLUS_BASE_SHARE + (1.0 - SURPLUS_BASE_SHARE) * 0.8;
    let units = (100.0 * MAX_SUPPLY_SHARE * scale).floor();
    near(terms.profit, units * edge);
    near(terms.spend, units * 0.6);
    near(terms.batch, 0.6 * units.min(FIRST_BATCH_MAX_UNITS));
    near(terms.score(), terms.profit / terms.spend);
    assert!(terms.score() > 0.0);
    near(DomesticMerchant::founding_score(&w.market, &w.factuals, &all), terms.score());
    let select = terms.select_terms();
    near(select.profit, terms.profit);
    near(select.spend, terms.spend);
    near(select.salability, FOUNDING_SALABILITY);
    near(select.pressure, 1.0);
    near(select.gap_runs, 0.0);
}

#[test]
fn score_nothing_in_a_flat_market_or_without_history() {
    let all = |_: usize| true;
    let flat = world(1.0);
    assert!(DomesticMerchant::founding_terms(&flat.market, &flat.factuals, &all).is_none());
    near(DomesticMerchant::founding_score(&flat.market, &flat.factuals, &all), 0.0);
    // A dip that does not cover the carry hurdle.
    let small = world(0.97);
    near(DomesticMerchant::founding_score(&small.market, &small.factuals, &all), 0.0);
    // A rising price is no dip.
    let rising = world(1.4);
    near(DomesticMerchant::founding_score(&rising.market, &rising.factuals, &all), 0.0);
    // No history: a recent price of 0.
    let mut fresh = world(0.6);
    fresh.market.goods.get_mut(&IRON).expect("row").recent_price = 0.0;
    near(DomesticMerchant::founding_score(&fresh.market, &fresh.factuals, &all), 0.0);
    // Nothing on offer to buy.
    let mut empty = world(0.6);
    empty.market.goods.get_mut(&IRON).expect("row").offered = 0.0;
    near(DomesticMerchant::founding_score(&empty.market, &empty.factuals, &all), 0.0);
}

#[test]
fn score_only_storable_goods_a_new_firm_may_sell() {
    let mut w = world(1.0);
    for id in NOT_STORABLE {
        w.market.set_amv(id, 0.1);
        let mut row = MarketGood::new();
        row.recent_price = 5.0;
        row.offered = 100.0;
        w.market.goods.insert(id, row);
    }
    let all = |_: usize| true;
    near(DomesticMerchant::founding_score(&w.market, &w.factuals, &all), 0.0);
    // A dip in iron is lost when the nation bans or charters it.
    let w = world(0.6);
    let none = |_: usize| false;
    assert!(DomesticMerchant::founding_terms(&w.market, &w.factuals, &none).is_none());
}

#[test]
fn score_a_deeper_dip_higher() {
    let all = |_: usize| true;
    let shallow = world(0.8);
    let deep = world(0.5);
    let shallow = DomesticMerchant::founding_score(&shallow.market, &shallow.factuals, &all);
    let deep = DomesticMerchant::founding_score(&deep.market, &deep.factuals, &all);
    assert!(shallow > 0.0 && deep > shallow, "{deep} vs {shallow}");
}

#[test]
fn hold_back_working_capital_before_the_owners_are_paid() {
    let w = world(0.6).with_merchant(1_000.0);
    let firm = w.merchant();
    near(firm.econ_reserve_need(&w.market, &w.factuals), RESERVE_SHARE * 1_000.0);
    // No module, no reserve.
    let plain = Firm::new(5, "plain".into());
    near(plain.econ_reserve_need(&w.market, &w.factuals), 0.0);
    // No principal currency, no reserve.
    let mut no_coin = world(0.6).with_merchant(1_000.0);
    no_coin.market.currencies.clear();
    near(no_coin.merchant().econ_reserve_need(&no_coin.market, &no_coin.factuals), 0.0);
}

#[test]
fn keep_a_firm_with_no_line_alive_while_a_module_is_active() {
    let w = world(0.6).with_merchant(100.0);
    let mut firm = w.merchant().clone();
    assert!(!firm.has_production_lines() && firm.is_domestic_merchant());
    firm.planning(&w.factuals, Some(&w.market));
    assert!(!firm.is_dead(), "no line is not starving when a module is active");
    assert_eq!(firm.econ_modules.len(), 1);
}

#[test]
fn wind_a_firm_down_when_all_its_modules_close() {
    let w = world(0.6).with_merchant(100.0);
    let mut firm = w.merchant().clone();
    let EconomicModule::DomesticMerchant(m) = &mut firm.econ_modules[0] else { unreachable!("expected domestic merchant"); };
    m.idle_days = IDLE_GRACE_DAYS;
    firm.planning(&w.factuals, Some(&w.market));
    assert!(firm.econ_modules.is_empty(), "the closed module is dropped");
    assert!(firm.is_dead(), "no line and no module left");
    // An active border merchant module keeps the firm alive.
    let mut border = w.merchant().clone();
    border.econ_modules.push(EconomicModule::new_border_merchant(0));
    let EconomicModule::DomesticMerchant(m) = &mut border.econ_modules[0] else { unreachable!("expected domestic merchant"); };
    m.idle_days = IDLE_GRACE_DAYS;
    border.review_econ_modules();
    assert!(!border.is_dead());
    assert!(border.is_border_merchant() && !border.is_domestic_merchant(), "only the closed domestic module is dropped");
    // A firm that never carried a module is untouched.
    let mut plain = Firm::new(5, "plain".into());
    plain.review_econ_modules();
    assert!(!plain.is_dead());
}

#[test]
fn do_nothing_with_no_modules_and_leave_no_trace() {
    let mut w = world(0.6).with_iron_on_offer(100.0);
    let coin = w.coin();
    let sales = w.market_phase();
    assert!(sales.is_empty());
    near(w.coin(), coin);
    assert_eq!(w.offers.len(), 1);
    w.settle(&HashMap::default());
    near(w.firms[0].budget.input_cost, 0.0);
}

#[test]
fn leave_banned_goods_alone() {
    let mut w = world(0.6).with_merchant(100.0).with_iron_on_offer(100.0);
    let sales = w.market_phase_banning(&[IRON].into_iter().collect::<crate::game::util::HashSet<_>>());
    near(w.merchant().holding(IRON), 0.0);
    assert!(sales.is_empty());
}

#[test]
fn trade_in_a_market_with_deals_on_and_keep_the_floor() {
    let mut w = world(0.6).with_merchant(100.0).with_iron_on_offer(100.0);
    w.factuals.config.deal.enabled = true;
    let coin = w.coin();
    w.market_phase();
    near(w.coin(), coin);
    let held = w.merchant().holding(IRON);
    assert!(held >= 1.0, "the dip is bought off the real asks");
    // Every ask the merchant paid was at or under its limit.
    let basis = w.module().lots[&IRON].cost_basis;
    let limit = DomesticMerchant::max_buy_price(1.0, DomesticMerchant::carry_hurdle(0.005));
    assert!(basis <= limit + 1e-9, "paid {basis} against a limit of {limit}");
    // Recovered: its ask never goes under cost plus margin.
    w.market.set_amv(IRON, 2.0);
    w.offers.clear();
    w.market_phase();
    let ask = w.market.deal_asks[&(Actor::Firm(MERCHANT), IRON)];
    assert!(ask + 1e-9 >= basis * (1.0 + MIN_MARGIN), "asks {ask} over a cost of {basis}");
}

#[test]
fn buy_cheap_in_the_morning_resell_the_same_day_and_rot_nothing() {
    let mut w = world(0.6).with_merchant(100.0).with_iron_on_offer(100.0);
    w.factuals.config.deal.enabled = true;
    let coin = w.coin();
    w.market_phase();
    near(w.coin(), coin);
    let held = w.merchant().holding(IRON);
    assert!(held >= 1.0, "the dip is bought");
    // Every unit bought this morning is on offer today, in one offer, at an ask floor of cost plus margin.
    let own: Vec<SellOffer> = w.offers.iter().copied().filter(|o| o.seller == Actor::Firm(MERCHANT)).collect();
    assert_eq!(own.len(), 1, "one merchant offer in iron");
    near(own[0].amount, (held * SAME_DAY_OFFER_SHARE).floor());
    let basis = w.module().lots[&IRON].cost_basis;
    let clear = basis * (1.0 + MIN_MARGIN);
    assert!(w.merchant().deal.ask_floor[&IRON] + 1e-9 >= clear, "floor is cost plus margin on the tick grid");
    let ask = w.market.deal_asks[&(Actor::Firm(MERCHANT), IRON)];
    assert!(ask + 1e-9 >= clear, "ask {ask} is under cost plus margin {clear}");
    // A pop buys the lot the same day at that ask.
    let pop_coin = w.pops[0].holding(COIN);
    let sold = w.pop_buys_from_merchant();
    let (units, revenue) = sold[&(Actor::Firm(MERCHANT), IRON)];
    near(units, held);
    near(pop_coin - w.pops[0].holding(COIN), revenue);
    w.settle(&sold);
    near(w.coin(), coin);
    // Nothing is left to sleep in the warehouse, so nothing can rot.
    near(w.merchant().holding(IRON), 0.0);
    assert!(w.module().lots.values().all(|lot| lot.held_qty < MIN_LOT));
    near(w.module().bought_units, held);
    near(w.module().sold_units, held);
    near(w.module().day_net, revenue - held * basis);
    assert!(w.module().day_net > 0.0, "a same-day resale earns the margin");
    near(w.merchant().budget.input_cost, held * basis);
    // The next morning has no shrink to write off.
    let mut next = w.module().clone();
    next.open_day(&w.market, &w.factuals, &|_| 0.0);
    next.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    near(next.day_net, 0.0);
}

#[test]
fn not_buy_back_its_own_re_offer_the_same_day() {
    let mut w = world(0.6).with_merchant(100.0).with_iron_on_offer(100.0);
    w.factuals.config.deal.enabled = true;
    let coin = w.coin();
    w.market_phase();
    let held_first = w.merchant().holding(IRON);
    // A second pass the same day: the merchant's own ask sits under its limit, and it still never takes it.
    let seller_coin = w.firms[0].holding(COIN);
    let merchant_coin = w.merchant().holding(COIN);
    w.market_phase();
    near(w.coin(), coin);
    near(merchant_coin - w.merchant().holding(COIN), w.firms[0].holding(COIN) - seller_coin);
    let own: f64 = w.offers.iter().filter(|o| o.seller == Actor::Firm(MERCHANT)).map(|o| o.amount).sum();
    near(own, w.merchant().holding(IRON));
    assert!(w.merchant().holding(IRON) >= held_first);
}

#[test]
fn re_offer_only_what_clears_the_floor_when_asks_are_off() {
    // With the deal book off no floor is enforced and buyers pay the market price, so a unit
    // bought at the dip is not offered under its cost plus margin.
    let mut w = world(0.6).with_merchant(100.0).with_iron_on_offer(100.0);
    w.factuals.config.deal.enabled = false;
    w.market_phase();
    assert!(w.merchant().holding(IRON) >= 1.0);
    assert!(w.offers.iter().all(|o| o.seller != Actor::Firm(MERCHANT)), "no re-offer under cost plus margin");
}

#[test]
fn re_offer_a_share_of_the_morning_s_units_on_top_of_an_existing_offer() {
    let mut w = world(0.6).with_merchant(100.0);
    w.factuals.config.deal.enabled = true;
    let mut module = DomesticMerchant::new();
    module.record_buy(IRON, 10.0, 6.0);
    let bought = std::collections::BTreeMap::from([(IRON, 10.0), (HEAVY, 4.0), (777, 3.0)]);
    let plans = module.same_day_plans(&bought, &w.market, &w.factuals);
    assert_eq!(plans.len(), 1, "no lot, no plan; an unknown good is not storable");
    near(plans[0].amount, (10.0 * SAME_DAY_OFFER_SHARE).floor());
    assert!(plans[0].floor + 1e-9 >= 0.6 * (1.0 + MIN_MARGIN));
    // Units the host no longer holds are not offered: the offer is cut to the lot.
    module.lots.get_mut(&IRON).expect("lot").held_qty = 4.5;
    near(module.same_day_plans(&bought, &w.market, &w.factuals)[0].amount, 4.0);
    w.firms.clear();
}

#[test]
fn close_a_depleted_merchant_after_its_grace_window_whatever_it_holds() {
    let w = world(0.6);
    let mut module = DomesticMerchant::new();
    module.record_buy(IRON, 10.0, 6.0);
    // Stock at today's price 0.6 is 6 coin: with 5 cash the equity is 11, under the floor.
    near(module.equity(5.0, &w.market, &w.factuals), 11.0);
    for _ in 0..LOW_CAPITAL_GRACE_DAYS - 1 {
        module.track_capital(5.0, &w.market, &w.factuals);
    }
    assert!(!module.should_close(), "still inside the grace window");
    // One day back over the floor clears the count.
    module.track_capital(MIN_VIABLE_EQUITY, &w.market, &w.factuals);
    assert_eq!(module.low_capital_days, 0);
    for _ in 0..LOW_CAPITAL_GRACE_DAYS {
        module.track_capital(5.0, &w.market, &w.factuals);
    }
    assert!(module.should_close() && module.stock_units() >= MIN_LOT, "closes with stock still held");
    assert!(!EconomicModule::DomesticMerchant(module).is_active());
}

#[test]
fn wind_a_depleted_merchant_only_firm_down_and_keep_a_funded_one_open() {
    let mut w = world(0.6).with_merchant(5.0);
    w.module_mut().record_buy(IRON, 10.0, 6.0);
    w.firms[1].property.insert(IRON, FirmPRow::new().with_quantity(10.0));
    let mut rich = world(0.6).with_merchant(500.0);
    for _ in 0..LOW_CAPITAL_GRACE_DAYS {
        w.settle(&HashMap::default());
        rich.settle(&HashMap::default());
    }
    w.firms[1].review_econ_modules();
    assert!(w.firms[1].econ_modules.is_empty() && w.firms[1].is_dead(), "no line and no module left");
    rich.firms[1].review_econ_modules();
    assert!(!rich.firms[1].is_dead() && rich.firms[1].econ_modules.len() == 1, "a funded merchant stays open");
}

// ---------------------------------------------------------------------------
// Storage services
// ---------------------------------------------------------------------------

const WAREHOUSING: usize = 12;
const CHARCOAL: usize = 13;
const WSELL: usize = 101;

impl World {
    /// Adds the storage world: dry charcoal rotting 4% a day at price 1, and
    /// the warehousing service, 100 units covered a bay with decay cut to a
    /// fifth. A warehouse firm holds 10 bays and offers them at `ask`.
    fn with_warehouse(mut self, ask: f64) -> Self {
        let mut charcoal = good(CHARCOAL, 1.0, 0.04, &[]);
        charcoal.storage.classes = vec!["dry_goods".into()];
        let mut bays = good(WAREHOUSING, 0.0, 1.0, &[GoodTag::Restricted]);
        bays.storage.service = Some(crate::game::good::StorageRule {
            protects: vec!["dry_goods".into()],
            capacity: 100.0,
            decay_multiplier: 0.2,
        });
        self.factuals.goods.insert(CHARCOAL, charcoal);
        self.factuals.goods.insert(WAREHOUSING, bays);
        self.market.set_amv(CHARCOAL, 1.0);
        self.market.set_amv(WAREHOUSING, ask);
        let mut seller = Firm::new(WSELL, "warehouse".into());
        seller.property.insert(WAREHOUSING, FirmPRow::new().with_quantity(10.0));
        self.market.firms.insert(WSELL);
        self.firms.push(seller);
        self.offers.push(SellOffer { seller: Actor::Firm(WSELL), good: WAREHOUSING, amount: 10.0 });
        self
    }

    /// The merchant holds `units` of charcoal it paid 1.0 a unit for.
    fn holding_charcoal(mut self, units: f64) -> Self {
        let firm = self.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
        firm.property.insert(CHARCOAL, FirmPRow::new().with_quantity(units));
        {
            let EconomicModule::DomesticMerchant(m) = &mut firm.econ_modules[0] else { unreachable!("expected domestic merchant"); };
            m.lots.insert(CHARCOAL, Lot { held_qty: units, cost_basis: 1.0, age_days: 3.0 });
        }
        self
    }

    fn market_phase_with_book(&mut self) -> ShopBook {
        let mut sales = HashMap::default();
        let mut book = ShopBook::default();
        run_market_phase(
            &mut self.market,
            &self.factuals,
            &mut self.pops,
            &mut self.firms,
            &mut self.offers,
            None,
            &HashSet::default(),
            &mut sales,
            &mut book,
        );
        book
    }

    fn firm(&self, id: usize) -> &Firm {
        self.firms.iter().find(|f| f.id == id).expect("firm")
    }
}

#[test]
fn buy_warehousing_when_the_rot_it_saves_is_worth_more_than_the_ask() {
    // 400 charcoal held, half expected overnight at first: 200 units, 2 bays.
    // A bay saves 100 * 4% * 1.0 * 0.8 = 3.2 coin, so the limit is 3.2 * 0.75.
    let mut w = world(1.0).with_merchant(100.0).with_warehouse(1.0).holding_charcoal(400.0);
    let coin = w.coin();
    let book = w.market_phase_with_book();
    near(w.coin(), coin);
    near(w.merchant().holding(WAREHOUSING), 2.0);
    near(w.firm(WSELL).holding(WAREHOUSING), 8.0);
    let spend = w.module().stats.storage_spend;
    assert!(spend > 0.0 && spend <= 2.0 * 3.2 * STORAGE_BID_SHARE + 1e-9, "spent {spend}");
    near(100.0 - w.merchant().holding(COIN), spend);
    // The bays are not stock: no lot, no unit bought.
    assert!(!w.module().lots.contains_key(&WAREHOUSING));
    near(w.module().bought_units, 0.0);
    near(w.module().stats.storage_units[&WAREHOUSING], 2.0);
    // Filled units count as sought, a firm's demand.
    near(book.sought[&WAREHOUSING], 2.0);
    near(book.firm_sought[&WAREHOUSING], 2.0);
}

#[test]
fn skip_warehousing_that_costs_more_than_the_rot_it_saves() {
    // Ask 5.0 against a limit of 2.4: nothing is bought, and the book shows
    // a buyer priced out at the limit, not a shortage.
    let mut w = world(1.0).with_merchant(100.0).with_warehouse(5.0).holding_charcoal(400.0);
    let coin = w.coin();
    let book = w.market_phase_with_book();
    near(w.coin(), coin);
    near(w.merchant().holding(WAREHOUSING), 0.0);
    near(w.module().stats.storage_spend, 0.0);
    assert!(book.sought.get(&WAREHOUSING).is_none(), "a price too high is not a shortage");
    let (short, bids, count) = book.deal.priced_out[&WAREHOUSING];
    near(short, 2.0);
    assert_eq!(count, 1);
    near(bids, 3.2 * STORAGE_BID_SHARE);
    let (stand_in, n) = book.deal.stand_in[&WAREHOUSING];
    near(stand_in, 3.2 * STORAGE_BID_SHARE);
    assert_eq!(n, 1);
}

#[test]
fn show_a_gap_for_storage_nobody_sells_yet() {
    let mut w = world(1.0).with_merchant(100.0).with_warehouse(1.0).holding_charcoal(400.0);
    w.offers.retain(|o| o.good != WAREHOUSING);
    let book = w.market_phase_with_book();
    near(w.merchant().holding(WAREHOUSING), 0.0);
    // No seller at all: the whole order is sought, and the limit is a stand-in bid.
    near(book.sought[&WAREHOUSING], 2.0);
    near(book.wanted[&WAREHOUSING], 2.0);
    assert!(book.deal.priced_out.get(&WAREHOUSING).is_none());
    assert_eq!(book.deal.stand_in[&WAREHOUSING].1, 1);
}

#[test]
fn buy_no_storage_without_stock_cash_or_a_service() {
    // No stock: nothing to cover.
    let mut w = world(1.0).with_merchant(100.0).with_warehouse(1.0);
    w.market_phase_with_book();
    near(w.merchant().holding(WAREHOUSING), 0.0);
    // No cash: the order is cut to the cash share and then to nothing.
    let mut w = world(1.0).with_merchant(0.5).with_warehouse(1.0).holding_charcoal(400.0);
    w.market_phase_with_book();
    near(w.merchant().holding(WAREHOUSING), 0.0);
    // A world with no storage service has no storage orders at all.
    let mut w = world(1.0).with_merchant(100.0).holding_charcoal_without_good();
    w.market_phase_with_book();
    assert!(w.module().stats.storage_units.is_empty());
}

impl World {
    /// Like [`Self::holding_charcoal`] for a world with no charcoal good: iron.
    fn holding_charcoal_without_good(mut self) -> Self {
        let firm = self.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
        firm.property.insert(IRON, FirmPRow::new().with_quantity(400.0));
        {
            let EconomicModule::DomesticMerchant(m) = &mut firm.econ_modules[0] else { unreachable!("expected domestic merchant"); };
            m.lots.insert(IRON, Lot { held_qty: 400.0, cost_basis: 1.0, age_days: 3.0 });
        }
        self
    }
}

// ---------------------------------------------------------------------------
// Durable storage capital
// ---------------------------------------------------------------------------

const WATER_G: usize = 15;
const PAIL: usize = 16;
const PSELL: usize = 102;

impl World {
    /// Adds liquid stock rotting 4% a day at price 1 and the pail: a durable
    /// storage good that covers 50 units of liquids a night at 30% decay and
    /// rots 1% a night. A pail maker holds 20 and offers them at `ask`.
    fn with_pails(mut self, ask: f64) -> Self {
        let mut water = good(WATER_G, 1.0, 0.04, &[]);
        water.storage.classes = vec!["liquids".into()];
        let mut pail = good(PAIL, 1.0, 0.01, &[]);
        pail.storage.service = Some(crate::game::good::StorageRule {
            protects: vec!["liquids".into()],
            capacity: 50.0,
            decay_multiplier: 0.3,
        });
        self.factuals.goods.insert(WATER_G, water);
        self.factuals.goods.insert(PAIL, pail);
        self.market.set_amv(WATER_G, 1.0);
        self.market.set_amv(PAIL, ask);
        let mut seller = Firm::new(PSELL, "pail maker".into());
        seller.property.insert(PAIL, FirmPRow::new().with_quantity(20.0));
        self.market.firms.insert(PSELL);
        self.firms.push(seller);
        self.offers.push(SellOffer { seller: Actor::Firm(PSELL), good: PAIL, amount: 20.0 });
        self
    }

    /// The merchant holds `units` of water it paid 1.0 a unit for.
    fn holding_water(mut self, units: f64) -> Self {
        let firm = self.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
        firm.property.insert(WATER_G, FirmPRow::new().with_quantity(units));
        {
            let EconomicModule::DomesticMerchant(m) = &mut firm.econ_modules[0] else { unreachable!("expected domestic merchant"); };
            m.lots.insert(WATER_G, Lot { held_qty: units, cost_basis: 1.0, age_days: 3.0 });
        }
        self
    }
}

#[test]
fn value_a_durable_container_over_its_life_up_to_the_payback_cap() {
    // 1000 water, 500 expected overnight: 10 pails. A pail saves 50 * 4% * 1 * 0.7
    // = 1.4 a night. It lasts 1 / 1% = 100 nights, counted at the cap.
    let w = world(1.0).with_merchant(1_000.0).with_pails(2.0).holding_water(1_000.0);
    let mut module = w.module().clone();
    let orders = module.storage_orders(1_000.0, &w.market, &w.factuals, &|_| 0.0);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].good, PAIL);
    near(orders[0].max_price, 1.4 * PAYBACK_CAP_DAYS * STORAGE_BID_SHARE);
    near(orders[0].units, 10.0);
    // A shorter life is counted to its end: a pail that rots 20% a night lasts 5 nights.
    let mut w = w;
    w.factuals.goods.get_mut(&PAIL).expect("pail").decay_rate = 0.2;
    let orders = module.storage_orders(1_000.0, &w.market, &w.factuals, &|_| 0.0);
    near(orders[0].max_price, 1.4 * 5.0 * STORAGE_BID_SHARE);
    // The cash cap counts a unit at its market price when that is under the limit:
    // 20 cash, a quarter of it is 5, two pails at 2.
    let w = world(1.0).with_merchant(20.0).with_pails(2.0).holding_water(1_000.0);
    let mut module = w.module().clone();
    let orders = module.storage_orders(20.0, &w.market, &w.factuals, &|_| 0.0);
    near(orders[0].units, 2.0);
}

#[test]
fn bid_only_for_stock_the_containers_already_held_do_not_cover() {
    let w = world(1.0).with_merchant(1_000.0).with_pails(2.0).holding_water(1_000.0);
    let mut module = w.module().clone();
    // 500 expected overnight. Four pails on the shelf cover 200, so six are bid for.
    let held = |good: usize| if good == PAIL { 4.0 } else { 0.0 };
    let orders = module.storage_orders(1_000.0, &w.market, &w.factuals, &held);
    near(orders[0].units, 6.0);
    // Nine and a half cover 475, so one more pail is bid for.
    let held = |good: usize| if good == PAIL { 9.5 } else { 0.0 };
    near(module.storage_orders(1_000.0, &w.market, &w.factuals, &held)[0].units, 1.0);
    // Ten cover it all: no order, so no new pail.
    let held = |good: usize| if good == PAIL { 10.0 } else { 0.0 };
    assert!(module.storage_orders(1_000.0, &w.market, &w.factuals, &held).is_empty());
}

#[test]
fn buy_a_container_into_the_firm_and_keep_it_out_of_the_trade_lots() {
    let mut w = world(1.0).with_merchant(1_000.0).with_pails(2.0).holding_water(1_000.0);
    let coin = w.coin();
    w.market_phase_with_book();
    near(w.coin(), coin);
    near(w.merchant().holding(PAIL), 10.0);
    near(w.firm(PSELL).holding(PAIL), 10.0);
    // Capital, not stock: no lot, no unit bought, never a dip to buy or resell.
    assert!(!w.module().lots.contains_key(&PAIL));
    near(w.module().bought_units, 0.0);
    assert!(!is_storable(&w.factuals, &w.market, PAIL));
    near(w.module().stats.storage_units[&PAIL], 10.0);
    let spend = w.module().stats.storage_spend;
    assert!(spend > 0.0);
    near(w.module().stats.storage_paid[&PAIL], spend);
    near(1_000.0 - w.merchant().holding(COIN), spend);
    // Night: 10 pails cover 500 of the 1000 water. Pails rot at 1%.
    let market = w.market.clone();
    let firm = w.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
    firm.decay_goods_priced(&w.factuals, &|good| market.price(good));
    let rot = 500.0 * 0.04 * 0.3 + 500.0 * 0.04;
    near(firm.holding(WATER_G), 1_000.0 - rot);
    near(firm.holding(PAIL), 9.9);
    // Morning: the lot follows the water exactly and the pails never enter the books.
    let (water, pails) = (firm.holding(WATER_G), firm.holding(PAIL));
    let mut module = w.module().clone();
    module.open_day(&w.market, &w.factuals, &|good| if good == WATER_G { water } else if good == PAIL { pails } else { 0.0 });
    near(module.lots[&WATER_G].held_qty, water);
    assert!(!module.lots.contains_key(&PAIL));
    near(module.stats.by_good[&WATER_G].rot_units, rot);
    assert!(!module.stats.by_good.contains_key(&PAIL));
    // The day's net is the rot at cost and the pails paid for, exactly.
    module.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    near(module.day_net, -(rot + spend));
}

#[test]
fn keep_the_lots_in_step_with_holdings_after_covered_decay() {
    let mut w = world(1.0).with_merchant(100.0).with_warehouse(1.0).holding_charcoal(400.0);
    w.market_phase_with_book();
    let bays = w.merchant().holding(WAREHOUSING);
    near(bays, 2.0);
    // Night: the merchant's stock rots under cover of 2 bays, 200 units.
    let market = w.market.clone();
    let firm = w.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
    firm.decay_goods_priced(&w.factuals, &|good| market.price(good));
    // 200 covered units rot at 0.8%, 200 uncovered at 4%.
    let rot = 200.0 * 0.04 * 0.2 + 200.0 * 0.04;
    near(firm.holding(CHARCOAL), 400.0 - rot);
    near(firm.holding(WAREHOUSING), 0.0);
    near(firm.storage_log.service_used, 2.0);
    near(firm.storage_log.covered_units, 200.0);
    near(firm.storage_log.saved_units, 200.0 * 0.04 * 0.8);
    // Next morning the books follow the holdings exactly, and the rot is the
    // merchant's loss at cost.
    let held = firm.holding(CHARCOAL);
    let mut module = w.module().clone();
    module.open_day(&w.market, &w.factuals, &|good| if good == CHARCOAL { held } else { 0.0 });
    near(module.lots[&CHARCOAL].held_qty, held);
    near(module.stats.by_good[&CHARCOAL].rot_units, rot);
    near(module.stats.by_good[&CHARCOAL].rot_cost, rot);
    module.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    // Today's net carries the rot and the storage bought yesterday.
    near(module.day_net, -(rot + w.module().stats.storage_spend));
}

#[test]
fn net_the_storage_bill_against_a_day_s_profit_and_learn_the_overnight_share() {
    let mut w = world(1.0).with_merchant(100.0).with_warehouse(1.0).holding_charcoal(400.0);
    w.market_phase_with_book();
    let spend = w.module().stats.storage_spend;
    assert!(spend > 0.0);
    near(w.module().overnight_share(), OVERNIGHT_SHARE_INITIAL);
    // Half the stock sells during the day.
    let mut module = w.module().clone();
    module.close_day(&|good| if good == CHARCOAL { (200.0, 240.0) } else { (0.0, 0.0) }, &w.market, &w.factuals);
    near(module.day_net, 240.0 - 200.0 - spend);
    // Half survived, so the observed share is 0.5 and the smoothed share holds there.
    near(module.overnight_share(), 0.5);
    // A day nothing sells pulls it up by the smoothing step.
    let mut again = module.clone();
    again.storage_orders(100.0, &w.market, &w.factuals, &|_| 0.0);
    again.close_day(&|_| (0.0, 0.0), &w.market, &w.factuals);
    near(again.overnight_share(), 0.5 + OVERNIGHT_SHARE_ALPHA * 0.5);
}

#[test]
fn bid_storage_stretch_by_stretch_dearest_first_and_count_stock_once() {
    // Two dry goods: the pricier one is covered first, and a service that
    // covers a stretch is not counted again for the next.
    let mut w = world(1.0).with_merchant(1_000.0).with_warehouse(0.5).holding_charcoal(200.0);
    let mut gems = good(14, 0.0, 0.04, &[]);
    gems.storage.classes = vec!["dry_goods".into()];
    w.factuals.goods.insert(14, gems);
    w.market.set_amv(14, 5.0);
    {
        let firm = w.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
        firm.property.insert(14, FirmPRow::new().with_quantity(100.0));
        {
            let EconomicModule::DomesticMerchant(m) = &mut firm.econ_modules[0] else { unreachable!("expected domestic merchant"); };
            m.lots.insert(14, Lot { held_qty: 100.0, cost_basis: 5.0, age_days: 3.0 });
        }
    }
    let mut module = w.module().clone();
    let orders = module.storage_orders(1_000.0, &w.market, &w.factuals, &|_| 0.0);
    // Gems: 50 expected nights, half a bay worth 100 * 0.04 * 5 * 0.8 = 16 a bay.
    // Charcoal: 100 expected nights, one bay worth 3.2.
    assert_eq!(orders.len(), 2);
    near(orders[0].max_price, 16.0 * STORAGE_BID_SHARE);
    near(orders[1].max_price, 3.2 * STORAGE_BID_SHARE);
    assert!(orders.iter().all(|o| o.good == WAREHOUSING));
    near(orders[0].units + orders[1].units, 2.0);
}

#[test]
fn morning_sale_plan_merges_with_existing_firm_offer() {
    // Regression: a firm that both produces and trades a good already has a
    // SellOffer from post_sale_offers before run_market_phase runs. The
    // merchant's morning sale plan must merge into that offer (capped at
    // available stock) instead of pushing a duplicate SellOffer that would
    // let buyers oversell the firm's stock.
    let mut w = world(2.0).with_merchant(100.0);
    {
        let firm = w.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
        firm.property.insert(IRON, FirmPRow::new().with_quantity(10.0));
        let EconomicModule::DomesticMerchant(m) = &mut firm.econ_modules[0] else {
            unreachable!("expected domestic merchant");
        };
        m.lots.insert(IRON, Lot { held_qty: 10.0, cost_basis: 1.0, age_days: 3.0 });
    }
    // Simulate firm.post_sale_offers having already listed 6 of its 10 iron.
    w.offers.push(SellOffer {
        seller: Actor::Firm(MERCHANT),
        good: IRON,
        amount: 6.0,
    });
    w.market_phase_banning(&HashSet::default());
    let iron_offers: Vec<&SellOffer> = w
        .offers
        .iter()
        .filter(|o| o.seller == Actor::Firm(MERCHANT) && o.good == IRON)
        .collect();
    assert_eq!(iron_offers.len(), 1, "at most one offer per (seller, good)");
    let avail = w
        .firms
        .iter()
        .find(|f| f.id == MERCHANT)
        .and_then(|f| f.property.get(&IRON))
        .map_or(0.0, |r| r.available());
    assert!(
        iron_offers[0].amount <= avail + 1e-9,
        "merged offer {} must not exceed available stock {}",
        iron_offers[0].amount,
        avail
    );
}
