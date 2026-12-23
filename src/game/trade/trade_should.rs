//! Tests for trade across the border.

use rand::rngs::StdRng;
use rand::SeedableRng;
use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::game::actor::Actor;
use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::{Good, TIME};
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::{Pop, SellOffer, ShopBook};
use crate::game::good::GoodTag;
use crate::game::market::MarketGood;
use crate::game::module::Module;
use crate::game::firm::FirmPRow;
use crate::game::pop_property::PopPRow;

use super::*;

const COIN: usize = 1;
const BREAD: usize = 2;
const DOCK: usize = 10;
const BAKER: usize = 11;
const MERCHANT: usize = 20;

fn good(id: usize, name: &str, mass: f64, tags: &[GoodTag]) -> Good {
    Good {
        id,
        name: name.to_string(),
        class: None,
        decay_rate: 0.0,
        wear_rate: 0.0,
        decay_result: HashMap::new(),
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

/// A bread market with an outside price: one pop selling 1000 time, a
/// dock offering 10000 port handling, a baker with 200 bread and a nation.
struct World {
    factuals: Factuals,
    market: Market,
    pops: Vec<Pop>,
    firms: Vec<Firm>,
    offers: Vec<SellOffer>,
    nation: Nation,
    stats: TradeDayStats,
}

/// Bread sells at `local` here and `outside` abroad, with a depth of 40.
fn world(local: f64, outside: f64) -> World {
    let mut factuals = Factuals::new();
    factuals.goods.insert(TIME, good(TIME, "time", 0.0, &[]));
    factuals.goods.insert(COIN, good(COIN, "duckats", 1.0, &[GoodTag::Money]));
    factuals.goods.insert(BREAD, good(BREAD, "bread", 1.0, &[]));
    factuals.goods.insert(PORT_HANDLING, good(PORT_HANDLING, "port_handling", 0.0, &[GoodTag::Restricted]));
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    market.set_amv(BREAD, local);
    market.set_amv(PORT_HANDLING, 0.01);
    let mut row = MarketGood::new();
    row.sought_avg = 40.0;
    market.goods.insert(BREAD, row);
    let mut ext = ExternalMarket::new();
    ext.volatility = 0.0;
    ext.mean_reversion = 0.0;
    ext.goods.insert(BREAD, ExternalGood::new(outside, 0.1, ext.default_capacity));
    market.external = Some(ext);
    let mut pop = Pop::new(1);
    pop.property.insert(TIME, PopPRow::new(1000.0));
    let mut dock = Firm::new(DOCK, "dock".into());
    dock.property.insert(PORT_HANDLING, FirmPRow::new().with_quantity(10_000.0));
    let mut baker = Firm::new(BAKER, "baker".into());
    baker.property.insert(BREAD, FirmPRow::new().with_quantity(200.0));
    let offers = vec![
        SellOffer { seller: Actor::Pop(1), good: TIME, amount: 1000.0 },
        SellOffer { seller: Actor::Firm(DOCK), good: PORT_HANDLING, amount: 10_000.0 },
    ];
    World {
        factuals,
        market,
        pops: vec![pop],
        firms: vec![dock, baker],
        offers,
        nation: Nation::new(1, "Kingdom"),
        stats: TradeDayStats::default(),
    }
}

impl World {
    /// A local merchant holding `coin`.
    fn with_merchant(mut self, coin: f64) -> Self {
        let mut firm = Firm::new(MERCHANT, "merchants".into());
        firm.econ_modules.push(crate::game::econ_module::EconomicModule::new_border_merchant(0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(coin));
        self.firms.push(firm);
        self
    }

    /// The baker's bread goes on offer.
    fn with_bread_on_offer(mut self) -> Self {
        self.offers.push(SellOffer { seller: Actor::Firm(BAKER), good: BREAD, amount: 200.0 });
        self
    }

    fn with_tariff(mut self, rate: f64, import: bool, export: bool) -> Self {
        self.nation.push_module(Module::Tariff { good: None, rate, import, export });
        self
    }

    /// The treasury holds `coin` coin, and a blanket subvention on bread is enacted.
    fn with_subvention(mut self, treasury: f64, rate: f64, import: bool, export: bool) -> Self {
        self.nation.receive(COIN, treasury);
        self.nation.push_module(Module::Subvention { good: Some(BREAD), rate, import, export });
        self
    }

    /// Every unit of coin in the world, the foreign trader's included.
    fn coin(&self) -> f64 {
        self.pops.iter().map(|p| p.holding(COIN)).sum::<f64>()
            + self.firms.iter().map(|f| f.holding(COIN)).sum::<f64>()
            + self.nation.holding(COIN)
    }

    /// Runs the day's trade with the foreign trader in, then sweeps it,
    /// as [`crate::playstate::PlayState`] does. Returns coin before less
    /// coin after, plus border in, less border out: 0 when every coin
    /// was booked.
    fn trade(&mut self) -> f64 {
        self.firms.push(foreign_trader());
        let before = self.coin();
        let mut sales = HashMap::new();
        let mut book = ShopBook::default();
        run_trade_phase(
            &mut self.market,
            &self.factuals,
            &mut self.pops,
            &mut self.firms,
            &mut self.offers,
            Some(&mut self.nation),
            &HashSet::new(),
            &mut sales,
            &mut book,
        );
        let mut ext = self.market.external.take().expect("external market");
        let at = self.firms.iter().position(|f| f.id == FOREIGN_TRADER_ID).expect("foreign trader");
        let mut foreign = self.firms.remove(at);
        ext.sweep_foreign_trader(&self.market, &mut foreign);
        self.stats = ext.today.clone();
        self.market.external = Some(ext);
        let after = self.coin();
        after - (before + self.stats.border_in_total() - self.stats.border_out_total())
    }

    fn merchant(&self) -> &Firm {
        self.firms.iter().find(|f| f.id == MERCHANT).expect("merchant")
    }
}

#[test]
fn keep_labor_services_and_land_at_home() {
    let mut factuals = Factuals::new();
    let tags: [(usize, &[GoodTag]); 8] = [
        (1, &[]),
        (2, &[GoodTag::Untradeable]),
        (3, &[GoodTag::Restricted]),
        (4, &[GoodTag::Immobile]),
        (5, &[GoodTag::Skill]),
        (6, &[GoodTag::Auctioned]),
        (7, &[GoodTag::LandUse]),
        (8, &[GoodTag::Money]),
    ];
    for (id, tag) in tags {
        factuals.goods.insert(id, good(id, &format!("g{id}"), 1.0, tag));
    }
    let mut market = Market::new(1);
    assert!(is_tradeable(&factuals, &market, 1));
    for id in 2..=7 {
        assert!(!is_tradeable(&factuals, &market, id), "good {id} must stay home");
    }
    assert!(is_tradeable(&factuals, &market, 8), "money is tradeable until it is the market's currency");
    market.currencies.push(8);
    assert!(!is_tradeable(&factuals, &market, 8), "the market's own currency stays home");
    assert!(!is_tradeable(&factuals, &market, 99), "an unknown good stays home");
}

#[test]
fn tag_the_local_services_and_shoreline_in_the_world_data() {
    let factuals = Factuals::load_from_path(Path::new(env!("CARGO_MANIFEST_DIR")).join("data/world")).expect("world data");
    for id in [0usize, 46, 110, 111, 112, 114] {
        assert!(factuals.goods[&id].is_restricted(), "good {id} must be restricted");
    }
    let shoreline = &factuals.goods[&118];
    assert!(shoreline.is_auctioned() && shoreline.is_restricted() && shoreline.is_immobile());
    near(shoreline.decay_rate, 0.0);
    for id in [119usize, 120] {
        assert!(factuals.goods[&id].is_restricted());
        near(factuals.goods[&id].decay_rate, 1.0);
    }
    assert_eq!(factuals.goods[&120].name, "port_handling");
    assert_eq!(factuals.processes[&128].name, "shoreline use");
    assert_eq!(factuals.processes[&129].outputs[0].good, PORT_HANDLING);
    assert!(factuals.processes[&129]
        .process_tags
        .iter()
        .any(|tag| matches!(tag, crate::game::process::ProcessTag::Industrial)));
    // No other good or process takes an id the shoreline uses.
    assert_eq!(factuals.processes.values().filter(|p| p.id == 128 || p.id == 129).count(), 2);
}

#[test]
fn load_the_worlds_external_prices_and_a_scenarios_override() {
    let world = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let mut factuals = Factuals::load_from_path(world.join("world")).expect("world data");
    let data = factuals.external_market.clone().expect("the world has an external market");
    assert!(!data.goods.is_empty());
    near(data.amv_sensitivity_divisor, 1000.0);
    assert!((0.08..=0.12).contains(&data.transport_rate));
    let market = Market::new(1);
    for (&id, row) in &data.goods {
        assert!(row.base_price > 0.0, "good {id} needs a price");
        assert!(is_tradeable(&factuals, &market, id), "good {id} is priced abroad but cannot cross");
    }
    let names = factuals.goods.clone();
    let by_name = |data: &ExternalMarketData, name: &str| {
        let id = names.values().find(|g| g.name == name).expect(name).id;
        data.goods[&id].base_price
    };
    near(by_name(&data, "cotton"), 0.20);
    factuals.merge_external_market(world.join("firm_tester/external_market.toml")).expect("scenario file");
    let merged = factuals.external_market.clone().expect("merged");
    near(by_name(&merged, "cotton"), 0.14);
    near(by_name(&merged, "bread"), 0.30);
    near(by_name(&merged, "iron"), by_name(&data, "iron"));
    assert_eq!(merged.goods.len(), data.goods.len());
    // A scenario with no file changes nothing.
    let before = factuals.external_market.clone();
    factuals.merge_external_market(world.join("nowhere/external_market.toml")).expect("a missing file is fine");
    assert_eq!(factuals.external_market, before);
}

#[test]
fn enable_trade_by_default_and_let_a_file_switch_it_off_and_on() {
    let goods: HashMap<usize, Good> = [(BREAD, good(BREAD, "bread", 1.0, &[]))].into();
    assert!(ExternalMarketData::default().enabled, "trade is on by default");
    let mut data = ExternalMarketData::load_from_toml("transport_rate = 0.12\n", &goods).expect("loads");
    assert!(data.enabled, "a file without the key leaves it on");
    data.apply_toml("enabled = false\n", &goods).expect("applies");
    assert!(!data.enabled);
    near(data.transport_rate, 0.12);
    data.apply_toml("enabled = true\n", &goods).expect("applies");
    assert!(data.enabled);
}

#[test]
fn drop_the_external_market_when_a_scenario_file_disables_trade() {
    let world = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let mut factuals = Factuals::load_from_path(world.join("world")).expect("world data");
    assert!(factuals.external_market.is_some(), "the world file leaves trade on by default");
    // The firm tester's own file keeps it on.
    factuals.merge_external_market(world.join("firm_tester/external_market.toml")).expect("scenario file");
    assert!(factuals.external_market.as_ref().is_some_and(|data| data.enabled));
    let off = std::env::temp_dir().join(format!("trade_off_{}_data.toml", std::process::id()));
    std::fs::write(&off, "enabled = false\n").expect("write overlay");
    factuals.merge_external_market(&off).expect("overlay merges");
    std::fs::remove_file(&off).ok();
    assert!(factuals.external_market.is_none(), "enabled = false leaves no external market");
}

#[test]
fn load_an_external_market_file_and_lay_another_over_it() {
    let goods: HashMap<usize, Good> = [(BREAD, good(BREAD, "bread", 1.0, &[])), (3, good(3, "beer", 1.0, &[]))].into();
    let mut data = ExternalMarketData::load_from_toml(
        "transport_rate = 0.12\n[[goods]]\nname = \"bread\"\nbase_price = 0.5\n[[goods]]\nname = \"beer\"\nbase_price = 0.2\ntransport_rate = 0.08\n",
        &goods,
    )
    .expect("loads");
    near(data.transport_rate, 0.12);
    near(data.goods[&BREAD].base_price, 0.5);
    near(data.goods[&3].transport_rate.expect("own rate"), 0.08);
    near(data.amv_sensitivity_divisor, 1000.0);
    data.apply_toml("volatility = 0.01\n[[goods]]\nname = \"bread\"\nbase_price = 0.9\n", &goods).expect("applies");
    near(data.volatility, 0.01);
    near(data.goods[&BREAD].base_price, 0.9);
    near(data.goods[&3].base_price, 0.2);
    let live = ExternalMarket::from_data(&data);
    near(live.price(BREAD).expect("priced"), 0.9);
    near(live.goods[&BREAD].transport_rate, 0.12);
    near(live.goods[&3].transport_rate, 0.08);
    assert_eq!(live.price(99), None);
}

#[test]
fn refuse_a_bad_external_market_file_and_change_nothing() {
    let goods: HashMap<usize, Good> = [(BREAD, good(BREAD, "bread", 1.0, &[]))].into();
    let mut data = ExternalMarketData::default();
    let before = data.clone();
    for text in [
        "[[goods]]\nname = \"salt\"\nbase_price = 1.0\n",
        "[[goods]]\nname = \"bread\"\nbase_price = -1.0\n",
        "[[goods]]\nname = \"bread\"\nbase_price = 1.0\n[[goods]]\nname = \"bread\"\nbase_price = 2.0\n",
        "transport_rate = 2.0\n",
        "volatility = -0.1\n",
        "mystery = 1\n",
    ] {
        assert!(data.apply_toml(text, &goods).is_err(), "{text} must be refused");
        assert_eq!(data, before, "an error applies nothing");
    }
}

#[test]
fn move_an_external_price_a_thousandth_as_fast_as_a_local_one() {
    let slow = ExternalMarket::flow_step(1.0, 40.0, 40.0, 1000.0) - 1.0;
    let fast = ExternalMarket::flow_step(1.0, 40.0, 40.0, 1.0) - 1.0;
    near(fast, LOCAL_AMV_STEP);
    assert!((fast / slow - 1000.0).abs() < 1e-6, "{}", fast / slow);
    assert!(ExternalMarket::flow_step(1.0, -40.0, 40.0, 1000.0) < 1.0, "net exports lower the price");
    near(ExternalMarket::new().amv_sensitivity_divisor, 1000.0);
    assert!((0.08..=0.12).contains(&ExternalMarket::new().transport_rate));
}

#[test]
fn walk_an_external_price_back_toward_its_base() {
    let mut price = 2.0;
    for _ in 0..200 {
        let next = ExternalMarket::walk_step(price, 1.0, 0.05, 0.0, 0.0);
        assert!(next < price && next >= 1.0, "a price above base falls toward it");
        price = next;
    }
    assert!((price - 1.0).abs() < 1e-3);
    let mut low = 0.5;
    for _ in 0..200 {
        low = ExternalMarket::walk_step(low, 1.0, 0.05, 0.0, 0.0);
    }
    assert!((low - 1.0).abs() < 1e-3, "a price under base rises to it");
    // Noise moves it a share of base, and the walk is held in a band.
    near(ExternalMarket::walk_step(1.0, 1.0, 0.0, 0.01, 1.0), 1.01);
    near(ExternalMarket::walk_step(100.0, 1.0, 0.0, 0.0, 0.0), 10.0);
}

#[test]
fn step_the_same_walk_from_the_same_seed() {
    let make = || {
        let mut ext = ExternalMarket::new();
        ext.goods.insert(BREAD, ExternalGood::new(1.0, 0.1, ext.default_capacity));
        ext
    };
    let (mut a, mut b) = (make(), make());
    for day in 0..50u64 {
        a.step_prices(day, &BTreeMap::new(), &BTreeMap::new());
        b.step_prices(day, &BTreeMap::new(), &BTreeMap::new());
        a.days += 1;
        b.days += 1;
    }
    assert_eq!(a, b);
    assert!(a.goods[&BREAD].price != 1.0, "momentum moves the price");
    assert!((0.3..=3.0).contains(&a.goods[&BREAD].price), "and it stays bounded, got {}", a.goods[&BREAD].price);
}

#[test]
fn widen_the_band_by_tariffs_and_the_docks_fee() {
    let w = world(1.0, 0.5);
    let ext = w.market.external.as_ref().expect("external");
    let open = ext.band(BREAD, 0.0, 0.0, 0.01, 1.0).expect("band");
    near(open.handling_units, 0.05);
    near(open.import_cost, 0.5 * 1.1 + 0.01 * 0.05);
    near(open.export_net, 0.5 * 0.9 - 0.01 * 0.05);
    let taxed = ext.band(BREAD, 0.10, 0.20, 0.01, 1.0).expect("band");
    near(taxed.import_cost - open.import_cost, 0.05);
    near(open.export_net - taxed.export_net, 0.10);
    assert!(ext.band(99, 0.0, 0.0, 0.01, 1.0).is_none());
}

#[test]
fn let_a_foreign_trader_import_what_costs_more_at_home_and_balance_the_coin() {
    let mut w = world(1.0, 0.5);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.import_units, 40.0);
    near(w.stats.foreign_units, 40.0);
    near(w.stats.local_units, 0.0);
    near(w.stats.by_good[&BREAD].import_units, 40.0);
    // The trader is paid in for the dock's handling, 2 units at 0.01.
    near(w.stats.border_in[&COIN], 0.02);
    near(w.stats.handling_paid, 0.02);
    near(w.firms.iter().find(|f| f.id == DOCK).unwrap().holding(COIN), 0.02);
    near(w.stats.crew_wages, 0.0);
    // The goods are on offer, never below what they cost to land.
    let posted: f64 = w.offers.iter().filter(|o| o.good == BREAD).map(|o| o.amount).sum();
    near(posted, 40.0);
}

#[test]
fn let_a_foreign_trader_export_what_costs_less_at_home_and_balance_the_coin() {
    let mut w = world(0.3, 0.5).with_bread_on_offer();
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.export_units, 40.0);
    near(w.stats.foreign_units, 40.0);
    let baker = w.firms.iter().find(|f| f.id == BAKER).unwrap();
    near(baker.holding(BREAD), 160.0);
    // Foreign exporter bids at competitive export parity:
    // (0.5 * 0.9 - 0.01 * 0.05) / 1.02 per unit, lifting local sellers above collapsed asks.
    let parity_bid = (0.5 * 0.9 - 0.01 * 0.05) / 1.02;
    near(baker.holding(COIN), 40.0 * parity_bid);
    near(w.stats.border_in[&COIN], 40.0 * parity_bid + 0.02);
    assert!(w.stats.border_out.is_empty());
}

#[test]
fn let_a_local_merchant_import_and_keep_its_wages_and_profit_at_home() {
    let mut w = world(1.0, 0.5).with_merchant(1000.0);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.local_units, 40.0);
    near(w.stats.foreign_units, 0.0);
    // The crew is paid in local coin, 0.0125 time a unit at 1 each, to a local pop.
    near(w.stats.crew_wages, 0.5);
    near(w.pops[0].holding(COIN), 0.5);
    // Only the goods, 40 at 0.5 and a tenth for transport, cross the border.
    near(w.stats.border_out[&COIN], 22.0);
    assert!(w.stats.border_in.is_empty());
    near(w.merchant().holding(COIN), 1000.0 - 22.0 - 0.02 - 0.5);
    near(w.merchant().holding(BREAD), 40.0);
    near(w.merchant().border_merchant().unwrap().imported, 40.0);
    let floor = w.merchant().deal.ask_floor[&BREAD];
    assert!(floor > 0.5, "the ask floor is the landed cost, got {floor}");
}

