//! Tests for the border merchant economic module.

use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, FirmPRow};
use crate::game::market::Market;
use crate::game::trade::{foreign_trader, Merchant, FOREIGN_TRADER_ID};

use super::*;

const COIN: usize = 1;

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} is not {expected}");
}

/// A firm with no line carrying a local border merchant that winds up after
/// `limit` idle days, holding 100 coin.
fn merchant_firm(limit: u32) -> Firm {
    let mut firm = Firm::new(7, "merchants".into());
    firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
    firm.econ_modules.push(EconomicModule::new_border_merchant(limit));
    firm
}

fn set_idle(firm: &mut Firm, days: u32) {
    firm.border_merchant_mut().expect("border merchant").idle_days = days;
}

fn market_with_coin() -> Market {
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    market
}

#[test]
fn be_the_same_type_as_the_trade_merchant() {
    let merchant: Merchant = BorderMerchant::new(5);
    assert_eq!(merchant, BorderMerchant { idle_limit: 5, ..BorderMerchant::default() });
    assert!(!merchant.foreign && merchant.idle_days == 0);
}

#[test]
fn stay_active_until_idle_for_the_whole_limit() {
    let mut module = EconomicModule::new_border_merchant(3);
    assert!(module.is_active() && !module.should_close());
    let EconomicModule::BorderMerchant(m) = &mut module else { unreachable!("expected border merchant") };
    m.idle_days = 2;
    assert!(module.is_active(), "one day short of the limit");
    let EconomicModule::BorderMerchant(m) = &mut module else { unreachable!("expected border merchant") };
    m.idle_days = 3;
    assert!(module.should_close() && !module.is_active(), "idle for the whole limit");
}

#[test]
fn never_close_with_no_limit_or_as_the_foreign_trader() {
    let mut open = BorderMerchant::new(0);
    open.idle_days = 10_000;
    assert!(!open.should_close(), "a limit of 0 means never");
    let mut foreign = BorderMerchant::new_foreign();
    foreign.idle_limit = 3;
    foreign.idle_days = 100;
    assert!(!foreign.should_close(), "the foreign trader never winds up");
    assert!(EconomicModule::BorderMerchant(foreign).is_active());
}

#[test]
fn hold_back_no_reserve() {
    let market = market_with_coin();
    let factuals = Factuals::new();
    let module = EconomicModule::new_border_merchant(3);
    near(module.reserve_need(100.0, &market, &factuals), 0.0);
    near(merchant_firm(3).econ_reserve_need(&market, &factuals), 0.0);
    near(foreign_trader().econ_reserve_need(&market, &factuals), 0.0);
}

#[test]
fn report_no_net_and_a_label_and_a_summary() {
    let mut local = BorderMerchant::new(4);
    local.imported = 12.0;
    local.exported = 3.0;
    local.idle_days = 2;
    let module = EconomicModule::BorderMerchant(local);
    near(module.daily_net(), 0.0);
    assert_eq!(module.label(), "border merchant");
    let summary = module.summary();
    assert!(summary.contains("imported 12") && summary.contains("exported 3") && summary.contains("idle 2d of 4"), "{summary}");
    let foreign = EconomicModule::new_foreign_trader();
    assert_eq!(foreign.label(), "foreign trader");
    assert!(foreign.summary().starts_with("foreign trader"));
}

#[test]
fn take_no_part_in_the_domestic_market_phase() {
    let mut module = EconomicModule::new_border_merchant(3);
    let market = market_with_coin();
    let factuals = Factuals::new();
    assert!(!module.trades_on_market());
    assert!(!module.has_unsettled_obligations());
    module.open_day(&market, &factuals, &|_| 1_000.0);
    assert!(module.sale_plans(&market, &factuals).is_empty());
    assert!(module.buy_orders(100.0, &market, &factuals, &|_| 1_000.0).is_empty());
    assert!(module.storage_orders(100.0, &market, &factuals, &|_| 1_000.0).is_empty());
    module.record_buy(2, 5.0, 5.0);
    module.record_storage(3, 5.0, 5.0);
    module.track_capital(100.0, &market, &factuals);
    near(module.close_day(&|_| (1.0, 1.0), &market, &factuals), 0.0);
    assert_eq!(module.summary(), EconomicModule::new_border_merchant(3).summary(), "no books move");
}

#[test]
fn find_the_module_on_the_firm() {
    let mut firm = merchant_firm(3);
    assert!(firm.is_border_merchant() && firm.is_local_border_merchant());
    assert!(!firm.is_foreign_trader() && !firm.is_domestic_merchant() && !firm.is_bank());
    firm.border_merchant_mut().expect("module").imported = 9.0;
    near(firm.border_merchant().expect("module").imported, 9.0);
    let plain = Firm::new(8, "plain".into());
    assert!(!plain.is_border_merchant() && plain.border_merchant().is_none());
    let foreign = foreign_trader();
    assert_eq!(foreign.id, FOREIGN_TRADER_ID);
    assert!(foreign.is_foreign_trader() && foreign.is_border_merchant() && !foreign.is_local_border_merchant());
    assert_eq!(foreign.econ_modules.len(), 1, "the foreign trader's mark lives in its modules");
}

#[test]
fn wind_the_firm_down_when_the_border_merchant_closes() {
    let mut firm = merchant_firm(3);
    set_idle(&mut firm, 2);
    firm.review_econ_modules();
    assert!(!firm.is_dead() && firm.is_border_merchant(), "still inside its limit");
    set_idle(&mut firm, 3);
    firm.review_econ_modules();
    assert!(firm.is_dead(), "no line and no module left");
    assert!(firm.econ_modules.is_empty(), "the closed module is dropped");
}

#[test]
fn keep_a_firm_with_a_line_running_when_the_border_merchant_closes() {
    let mut firm = merchant_firm(3);
    firm.production_line.push(crate::game::firm::ProductionLine { process: 1, target: None, inputs: vec![], attempted: 0.0, completed: 0.0 });
    set_idle(&mut firm, 3);
    firm.review_econ_modules();
    assert!(!firm.is_dead(), "the line keeps it alive");
    assert!(!firm.is_border_merchant(), "but the closed module is dropped");
}

#[test]
fn keep_the_firm_alive_while_another_module_is_active() {
    let mut firm = merchant_firm(3);
    firm.econ_modules.push(EconomicModule::new_domestic_merchant());
    set_idle(&mut firm, 3);
    firm.review_econ_modules();
    assert!(!firm.is_dead());
    assert!(firm.is_domestic_merchant() && !firm.is_border_merchant());
}

#[test]
fn offer_no_founding_without_trade_or_a_principal() {
    assert!(BorderMerchant::founding_terms(&Market::new(1)).is_none(), "no currency");
    assert!(BorderMerchant::founding_terms(&market_with_coin()).is_none(), "no external market");
    near(BorderMerchant::founding_capital_days(&market_with_coin()), 0.0);
}

#[test]
fn cap_live_merchants_by_opportunities_and_the_global_cap() {
    assert_eq!(BorderMerchant::founding_cap(0), 0);
    assert_eq!(BorderMerchant::founding_cap(2), 2);
    assert_eq!(BorderMerchant::founding_cap(MAX_MERCHANTS + 10), MAX_MERCHANTS);
}
