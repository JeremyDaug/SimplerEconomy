//! Tests for the production line economic module.

use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, FirmPRow, ProductionLine};
use crate::game::market::Market;

use super::*;

const COIN: usize = 1;

fn line(process: usize) -> ProductionLine {
    ProductionLine { process, target: Some(2.0), inputs: vec![9], attempted: 3.0, completed: 1.5 }
}

fn market_with_coin() -> Market {
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    market
}

/// A firm holding 100 coin and the lines of these processes, in order.
fn producer(processes: &[usize]) -> Firm {
    let mut firm = Firm::new(7, "bakers".into());
    firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
    for &process in processes {
        firm.add_production_line(line(process));
    }
    firm
}

/// A border merchant module that has idled past its limit.
fn closed_merchant() -> EconomicModule {
    let mut module = BorderMerchant::new(3);
    module.idle_days = 3;
    EconomicModule::BorderMerchant(module)
}

fn processes(firm: &Firm) -> Vec<usize> {
    firm.production_lines().map(|line| line.process).collect()
}

#[test]
fn be_the_same_type_as_the_firm_production_line() {
    let wrapped: crate::game::firm::ProductionLine = line(4);
    assert!(matches!(EconomicModule::new_production(wrapped), EconomicModule::Production(l) if l.process == 4));
}

#[test]
fn stay_active_and_never_close_through_its_hooks() {
    let mut module = EconomicModule::new_production(line(1));
    assert!(module.is_active() && !module.should_close());
    let EconomicModule::Production(l) = &mut module else { unreachable!("expected production") };
    l.attempted = 0.0;
    l.completed = 0.0;
    l.target = None;
    assert!(module.is_active() && !module.should_close(), "an idle line is the firm's to drop");
    assert!(!module.has_unsettled_obligations());
}

#[test]
fn name_and_summarize_the_line() {
    let module = EconomicModule::new_production(line(4));
    assert_eq!(module.label(), "production line");
    assert_eq!(module.summary(), "process 4, target 2.00, attempted 3.00, completed 1.50, 1 optional inputs");
    let open = EconomicModule::new_production(ProductionLine { target: None, inputs: vec![], ..line(5) });
    assert_eq!(open.summary(), "process 5, target open, attempted 3.00, completed 1.50, 0 optional inputs");
}

#[test]
fn keep_no_profit_books_and_stay_off_the_market_phase() {
    let module = EconomicModule::new_production(line(1));
    assert_eq!(module.daily_net(), 0.0);
    assert!(!module.trades_on_market());
}

#[test]
fn hold_back_no_reserve_so_the_firm_reserve_target_is_not_counted_twice() {
    let market = market_with_coin();
    let factuals = Factuals::new();
    let module = EconomicModule::new_production(line(1));
    assert_eq!(module.reserve_need(100.0, &market, &factuals), 0.0);
    let mut firm = producer(&[1, 2, 3]);
    firm.reserve_target = 40.0;
    assert_eq!(firm.econ_reserve_need(&market, &factuals), 0.0, "lines add nothing to the modules' reserve");
    firm.econ_modules.push(EconomicModule::new_border_merchant(3));
    let merchant_only = {
        let mut only = Firm::new(8, "merchant".into());
        only.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        only.econ_modules.push(EconomicModule::new_border_merchant(3));
        only.econ_reserve_need(&market, &factuals)
    };
    assert_eq!(firm.econ_reserve_need(&market, &factuals), merchant_only, "only the other module reserves");
    assert_eq!(firm.reserve_target, 40.0);
}