#[test]
fn let_a_local_merchant_export_and_keep_the_profit_at_home() {
    let mut w = world(0.3, 0.5).with_bread_on_offer().with_merchant(1000.0);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.local_units, 40.0);
    near(w.stats.foreign_units, 0.0);
    // It paid the baker 12, the dock 0.02 and the crew 0.5, and was paid
    // 18 over the border: the profit stays with the merchant.
    near(w.stats.border_in[&COIN], 18.0);
    assert!(w.stats.border_out.is_empty());
    near(w.merchant().holding(COIN), 1000.0 + 18.0 - 12.0 - 0.02 - 0.5);
    near(w.pops[0].holding(COIN), 0.5);
    near(w.firms.iter().find(|f| f.id == BAKER).unwrap().holding(COIN), 12.0);
}

#[test]
fn crowd_the_foreign_trader_out_with_local_merchants_first() {
    let mut rich = world(1.0, 0.5).with_merchant(1000.0);
    assert!(rich.trade().abs() < 1e-9);
    near(rich.stats.foreign_share(), 0.0);
    let mut poor = world(1.0, 0.5).with_merchant(10.0);
    let off = poor.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    assert!(poor.stats.local_units > 0.0 && poor.stats.foreign_units > 0.0, "the merchant runs dry and the foreigner fills the rest");
    near(poor.stats.local_units + poor.stats.foreign_units, 40.0);
    near(poor.stats.foreign_share(), poor.stats.foreign_units / 40.0);
    assert!(poor.merchant().holding(COIN) >= 0.0);
}

