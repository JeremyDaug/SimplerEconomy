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
    // The host keeps another business, so only its checking bank module is dropped.
    host.add_production_line(crate::game::econ_module::ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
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

/// # Target Test World
///
/// Returns a market and the default world data with its technologies.
fn target_world() -> (Market, Factuals) {
    let m = market();
    let f = Factuals::load_from_path(std::path::Path::new("data/world")).expect("load world");
    (m, f)
}

#[test]
fn checking_target_deposits_and_withdraws_with_hysteresis() {
    let (m, factuals) = target_world();
    let mut pops = vec![Pop::new(1)];
    pops[0].receive_payment(COIN, 1000.0);
    let mut firm = Firm::new(20, "Customer".into());
    firm.receive_good(COIN, 2000.0);
    let mut firms = vec![checking_firm(10, 500.0), firm];
    let before = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    assert!((super::checking_phase::actor_checking_target(&m, &factuals, None) - 0.10).abs() < 1e-9);

    super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    // The daily fee is charged after rebalancing.
    let fee = firms[0].checking_bank().unwrap().get_account_fee();
    assert!((pops[0].checking_balance() - 100.0 * (1.0 - fee)).abs() < 1e-6);
    let firm_balance = firms[0].checking_bank().unwrap().balance_of(Actor::Firm(20));
    assert!(firm_balance > 0.0 && firm_balance <= 200.0);

    // A small cash inflow leaves the actor inside the hysteresis band.
    pops[0].receive_payment(COIN, 100.0);
    let held = pops[0].checking_balance();
    super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    assert!((pops[0].checking_balance() - held * (1.0 - fee)).abs() < 1e-6);

    // A large cash inflow drops the share below the band, so the pop deposits to target.
    pops[0].receive_payment(COIN, 900.0);
    super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    let liquid = pops[0].holding(COIN) + firms[0].checking_bank().unwrap().balance_of(Actor::Pop(1));
    let share = firms[0].checking_bank().unwrap().balance_of(Actor::Pop(1)) / liquid;
    assert!((share - 0.10).abs() < 0.001, "share {share}");

    // Losing cash raises the checking share above the band, so the pop withdraws to target.
    let cash = pops[0].holding(COIN);
    let taken = pops[0].pay_up_to(COIN, cash);
    firms[1].receive_good(COIN, taken);
    super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    let liquid = pops[0].holding(COIN) + firms[0].checking_bank().unwrap().balance_of(Actor::Pop(1));
    let share = firms[0].checking_bank().unwrap().balance_of(Actor::Pop(1)) / liquid;
    assert!((share - 0.10).abs() < 0.001, "share {share}");

    let after = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    assert!((after - before - 1000.0).abs() < 1e-6);
}

#[test]
fn checking_target_rises_with_society_finance_tech_up_to_cap() {
    let (mut m, mut factuals) = target_world();
    let firm = Firm::new(20, "Customer".into());
    m.tech.unlocked.insert(19);
    assert!((super::checking_phase::actor_checking_target(&m, &factuals, None) - 0.10).abs() < 1e-9);
    m.tech.unlocked.insert(148);
    assert!((super::checking_phase::actor_checking_target(&m, &factuals, None) - 0.15).abs() < 1e-9);
    for id in [145, 146, 147] {
        m.tech.unlocked.insert(id);
    }
    assert!((super::checking_phase::actor_checking_target(&m, &factuals, Some(&firm)) - 0.30).abs() < 1e-9);
    factuals.config.finance.checking_target_per_tech = 0.20;
    assert!((super::checking_phase::actor_checking_target(&m, &factuals, None) - 0.50).abs() < 1e-9);
}

#[test]
fn checking_manual_player_is_not_rebalanced() {
    let (mut m, factuals) = target_world();
    m.player_banking.pop = Some(1);
    m.player_banking.manual = true;
    let mut pops = vec![Pop::new(1)];
    pops[0].receive_payment(COIN, 1000.0);
    let mut firms = vec![checking_firm(10, 500.0)];
    super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    assert_eq!(firms[0].checking_bank().unwrap().balance_of(Actor::Pop(1)), 0.0);
}

#[test]
fn checking_banks_apply_their_own_fee_and_deposit_rate() {
    let mut a = CheckingBank::new();
    let mut b = CheckingBank::new();
    assert_eq!(a.get_deposit_rate(), 0.0);
    assert!(a.get_account_fee() > 0.0);
    a.credit_deposit(Actor::Pop(1), 100.0);
    b.credit_deposit(Actor::Pop(1), 100.0);
    b.account_fee = 0.01;
    b.deposit_rate = 0.02;
    a.apply_account_terms(200.0);
    b.apply_account_terms(200.0);
    assert!((a.balance_of(Actor::Pop(1)) - 100.0 * (1.0 - a.get_account_fee())).abs() < 1e-9);
    assert!((b.balance_of(Actor::Pop(1)) - 99.0 * 1.02).abs() < 1e-9);

    // Interest is not paid when the bank lacks free coin.
    let held = b.balance_of(Actor::Pop(1));
    b.account_fee = 0.0;
    b.apply_account_terms(held);
    assert!((b.balance_of(Actor::Pop(1)) - held).abs() < 1e-9);
}

/// # Reserve Shortfall Test World
///
/// Builds one checking bank with two depositors at their checking target and
/// [shortfall] less coin than their deposits. The missing coin is held by a
/// third pop. Returns the market, factuals, pops and firms.
fn reserve_shortfall_world(shortfall: f64) -> (Market, Factuals, Vec<Pop>, Vec<Firm>) {
    let (m, factuals) = target_world();
    let mut pops = vec![Pop::new(1), Pop::new(2), Pop::new(3)];
    let mut bank = checking_firm(10, 2000.0 - shortfall);
    {
        let cb = bank.checking_bank_mut().unwrap();
        cb.account_fee = 0.0;
        cb.credit_deposit(Actor::Pop(1), 1000.0);
        cb.credit_deposit(Actor::Pop(2), 1000.0);
    }
    pops[0].receive_payment(COIN, 9000.0);
    pops[1].receive_payment(COIN, 9000.0);
    pops[2].receive_payment(COIN, shortfall);
    let mut firms = vec![bank];
    super::checking_phase::refresh_checking_caches(&mut pops, &mut firms);
    (m, factuals, pops, firms)
}

#[test]
fn small_checking_reserve_shortfall_does_not_empty_deposits() {
    let (m, factuals, mut pops, mut firms) = reserve_shortfall_world(1.25);
    let before = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    let cb = firms[0].checking_bank().unwrap();
    for id in [1, 2] {
        assert!(cb.balance_of(Actor::Pop(id)) >= 1000.0 - 1e-6, "depositor {id}: {:?}", cb.get_deposits());
    }
    assert!(cb.total_deposits() >= 2000.0 - 1e-6);
    assert_eq!(cb.lendable_cash(firms[0].holding(COIN)), 0.0);
    assert!((total_coin(&pops, &firms, &HashMap::default(), &HashMap::default()) - before).abs() < 1e-6);
}

#[test]
fn large_checking_reserve_shortfall_still_withdraws_deposits() {
    let (m, factuals, mut pops, mut firms) = reserve_shortfall_world(100.0);
    let before = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    let cb = firms[0].checking_bank().unwrap();
    let tolerance = factuals.get_finance_config().checking_trouble_shortfall_ratio;
    assert!(!cb.is_reserve_short(2000.0 - 2000.0 * tolerance, tolerance));
    assert!(cb.is_reserve_short(1900.0, tolerance));
    super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    assert!(firms[0].checking_bank().unwrap().total_deposits() <= 100.0 + 1e-6);
    assert!((total_coin(&pops, &firms, &HashMap::default(), &HashMap::default()) - before).abs() < 1e-6);

    // A zero tolerance restores the strict reserve check.
    let (m, mut strict, mut pops, mut firms) = reserve_shortfall_world(1.25);
    strict.config.finance.checking_trouble_shortfall_ratio = 0.0;
    super::checking_phase::run_checking_phase(&m, &strict, &mut pops, &mut firms);
    assert!(firms[0].checking_bank().unwrap().total_deposits() <= 1.25 + 1e-6);
}

#[test]
fn small_checking_shortfall_does_not_hide_closure_or_overdue_settlement() {
    for case in 0..3 {
        let (m, factuals, mut pops, mut firms) = reserve_shortfall_world(1.25);
        {
            let cb = firms[0].checking_bank_mut().unwrap();
            match case {
                0 => cb.closing = true,
                1 => cb.enabled = false,
                _ => cb.interbank_loans.push(crate::game::econ_module::InterbankObligation {
                    creditor_bank: 99,
                    principal: 10.0,
                    daily_rate: 0.0,
                    days_left: 0,
                    overdue: true,
                }),
            }
        }
        let tolerance = factuals.get_finance_config().checking_trouble_shortfall_ratio;
        assert!(super::checking_phase::is_troubled_checking_bank_with_tolerance(
            firms[0].checking_bank().unwrap(), firms[0].holding(COIN), 0.5, tolerance,
        ));
        if case < 2 {
            let before = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
            super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
            assert!(firms[0].checking_bank().unwrap().total_deposits() <= 1.25 + 1e-6);
            assert!((total_coin(&pops, &firms, &HashMap::default(), &HashMap::default()) - before).abs() < 1e-6);
        }
    }
}