#[test]
fn read_lines_in_order_beside_other_modules() {
    let mut firm = Firm::new(7, "mixed".into());
    firm.econ_modules.push(EconomicModule::new_domestic_merchant());
    firm.add_production_line(line(10));
    firm.econ_modules.push(EconomicModule::new_bank());
    firm.add_production_line(line(20));
    firm.add_production_line(line(30));
    assert_eq!(firm.econ_modules.len(), 5);
    assert_eq!(processes(&firm), vec![10, 20, 30]);
    assert_eq!(firm.production_line_count(), 3);
    assert!(firm.has_production_lines() && firm.is_domestic_merchant() && firm.is_bank());
    assert_eq!(firm.first_production_line().map(|l| l.process), Some(10));
    assert_eq!(firm.production_line_at(2).process, 30);
    assert_eq!(firm.get_production_line(3).map(|l| l.process), None);
    firm.production_line_at_mut(1).target = Some(7.0);
    firm.production_lines_mut().for_each(|l| l.attempted += 1.0);
    assert_eq!(firm.production_line_at(1).target, Some(7.0));
    assert_eq!(firm.production_line_at(0).attempted, 4.0);
}

#[test]
fn remove_a_line_by_line_index_and_leave_other_modules_in_place() {
    let mut firm = Firm::new(7, "mixed".into());
    firm.add_production_line(line(10));
    firm.econ_modules.push(EconomicModule::new_domestic_merchant());
    firm.add_production_line(line(20));
    let gone = firm.remove_production_line(0);
    assert_eq!(gone.process, 10);
    assert_eq!(processes(&firm), vec![20]);
    assert_eq!(firm.first_production_line().map(|l| l.process), Some(20));
    assert!(firm.is_domestic_merchant());
    assert_eq!(firm.econ_modules.len(), 2);
}

#[test]
fn replace_every_line_and_keep_the_other_modules() {
    let mut firm = producer(&[1, 2]);
    firm.econ_modules.push(EconomicModule::new_domestic_merchant());
    firm.set_production_lines(vec![line(5), line(6), line(7)]);
    assert_eq!(processes(&firm), vec![5, 6, 7]);
    assert!(firm.is_domestic_merchant());
    firm.set_production_lines(Vec::new());
    assert!(!firm.has_production_lines() && firm.is_domestic_merchant());
}

#[test]
fn keep_a_pure_producer_alive_through_the_review() {
    let mut firm = producer(&[1, 2]);
    firm.review_econ_modules();
    assert!(!firm.is_dead());
    assert_eq!(processes(&firm), vec![1, 2]);
    firm.remove_production_line(0);
    firm.remove_production_line(0);
    firm.review_econ_modules();
    assert!(!firm.is_dead(), "a firm that never carried another module is not wound down here");
}

#[test]
fn drop_a_closed_module_and_run_on_the_line() {
    let mut firm = producer(&[1]);
    firm.econ_modules.push(closed_merchant());
    firm.review_econ_modules();
    assert!(!firm.is_dead(), "the line is an active module");
    assert!(!firm.is_border_merchant(), "the closed merchant is dropped");
    assert_eq!(processes(&firm), vec![1]);
    assert_eq!(firm.econ_modules.len(), 1);
}

#[test]
fn wind_down_when_the_last_line_goes_and_every_other_module_is_closed() {
    let mut firm = producer(&[1, 2]);
    firm.econ_modules.push(closed_merchant());
    firm.remove_production_line(0);
    firm.review_econ_modules();
    assert!(!firm.is_dead(), "one line is still active");
    assert!(!firm.is_border_merchant(), "and the closed merchant is dropped");

    let mut firm = producer(&[1]);
    firm.econ_modules.push(closed_merchant());
    firm.remove_production_line(0);
    firm.review_econ_modules();
    assert!(firm.is_dead(), "no line and no active module");
    assert!(firm.econ_modules.is_empty());
}

#[test]
fn stay_alive_on_an_active_module_after_the_last_line_goes() {
    let mut firm = producer(&[1]);
    firm.econ_modules.push(EconomicModule::new_domestic_merchant());
    firm.remove_production_line(0);
    firm.review_econ_modules();
    assert!(!firm.is_dead());
    assert!(firm.is_domestic_merchant() && !firm.has_production_lines());
}