#[test]
fn widen_the_price_band_with_a_subvention() {
    let mut ext = ExternalMarket::new();
    ext.goods.insert(BREAD, ExternalGood::new(1.0, 0.1, ext.default_capacity));
    let open = ext.band(BREAD, 0.0, 0.0, 0.0, 1.0).expect("band");
    let paid = ext.band_with_subvention(BREAD, 0.0, 0.0, 0.10, 0.20, 0.0, 1.0).expect("band");
    near(open.import_cost, 1.1);
    near(paid.import_cost, 1.0);
    near(open.export_net, 0.9);
    near(paid.export_net, 1.1);
    near(paid.import_before_fee(), 1.0);
    near(paid.export_before_fee(), 1.1);
    // A subsidy never takes an import below free.
    let huge = ext.band_with_subvention(BREAD, 0.0, 0.0, 5.0, 0.0, 0.0, 1.0).expect("band");
    near(huge.import_cost, 0.0);
    // It sets against a tariff in the same band.
    let both = ext.band_with_subvention(BREAD, 0.10, 0.0, 0.05, 0.0, 0.0, 1.0).expect("band");
    near(both.import_cost, 1.15);
}

#[test]
fn pay_a_local_merchant_an_import_subvention_out_of_the_treasury() {
    let mut w = world(1.0, 0.5).with_merchant(1000.0).with_subvention(100.0, 0.10, true, false);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.local_units, 40.0);
    // 10% of 0.5 outside price on 40 units.
    near(w.stats.import_subventions, 2.0);
    near(w.stats.export_subventions, 0.0);
    near(w.nation.holding(COIN), 98.0);
    near(w.nation.last_day.subvention_paid, 2.0);
    near(w.merchant().holding(COIN), 1000.0 - 22.0 - 0.02 - 0.5 + 2.0);
    // The treasury's payment is charged to the module.
    near(w.nation.module_stats[0].today_cost, 2.0);
    let floor = w.merchant().deal.ask_floor[&BREAD];
    assert!(floor < 0.5 * 1.1 + 0.02, "the subsidy lowers the landed cost, got {floor}");
}

