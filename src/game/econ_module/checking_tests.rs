//! Unit tests for the checking bank module, settlement, payments, and closure.

use crate::game::actor::Actor;
use crate::game::econ_module::{
    run_bank_closure, settle_checking_net_positions, try_add_module, CheckingBank, EconomicModule,
    Loan, CHECKING_BANK_FEATURE,
};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::institution::Institution;
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::player_banking::{
    player_checking_borrow, player_checking_deposit, player_checking_repay,
    player_checking_withdraw, PlayerBankActor,
};
use crate::game::pop::Pop;
use crate::game::util::HashMap;

const COIN: usize = 1;

fn market() -> Market {
    let mut m = Market::new(1);
    m.currencies.push(COIN);
    m
}

fn checking_firm(id: usize, cash: f64) -> Firm {
    let mut f = Firm::new(id, format!("Checking {id}"));
    f.receive_good(COIN, cash);
    assert!(try_add_module(&mut f, EconomicModule::new_checking_bank()));
    f
}

fn total_coin(
    pops: &[Pop],
    firms: &[Firm],
    institutions: &HashMap<usize, Institution>,
    nations: &HashMap<usize, Nation>,
) -> f64 {
    let mut t = 0.0;
    for p in pops {
        t += p.holding(COIN);
    }
    for f in firms {
        t += f.holding(COIN);
    }
    for i in institutions.values() {
        t += i.holding(COIN);
    }
    for n in nations.values() {
        t += n.property.get(&COIN).copied().unwrap_or(0.0);
    }
    t
}

#[test]
fn firm_allows_one_checking_and_one_savings_never_two_checking() {
    let mut firm = Firm::new(1, "Dual Bank".into());
    assert!(try_add_module(&mut firm, EconomicModule::new_bank()));
    assert!(try_add_module(&mut firm, EconomicModule::new_checking_bank()));
    assert!(!try_add_module(&mut firm, EconomicModule::new_checking_bank()));
    assert!(!try_add_module(&mut firm, EconomicModule::new_bank()));
}

#[test]
fn fiduciary_toggle_stays_off_and_lending_uses_only_free_coin() {
    let mut cb = CheckingBank::new();
    assert!(!cb.fiduciary_enabled);
    assert!(!cb.set_fiduciary_enabled(true));
    assert!(!cb.fiduciary_enabled);
    assert_eq!(cb.fiduciary_outstanding, 0.0);
    cb.credit_deposit(Actor::Pop(1), 80.0);
    assert!((cb.required_reserves() - 80.0).abs() < 1e-9);
    assert!((cb.lendable_cash(100.0) - 20.0).abs() < 1e-9);
    assert_eq!(cb.lendable_cash(80.0), 0.0);
}

#[test]
fn daily_net_settlement_moves_only_net_coin_and_rolls_shortfall_into_interbank_loan() {
    let mut firms = vec![checking_firm(10, 100.0), checking_firm(20, 100.0)];
    firms[0].checking_bank_mut().unwrap().net_due.insert(20, 60.0);
    firms[1].checking_bank_mut().unwrap().net_due.insert(10, 20.0);
    let before = total_coin(&[], &firms, &HashMap::default(), &HashMap::default());
    settle_checking_net_positions(COIN, &mut firms);
    let after = total_coin(&[], &firms, &HashMap::default(), &HashMap::default());
    assert!((before - after).abs() < 1e-9);
    assert!((firms[0].holding(COIN) - 60.0).abs() < 1e-9);
    assert!((firms[1].holding(COIN) - 140.0).abs() < 1e-9);
    assert!(firms[0].checking_bank().unwrap().net_due.is_empty());
    assert!(firms[1].checking_bank().unwrap().net_due.is_empty());

    // Now test shortfall rolling into a 7-day interbank loan when debtor has less cash than net due.
    let mut firms2 = vec![checking_firm(10, 10.0), checking_firm(20, 200.0)];
    firms2[0].checking_bank_mut().unwrap().loans.push(Loan::new(Actor::Pop(1), 50.0, 0.001, 30));
    firms2[0].checking_bank_mut().unwrap().net_due.insert(20, 25.0);
    let before2 = total_coin(&[], &firms2, &HashMap::default(), &HashMap::default());
    settle_checking_net_positions(COIN, &mut firms2);
    let after2 = total_coin(&[], &firms2, &HashMap::default(), &HashMap::default());
    assert!((before2 - after2).abs() < 1e-9);
    assert!((firms2[0].holding(COIN) - 0.0).abs() < 1e-9);
    assert!((firms2[1].holding(COIN) - 210.0).abs() < 1e-9);
    let obs = &firms2[0].checking_bank().unwrap().interbank_loans;
    assert_eq!(obs.len(), 1);
    assert!((obs[0].principal - 15.0).abs() < 1e-9);
    assert_eq!(obs[0].days_left, 7);
    assert!(!obs[0].overdue);
}