#[test]
fn pay_a_local_merchant_an_export_subvention_out_of_the_treasury() {
    let mut w = world(0.3, 0.5).with_bread_on_offer().with_merchant(1000.0).with_subvention(100.0, 0.10, false, true);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.local_units, 40.0);
    near(w.stats.export_subventions, 2.0);
    near(w.stats.import_subventions, 0.0);
    near(w.nation.holding(COIN), 98.0);
    near(w.merchant().holding(COIN), 1000.0 + 18.0 + 2.0 - 12.0 - 0.02 - 0.5);
}

#[test]
fn pay_a_foreign_importer_a_subvention_and_book_it_over_the_border() {
    let mut w = world(1.0, 0.5).with_subvention(100.0, 0.10, true, false);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.foreign_units, 40.0);
    near(w.stats.import_subventions, 2.0);
    near(w.nation.holding(COIN), 98.0);
    // The foreign trader holds the coin at day's end and it is swept out.
    assert!(w.stats.border_out_total() >= 2.0 - 1e-9, "the subsidy leaves as border_out");
}

#[test]
fn pay_a_foreign_exporter_a_subvention_and_book_it_over_the_border() {
    let mut w = world(0.3, 0.5).with_bread_on_offer().with_subvention(100.0, 0.10, false, true);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.foreign_units, 40.0);
    near(w.stats.export_subventions, 2.0);
    near(w.nation.holding(COIN), 98.0);
}

#[test]
fn never_pay_a_subvention_the_treasury_cannot_cover() {
    // 1 coin covers 20 units at 0.05 a unit.
    let mut w = world(1.0, 0.5).with_merchant(1000.0).with_subvention(1.0, 0.10, true, false);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    assert!(w.stats.import_subventions <= 1.0 + 1e-9);
    assert!(w.nation.holding(COIN) >= 0.0);
    assert!(w.stats.local_units + w.stats.foreign_units <= 40.0 + 1e-9);
    // An empty treasury pays nothing, and trade goes on without it.
    let mut broke = world(1.0, 0.5).with_merchant(1000.0).with_subvention(0.0, 0.10, true, false);
    let off = broke.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(broke.stats.import_subventions, 0.0);
    near(broke.nation.holding(COIN), 0.0);
    near(broke.stats.local_units, 40.0);
}

#[test]
fn make_a_subvention_widen_the_margin_a_tariff_narrows() {
    // Outside 0.5 lands at 0.55 and sells at 1.0: both trade. Subsidized to 0.50 the import
    // margin is wider than with no law, and a tariff of the same rate narrows it.
    let mut ext = ExternalMarket::new();
    ext.goods.insert(BREAD, ExternalGood::new(0.5, 0.1, ext.default_capacity));
    let plain = ext.band(BREAD, 0.0, 0.0, 0.0, 1.0).unwrap().import_before_fee();
    let taxed = ext.band(BREAD, 0.1, 0.0, 0.0, 1.0).unwrap().import_before_fee();
    let paid = ext.band_with_subvention(BREAD, 0.0, 0.0, 0.1, 0.0, 0.0, 1.0).unwrap().import_before_fee();
    assert!(taxed > plain && plain > paid);
}

#[test]
fn trade_nothing_inside_the_band() {
    let mut w = world(0.52, 0.5);
    let off = w.trade();
    assert!(off.abs() < 1e-9);
    near(w.stats.import_units + w.stats.export_units, 0.0);
    assert!(w.market.external.as_ref().unwrap().opportunities.is_empty());
}

#[test]
fn keep_a_banned_or_home_only_good_off_the_border() {
    let mut w = world(1.0, 0.5);
    w.factuals.goods.get_mut(&BREAD).unwrap().tags.insert(GoodTag::Restricted);
    assert!(w.trade().abs() < 1e-9);
    near(w.stats.import_units, 0.0);
    let mut w = world(1.0, 0.5);
    w.firms.push(foreign_trader());
    let mut sales = HashMap::new();
    let mut book = ShopBook::default();
    let banned = HashSet::from([BREAD]);
    run_trade_phase(&mut w.market, &w.factuals, &mut w.pops, &mut w.firms, &mut w.offers, Some(&mut w.nation), &banned, &mut sales, &mut book);
    near(w.market.external.as_ref().unwrap().today.import_units, 0.0);
}

#[test]
fn do_nothing_with_no_external_market() {
    let mut w = world(1.0, 0.5);
    w.market.external = None;
    w.firms.push(foreign_trader());
    let (offers, coin) = (w.offers.len(), w.coin());
    let mut sales = HashMap::new();
    let mut book = ShopBook::default();
    run_trade_phase(&mut w.market, &w.factuals, &mut w.pops, &mut w.firms, &mut w.offers, Some(&mut w.nation), &HashSet::new(), &mut sales, &mut book);
    assert_eq!(w.offers.len(), offers);
    near(w.coin(), coin);
    assert!(w.market.external.is_none());
}

#[test]
fn take_a_tariff_into_the_treasury_and_book_the_border_coin() {
    let mut w = world(1.0, 0.5).with_tariff(0.10, true, false);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    // 40 units, a tenth of the 0.5 outside price each.
    near(w.stats.import_tariffs, 2.0);
    near(w.nation.holding(COIN), 2.0);
    near(w.nation.last_day.tariff_collected, 2.0);
    near(w.nation.module_stats[0].today_revenue, 2.0);
    near(w.stats.border_in[&COIN], 2.02);
}

#[test]
fn let_a_tariff_close_a_trade_the_open_border_allows() {
    let mut open = world(0.58, 0.5);
    assert!(open.trade().abs() < 1e-9);
    assert!(open.stats.import_units > 0.0, "0.58 is over the open import edge of 0.5505");
    let mut taxed = world(0.58, 0.5).with_tariff(0.10, true, false);
    assert!(taxed.trade().abs() < 1e-9);
    near(taxed.stats.import_units, 0.0);
    near(taxed.nation.holding(COIN), 0.0);
}

#[test]
fn take_an_export_tariff_off_the_exporters_margin() {
    let mut w = world(0.3, 0.5).with_bread_on_offer().with_tariff(0.10, false, true);
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.export_units, 40.0);
    near(w.stats.export_tariffs, 2.0);
    near(w.nation.holding(COIN), 2.0);
    near(w.stats.import_tariffs, 0.0);
}

#[test]
fn scale_a_tariff_by_its_administrative_effectiveness() {
    let mut w = world(1.0, 0.5).with_tariff(0.10, true, false);
    w.nation.module_stats[0].effectiveness = 0.5;
    let off = w.trade();
    assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
    near(w.stats.import_tariffs, 1.0);
    near(w.nation.holding(COIN), 1.0);
}

#[test]
fn total_the_border_coin_over_many_days_with_the_sweep() {
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    let mut ext = ExternalMarket::new();
    let (mut want_in, mut want_out) = (0.0, 0.0);
    for day in 1..=4 {
        // The trade phase books the day, and folds it in, before the sweep.
        ext.today = TradeDayStats::default();
        let paid_in = 2.0 * day as f64;
        let paid_out = 0.5 * day as f64;
        *ext.today.border_in.entry(COIN).or_insert(0.0) += paid_in;
        *ext.today.border_out.entry(COIN).or_insert(0.0) += paid_out;
        let today = ext.today.clone();
        ext.total.add(&today);
        // Then the foreign trader sells its imports and is swept out.
        let mut trader = foreign_trader();
        let takings = 10.0 * day as f64;
        trader.property.insert(COIN, FirmPRow::new().with_quantity(takings));
        ext.sweep_foreign_trader(&market, &mut trader);
        near(trader.holding(COIN), 0.0);
        near(ext.today.border_out[&COIN], paid_out + takings);
        want_in += paid_in;
        want_out += paid_out + takings;
        near(ext.total.border_in[&COIN], want_in);
        near(ext.total.border_out[&COIN], want_out);
    }
    near(ext.total.border_in_total(), 2.0 + 4.0 + 6.0 + 8.0);
    near(ext.total.border_out_total(), 0.5 + 1.0 + 1.5 + 2.0 + 100.0);
}

#[test]
fn keep_the_border_totals_in_step_with_each_days_books_over_many_days() {
    // A merchant importing pays the border out, one exporting is paid in.
    for (mut w, importing) in [(world(1.0, 0.5).with_merchant(1000.0), true), (world(0.3, 0.5).with_bread_on_offer().with_merchant(1000.0), false)] {
        let (mut day_in, mut day_out) = (0.0, 0.0);
        for _ in 0..3 {
            let off = w.trade();
            assert!(off.abs() < 1e-9, "every coin is booked, off by {off}");
            day_in += w.stats.border_in_total();
            day_out += w.stats.border_out_total();
        }
        let ext = w.market.external.as_ref().expect("external market");
        if importing {
            assert!(day_out > 0.0, "an import is paid for over the border");
        } else {
            assert!(day_in > 0.0, "an export is paid for from the border");
        }
        near(ext.total.border_in_total(), day_in);
        near(ext.total.border_out_total(), day_out);
        assert_eq!(ext.days, 3);
    }
}