#[test]
fn dropping_live_checking_bank_settles_books_and_conserves_coin() {
    let m = market();
    let factuals = Factuals::new();
    let mut pops = HashMap::default();
    pops.insert(1, Pop::new(1));
    let mut firms = HashMap::default();
    let mut host = checking_firm(10, 100.0);
    host.checking_bank_mut().unwrap().credit_deposit(Actor::Pop(1), 40.0);
    host.checking_bank_mut().unwrap().drop_requested = true;
    firms.insert(10, host);
    let mut institutions = HashMap::default();
    let mut nations = HashMap::default();
    let before: f64 = pops.values().map(|p| p.holding(COIN)).sum::<f64>()
        + firms.values().map(|f| f.holding(COIN)).sum::<f64>();
    run_bank_closure(&m, 1, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
    let after: f64 = pops.values().map(|p| p.holding(COIN)).sum::<f64>()
        + firms.values().map(|f| f.holding(COIN)).sum::<f64>();
    assert!((before - after).abs() < 1e-9);
    assert!((pops[&1].holding(COIN) - 40.0).abs() < 1e-9);
    assert!(firms[&10].checking_bank().is_none(), "dropped checking bank removed after settlement");
}

#[test]
fn group_checking_bank_receives_closing_member_books_at_par() {
    let mut m = market();
    let factuals = Factuals::new();
    let mut pops = HashMap::default();
    pops.insert(1, Pop::new(1));
    let mut firms = HashMap::default();
    let mut parent = checking_firm(10, 150.0);
    let mut child = checking_firm(20, 80.0);
    child.checking_bank_mut().unwrap().credit_deposit(Actor::Pop(1), 50.0);
    child.checking_bank_mut().unwrap().drop_requested = true;
    parent.receive_good(crate::game::share::share_id(20), 1.0);
    firms.insert(10, parent);
    firms.insert(20, child);
    m.ownership_graph = crate::game::ownership_graph::OwnershipGraph::build_from_maps(&m, &pops, &firms);
    let mut institutions = HashMap::default();
    let mut nations = HashMap::default();
    let before: f64 = firms.values().map(|f| f.holding(COIN)).sum();
    run_bank_closure(&m, 1, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
    let after: f64 = firms.values().map(|f| f.holding(COIN)).sum();
    assert!((before - after).abs() < 1e-9);
    assert!(firms[&20].checking_bank().is_none());
    assert!((firms[&10].checking_bank().unwrap().balance_of(Actor::Pop(1)) - 50.0).abs() < 1e-9);
}

#[test]
fn player_checking_actions_conserve_coin() {
    let mut pops = vec![Pop::new(1)];
    pops[0].receive_payment(COIN, 100.0);
    let mut firms = vec![checking_firm(10, 200.0)];
    let before = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    let dep = player_checking_deposit(PlayerBankActor::Pop, 10, 0.5, COIN, &mut pops, &mut firms, Some(1), None);
    assert!((dep - 50.0).abs() < 1e-9);
    assert!((pops[0].checking_balance() - 50.0).abs() < 1e-9);
    let wd = player_checking_withdraw(PlayerBankActor::Pop, 10, 0.5, COIN, &mut pops, &mut firms, Some(1), None);
    assert!((wd - 25.0).abs() < 1e-9);
    let br = player_checking_borrow(PlayerBankActor::Pop, 10, 0.1, COIN, &mut pops, &mut firms, Some(1), None);
    assert!(br > 0.0);
    let rp = player_checking_repay(PlayerBankActor::Pop, 10, 1.0, COIN, &mut pops, &mut firms, Some(1), None);
    assert!((rp - br).abs() < 1e-9);
    let after = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    assert!((before - after).abs() < 1e-9);
}

#[test]
fn checking_bank_feature_is_unlocked_on_root_tech_for_testing() {
    let factuals = Factuals::load_from_path(std::path::Path::new("data/world")).expect("load world");
    let m = Market::new(1);
    assert!(factuals.tech_tree.is_feature_open(CHECKING_BANK_FEATURE, &[&m.tech]));
    assert!(factuals.tech_tree.techs.contains_key(&148));
}