#[test]
fn sweep_the_foreign_traders_coin_and_goods_out() {
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    let mut trader = foreign_trader();
    trader.property.insert(COIN, FirmPRow::new().with_quantity(7.5));
    trader.property.insert(BREAD, FirmPRow::new().with_quantity(3.0));
    let mut stats = TradeDayStats::default();
    sweep_foreign_trader(&market, &mut trader, &mut stats);
    near(stats.border_out[&COIN], 7.5);
    near(trader.holding(COIN), 0.0);
    near(trader.holding(BREAD), 0.0);
    assert!(trader.is_foreign_trader());
    assert_eq!(trader.id, FOREIGN_TRADER_ID);
}

#[test]
fn move_global_prices_with_three_layer_momentum_and_floor_guardrail() {
    let mut ext = ExternalMarket::new();
    ext.goods.insert(BREAD, ExternalGood::new(0.20, 0.1, ext.default_capacity));
    // A low-priced good starting below 0.1 tests the upward-bias floor guardrail.
    const CHEAP: usize = 3;
    ext.goods.insert(CHEAP, ExternalGood::new(0.05, 0.1, ext.default_capacity));

    let mut min_bread = f64::INFINITY;
    let mut max_bread = 0.0_f64;
    let mut min_cheap = f64::INFINITY;
    for day in 0..1000u64 {
        ext.step_prices(day ^ 0xA5A5_1234, &BTreeMap::new(), &BTreeMap::new());
        ext.days += 1;
        let pb = ext.goods[&BREAD].price;
        let pc = ext.goods[&CHEAP].price;
        assert!(pb.is_finite() && pc.is_finite());
        min_bread = min_bread.min(pb);
        max_bread = max_bread.max(pb);
        min_cheap = min_cheap.min(pc);
    }
    // Noticeable movement (far more than the old +/-0.6%), without pinning or bottoming out.
    assert!(max_bread - min_bread > 0.05, "3-layer momentum should move prices noticeably: {min_bread}..{max_bread}");
    assert!(min_bread >= 0.02 && max_bread <= 2.0, "bread stayed in reasonable bounds: {min_bread}..{max_bread}");
    assert!(min_cheap >= PRICE_HARD_FLOOR, "cheap good never bottomed out below floor: {min_cheap}");

    // Directly verify upward bias below 0.1 vs neutral above 0.1.
    let mut rng_low = StdRng::seed_from_u64(999);
    let mut rng_high = StdRng::seed_from_u64(999);
    let ups_low = (0..1000).filter(|_| ExternalMarket::roll_momentum_layer(&mut rng_low, 0.02, 0.02) > 0.0).count();
    let ups_high = (0..1000).filter(|_| ExternalMarket::roll_momentum_layer(&mut rng_high, 0.50, 0.02) > 0.0).count();
    assert!(ups_low > 750, "below 0.1 should strongly bias rolls upward, got {ups_low}/1000");
    assert!((440..=560).contains(&ups_high), "above 0.1 should be ~50/50, got {ups_high}/1000");
}

#[test]
fn accelerate_external_price_movement_past_global_capacity() {
    let cap = 500.0;
    let within_imp = ExternalMarket::flow_step_with_capacity(1.0, 250.0, 500.0, 1000.0, cap) - 1.0;
    let over_1x_imp = ExternalMarket::flow_step_with_capacity(1.0, 1000.0, 500.0, 1000.0, cap) - 1.0;
    let over_2x_imp = ExternalMarket::flow_step_with_capacity(1.0, 1500.0, 500.0, 1000.0, cap) - 1.0;
    assert!(within_imp > 0.0 && over_1x_imp > within_imp * 10.0, "past capacity accelerates: {within_imp} vs {over_1x_imp}");
    assert!(over_2x_imp > over_1x_imp * 2.0, "second step past capacity accelerates further: {over_1x_imp} vs {over_2x_imp}");

    let over_1x_exp = 1.0 - ExternalMarket::flow_step_with_capacity(1.0, -1000.0, 500.0, 1000.0, cap);
    let over_2x_exp = 1.0 - ExternalMarket::flow_step_with_capacity(1.0, -1500.0, 500.0, 1000.0, cap);
    assert!(over_1x_exp > 0.0 && over_2x_exp > over_1x_exp * 2.0, "exports accelerate downward past capacity");

    // Extreme volume stays clamped and finite.
    let extreme = ExternalMarket::flow_step_with_capacity(1.0, 1e9, 500.0, 1000.0, cap);
    assert!(extreme.is_finite() && extreme <= 1.0 + MAX_FLOW_STEP + 1e-9);
}

#[test]
fn price_foreign_imports_at_competitive_landed_parity() {
    let mut w = world(2.0, 0.5);
    w.factuals.config.deal.enabled = true;
    w.firms.push(foreign_trader());
    let mut sales = HashMap::new();
    let mut book = ShopBook::default();
    run_trade_phase(
        &mut w.market,
        &w.factuals,
        &mut w.pops,
        &mut w.firms,
        &mut w.offers,
        Some(&mut w.nation),
        &HashSet::new(),
        &mut sales,
        &mut book,
    );
    // post_asks runs right after run_trade_phase in market_day; verify it preserves parity ask.
    w.market.post_asks(&w.factuals, &mut w.pops, &mut w.firms, &w.offers);
    let foreign = w.firms.iter().find(|f| f.id == FOREIGN_TRADER_ID).expect("foreign trader");
    let ask = foreign.deal.ask_abs.get(&BREAD).copied().expect("foreign parity ask set");
    let landed = foreign.deal.ask_floor[&BREAD];
    near(ask, landed * 1.02);
    let posted_ask = w.market.deal_asks[&(Actor::Firm(FOREIGN_TRADER_ID), BREAD)];
    assert!(posted_ask < 0.65, "posted foreign ask ({posted_ask}) stays near landed parity, not inflated local price (2.0)");
}

#[test]
fn record_port_handling_scarcity_bid_and_push_price_up_on_shortage() {
    let mut w = world(1.0, 0.5).with_merchant(1000.0);
    // Remove all port_handling offers to create a pure shortage.
    w.offers.retain(|o| o.good != PORT_HANDLING);
    // A dock exists to answer the shortage.
    w.market.external.as_mut().unwrap().total.handling_units = 10.0;
    let mut sales = HashMap::new();
    let mut book = ShopBook::default();
    run_trade_phase(
        &mut w.market,
        &w.factuals,
        &mut w.pops,
        &mut w.firms,
        &mut w.offers,
        Some(&mut w.nation),
        &HashSet::new(),
        &mut sales,
        &mut book,
    );
    let (bid_sum, count) = book.deal.stand_in.get(&PORT_HANDLING).copied().expect("scarcity stand_in recorded");
    assert_eq!(count, 1);
    let price = w.market.price(PORT_HANDLING);
    assert!(bid_sum > price, "scarcity bid ({bid_sum}) exceeds current handling price");
    let step = w.factuals.config.deal.step.max(0.01);
    assert!(bid_sum <= price * (1.0 + step) + 1e-9, "one gentle step only: {bid_sum} vs {price}");
    let merch_out = book.deal.outcomes.get(&(Actor::Firm(MERCHANT), PORT_HANDLING)).expect("merchant outcome recorded");
    assert!(merch_out.raise && merch_out.no_seller && merch_out.wanted > 0.0);
}

#[test]
fn leave_port_handling_alone_in_a_shortage_with_no_dock() {
    let mut w = world(1.0, 0.5).with_merchant(1000.0);
    w.offers.retain(|o| o.good != PORT_HANDLING);
    let mut sales = HashMap::new();
    let mut book = ShopBook::default();
    run_trade_phase(
        &mut w.market,
        &w.factuals,
        &mut w.pops,
        &mut w.firms,
        &mut w.offers,
        Some(&mut w.nation),
        &HashSet::new(),
        &mut sales,
        &mut book,
    );
    assert!(book.deal.stand_in.get(&PORT_HANDLING).is_none(), "no dock, no scarcity bid");
}

#[test]
fn climb_port_handling_smoothly_but_never_past_half_the_trade_margin() {
    let step = 0.05;
    let margin_per_h = 0.5;
    let cap = margin_per_h * 0.5;
    let mut price = 0.05;
    let mut path = vec![price];
    for _ in 0..60 {
        // At the cap there is no bid and the price holds.
        let bid = port_handling_bid(price, step, true, &[(max_affordable_handling(margin_per_h * 20.0, 20.0), 100.0)], Some(cap), 0.0)
            .unwrap_or((price, true));
        assert!(bid.1, "an upward bid is a raise");
        assert!(bid.0 <= cap + 1e-12, "bid {} never exceeds margin_per_h * 0.5 = {cap}", bid.0);
        // Stand-in alone moves the price on a day nothing sold.
        price = bid.0;
        path.push(price);
    }
    assert!(path.windows(2).all(|w| w[1] >= w[0] - 1e-12), "monotone climb");
    assert!(path.windows(2).all(|w| w[1] <= w[0] * (1.0 + step) + 1e-12), "no jump past one deal step a day");
    assert!(*path.last().unwrap() > 0.05 * 2.0, "it does rise: {path:?}");
    assert!(path.iter().all(|p| *p <= cap + 1e-12), "never past the cap: {path:?}");
    near(*path.last().unwrap(), cap);
    // At the cap it stops rising.
    assert!(port_handling_bid(cap, step, true, &[(cap, 100.0)], Some(cap), 0.0).is_none(), "settled at the cap");
}

#[test]
fn stop_port_handling_rising_without_a_dock_and_settle_back_down_when_unaffordable() {
    let step = 0.05;
    // No dock: nothing to answer a shortage, so no climb.
    assert!(port_handling_bid(0.05, step, false, &[(0.25, 100.0)], Some(0.25), 0.0).is_none());
    // A price far above anything a trade can pay steps down day by day, dock or not.
    for has_dock in [true, false] {
        let mut price = 15.0;
        for _ in 0..40 {
            let (bid, raise) = port_handling_bid(price, step, has_dock, &[], Some(0.25), 0.0).expect("steps down");
            assert!(!raise);
            assert!(bid < price && bid >= price * (1.0 - step) - 1e-12 && bid >= MIN_PRICE);
            price = bid;
        }
        // And it holds once it is back within what trade can pay.
        let mut price = 0.3;
        while let Some((bid, _)) = port_handling_bid(price, step, has_dock, &[], Some(0.25), 0.0) {
            price = bid;
        }
        assert!(price <= 0.25 + 1e-12 && price > 0.25 * (1.0 - step) - 1e-12, "settles at the trade's limit: {price}");
    }
    // A day handling did sell never steps down.
    assert!(port_handling_bid(15.0, step, true, &[], Some(0.25), 5.0).is_none());
    // Nothing profitable at all: no signal.
    assert!(port_handling_bid(15.0, step, true, &[], None, 0.0).is_none());
    // The floor holds.
    let (bid, _) = port_handling_bid(MIN_PRICE, step, true, &[], Some(MIN_PRICE / 2.0), 0.0).unwrap();
    assert!(bid >= MIN_PRICE);
}

#[test]
fn protect_local_merchant_idle_days_during_port_dry_spell() {
    let mut w = world(1.0, 0.5).with_merchant(1000.0);
    let ext = w.market.external.as_mut().unwrap();
    ext.merchant_idle_days = 2;
    ext.total.handling_units = 10.0;
    // Zero port_handling available despite a profitable import opportunity.
    w.offers.retain(|o| o.good != PORT_HANDLING);
    for _ in 0..5 {
        let mut sales = HashMap::new();
        let mut book = ShopBook::default();
        run_trade_phase(
            &mut w.market,
            &w.factuals,
            &mut w.pops,
            &mut w.firms,
            &mut w.offers,
            Some(&mut w.nation),
            &HashSet::new(),
            &mut sales,
            &mut book,
        );
    }
    assert!(!w.merchant().is_dead(), "merchant survives port dry spell while opportunities exist");
    assert_eq!(w.merchant().border_merchant().unwrap().idle_days, 0);
}

#[test]
fn track_rolling_trade_imbalance_from_border_coin_flows() {
    let mut ext = ExternalMarket::new();
    near(ext.trade_imbalance, 0.0);
    for _ in 0..20 {
        ext.update_trade_imbalance(10.0, 90.0);
    }
    assert!(ext.trade_imbalance > 0.75, "heavy import drain yields positive imbalance: {}", ext.trade_imbalance);
    for _ in 0..60 {
        ext.update_trade_imbalance(90.0, 10.0);
    }
    assert!(ext.trade_imbalance < -0.70, "heavy export inflow flips imbalance negative: {}", ext.trade_imbalance);
}

fn potential_market() -> ExternalMarket {
    let mut ext = ExternalMarket::new();
    ext.goods.insert(BREAD, ExternalGood::new(1.0, 0.1, ext.default_capacity));
    ext
}

fn import_op(ext: &ExternalMarket, local_price: f64, units: f64) -> Opportunity {
    let band = ext.band(BREAD, 0.0, 0.0, 0.0, 1.0).expect("band");
    Opportunity { good: BREAD, direction: TradeDirection::Import, gap: local_price / band.import_cost - 1.0, local_price, band, units }
}

#[test]
fn report_no_trade_potential_without_a_profitable_opportunity() {
    let mut ext = potential_market();
    assert_eq!(ext.trade_potential(1.0), 0.0, "no opportunities");
    // The import costs 1.1 landed; a local price of 1.05 is no opportunity at all.
    let op = import_op(&ext, 1.05, 10.0);
    ext.opportunities.push(op);
    assert_eq!(ext.trade_potential(1.0), 0.0, "an unprofitable one adds nothing");
    ext.opportunities.clear();
    ext.opportunities.push(import_op(&ext, 2.0, 0.0));
    assert_eq!(ext.trade_potential(1.0), 0.0, "no tradeable units");
}

#[test]
fn raise_trade_potential_with_the_margin_of_an_opportunity() {
    let mut last = 0.0;
    for local in [1.2, 1.4, 1.8, 2.5] {
        let mut ext = potential_market();
        let op = import_op(&ext, local, 10.0);
        ext.opportunities.push(op);
        let potential = ext.trade_potential(1.0);
        assert!(potential > last, "local {local}: {potential} should beat {last}");
        last = potential;
    }
    // Exactly the margin ratio: (1.5 - cost) / cost on a single import.
    let mut ext = potential_market();
    let op = import_op(&ext, 1.5, 4.0);
    let cost = op.unit_cost(ext.crew_per_handling, 1.0);
    ext.opportunities.push(op);
    assert!((ext.trade_potential(1.0) - (1.5 - cost) / cost).abs() < 1e-12);
}

#[test]
fn weight_trade_potential_by_units_and_charge_crew_time_against_it() {
    let mut ext = potential_market();
    let rich = import_op(&ext, 2.0, 1.0);
    let thin = import_op(&ext, 1.3, 9.0);
    ext.opportunities.push(rich);
    let rich_only = ext.trade_potential(1.0);
    ext.opportunities.push(thin);
    let mixed = ext.trade_potential(1.0);
    assert!(mixed < rich_only, "a deep, thin trade pulls the average down");
    assert!(ext.trade_potential(5.0) < mixed, "dearer local crew time cuts the return");
    // An export counts the same way: outside price less transport over the local price.
    let mut exp = potential_market();
    let band = exp.band(BREAD, 0.0, 0.0, 0.0, 1.0).expect("band");
    exp.opportunities.push(Opportunity {
        good: BREAD,
        direction: TradeDirection::Export,
        gap: band.export_net / 0.5 - 1.0,
        local_price: 0.5,
        band,
        units: 5.0,
    });
    assert!(exp.trade_potential(1.0) > 0.5, "buying at 0.5 to sell for 0.9 is a rich export");
}

#[test]
fn found_a_border_merchant_only_when_trade_pays_and_a_first_batch_is_fundable() {
    use crate::game::econ_module::{BorderMerchant, MAX_MERCHANTS};
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    assert!(BorderMerchant::founding_terms(&market).is_none(), "no external market");
    let mut ext = potential_market();
    ext.merchant_capital_days = 7.0;
    market.external = Some(ext.clone());
    assert!(BorderMerchant::founding_terms(&market).is_none(), "no opportunity");
    // An unprofitable import adds no potential.
    let op = import_op(&ext, 1.05, 10.0);
    ext.opportunities.push(op);
    market.external = Some(ext.clone());
    assert!(BorderMerchant::founding_terms(&market).is_none(), "no profit");
    ext.opportunities.clear();
    let rich = import_op(&ext, 2.0, 10.0);
    ext.opportunities.push(rich);
    ext.opportunities.push(import_op(&ext, 1.5, 4.0));
    market.external = Some(ext.clone());
    let terms = BorderMerchant::founding_terms(&market).expect("trade pays");
    let (profit, spend) = ext.trade_terms(market.time_price);
    assert_eq!((terms.profit, terms.spend), (profit, spend), "the profit and spend of every opportunity");
    assert_eq!(terms.opportunities, 2);
    assert_eq!(terms.batch, ext.first_batch_cost(market.time_price));
    assert!((terms.score() - ext.trade_potential(market.time_price)).abs() < 1e-12, "its return on cost is the trade potential");
    let select = terms.select_terms();
    assert_eq!((select.salability, select.gap_runs, select.pressure), (0.5, 0.0, 1.0));
    assert_eq!(BorderMerchant::founding_capital_days(&market), 7.0);
    assert_eq!(BorderMerchant::founding_cap(terms.opportunities), 2.min(MAX_MERCHANTS));
}

#[test]
fn relisting_a_border_merchants_unsold_imports_keeps_one_offer_per_good() {
    // The merchant already lists the bread it imported yesterday. Listing it
    // again must not add a second offer: a sale lowers only the first offer
    // of a seller and good, so a second one would let buyers take more than
    // the merchant holds.
    let mut w = world(0.3, 0.5).with_merchant(0.0);
    let merchant = w.firms.iter_mut().find(|f| f.id == MERCHANT).expect("merchant");
    merchant.property.insert(BREAD, FirmPRow::new().with_quantity(30.0));
    w.offers.push(SellOffer { seller: Actor::Firm(MERCHANT), good: BREAD, amount: 30.0 });
    w.trade();
    let listed: Vec<f64> = w
        .offers
        .iter()
        .filter(|o| o.seller == Actor::Firm(MERCHANT) && o.good == BREAD)
        .map(|o| o.amount)
        .collect();
    assert_eq!(listed.len(), 1, "one offer per seller and good, got {listed:?}");
    let held = w.firms.iter().find(|f| f.id == MERCHANT).unwrap().holding(BREAD);
    assert!(listed[0] <= held + 1e-9, "offer {} above the {held} held", listed[0]);
}
