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
fn fiduciary_toggle_switches_on_and_off_and_non_fiduciary_uses_only_free_coin() {
    let mut cb = CheckingBank::new();
    assert!(!cb.fiduciary_enabled);
    assert_eq!(cb.fiduciary_outstanding, 0.0);
    cb.credit_deposit(Actor::Pop(1), 80.0);
    // With fiduciary off, deposits are 100% backed and only free coin is lendable.
    assert!((cb.required_reserves() - 80.0).abs() < 1e-9);
    assert!((cb.lendable_cash(100.0) - 20.0).abs() < 1e-9);
    assert_eq!(cb.lendable_cash(80.0), 0.0);

    // Turning fiduciary on enables fractional reserve floor and keeps target >= floor.
    assert!(cb.set_fiduciary_enabled(true));
    assert!(cb.fiduciary_enabled);
    assert!(cb.get_target_reserve_ratio() >= cb.get_reserve_floor());
    assert!((cb.required_reserves() - 80.0 * cb.get_reserve_floor()).abs() < 1e-9);

    // Existing fiduciary_outstanding is preserved when toggling off.
    cb.fiduciary_outstanding = 25.0;
    assert!(cb.set_fiduciary_enabled(false));
    assert!(!cb.fiduciary_enabled);
    assert!((cb.get_fiduciary_outstanding() - 25.0).abs() < 1e-9);

    // Closing bank rejects toggle changes.
    cb.closing = true;
    assert!(!cb.set_fiduciary_enabled(true));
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

#[test]
fn fiduciary_creation_and_repayment_balance_coin_ledger_and_separate_base_coin() {
    let m = market();
    let factuals = Factuals::new();
    let mut pops: Vec<Pop> = Vec::new();

    let mut bank_firm = checking_firm(10, 200.0);
    {
        let cb = bank_firm.checking_bank_mut().unwrap();
        assert!(cb.set_fiduciary_enabled(true));
        cb.reserve_floor = 0.40;
        cb.target_reserve_ratio = 0.50;
        cb.auto_reserve_target = false;
    }
    // Borrower firm that needs working capital.
    let mut borrower = Firm::new(20, "Borrower".into());
    borrower.reserve_target = 100.0;
    borrower.receive_good(COIN, 5.0);
    let mut firms = vec![bank_firm, borrower];

    let opening = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    let flows1 = super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    let closing1 = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());

    assert!(flows1.created > 0.0, "fiduciary checking bank should create ordinary coin for loan");
    let created = flows1.created;
    assert!((closing1 - opening - created).abs() < 1e-9);
    let cb = firms[0].checking_bank().unwrap();
    assert!((cb.get_fiduciary_outstanding() - created).abs() < 1e-9);
    assert!((cb.total_loans() - created).abs() < 1e-9);

    // Ledger conservation check separates base coin from fiduciary credit.
    let mut day1 = crate::game::ledger::CoinFlows { opening, closing: closing1, ..Default::default() };
    flows1.apply_to(&mut day1);
    assert!(day1.balances(), "day 1 ledger must balance, imbalance={}", day1.imbalance());
    assert_eq!(day1.base_sources(), 0.0);
    assert_eq!(day1.base_sinks(), 0.0);
    assert!((day1.net_fiduciary_flow() - created).abs() < 1e-9);

    // Give borrower plenty of cash to repay on day 2; principal repayment must destroy coin and lower fiduciary_outstanding.
    firms[1].receive_good(COIN, 150.0);
    let opening2 = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    let flows2 = super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    let closing2 = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());

    assert!(flows2.retired_by_repayment > 0.0, "principal repayment must destroy coin");
    let mut day2 = crate::game::ledger::CoinFlows { opening: opening2, closing: closing2, ..Default::default() };
    flows2.apply_to(&mut day2);
    assert!(day2.balances(), "day 2 ledger must balance, imbalance={}", day2.imbalance());
    let cb_after = firms[0].checking_bank().unwrap();
    assert!(cb_after.get_fiduciary_outstanding() < created);
}

#[test]
fn fiduciary_outstanding_is_never_written_off_on_default_or_closure() {
    let m = market();
    let factuals = Factuals::new();
    let mut pops_slice: Vec<Pop> = Vec::new();

    // 1. Default: loan is written off after LOAN_DEFAULT_DAYS, but fiduciary_outstanding stays intact.
    let mut bank_firm = checking_firm(10, 45.0);
    {
        let cb = bank_firm.checking_bank_mut().unwrap();
        assert!(cb.set_fiduciary_enabled(true));
        cb.auto_reserve_target = false;
        cb.fiduciary_outstanding = 40.0;
        let mut loan = crate::game::econ_module::Loan::new(Actor::Firm(20), 40.0, 0.001, 30);
        loan.arrears = crate::game::econ_module::LOAN_DEFAULT_DAYS - 1;
        cb.loans.push(loan);
    }
    let borrower = Firm::new(20, "Borrower".into()); // 0 coin -> cannot pay -> defaults
    let mut firms_slice = vec![bank_firm, borrower];

    // Hold cash tight so voluntary retirement doesn't fire on the same tick.
    firms_slice[0].checking_bank_mut().unwrap().target_reserve_ratio = 1.0;
    let flows = super::checking_phase::run_checking_phase(&m, &factuals, &mut pops_slice, &mut firms_slice);
    assert_eq!(flows.retired_by_repayment, 0.0);
    let cb = firms_slice[0].checking_bank().unwrap();
    assert!(cb.loans.is_empty(), "defaulted loan should be written off");
    assert!(
        (cb.get_fiduciary_outstanding() - 40.0).abs() < 1e-9,
        "fiduciary_outstanding must never be written off on borrower default"
    );

    // 2. Closure with insufficient bank coin: leftover fiduciary_outstanding is destroyed from other holders.
    let mut pops = HashMap::default();
    let mut firms = HashMap::default();
    let mut institutions = HashMap::default();
    let mut nations = HashMap::default();
    let mut closing_bank = checking_firm(30, 10.0); // only 10 coin, 50 fiduciary_outstanding
    {
        let cb = closing_bank.checking_bank_mut().unwrap();
        assert!(cb.set_fiduciary_enabled(true));
        cb.fiduciary_outstanding = 50.0;
        cb.closing = true;
        cb.enabled = false;
        cb.drop_requested = true;
    }
    closing_bank.dead = true;
    firms.insert(30, closing_bank);
    let mut holder = Firm::new(31, "Holder".into());
    holder.receive_good(COIN, 60.0);
    firms.insert(31, holder);

    let before = firms.values().map(|f| f.holding(COIN)).sum::<f64>();
    let cflows = run_bank_closure(&m, 5, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
    let after = firms.values().map(|f| f.holding(COIN)).sum::<f64>();
    assert!((cflows.destroyed_on_failure - 10.0).abs() < 1e-9);
    assert!((cflows.destroyed_scattered - 40.0).abs() < 1e-9);
    assert!((before - after - 50.0).abs() < 1e-9);
    assert!((firms[&31].holding(COIN) - 20.0).abs() < 1e-9);
    let cb_closed = firms.get(&30).unwrap().checking_bank().unwrap();
    assert_eq!(cb_closed.get_fiduciary_outstanding(), 0.0);
}

#[test]
fn reserve_floor_tech_stages_government_hook_and_target_seeking() {
    let mut factuals = Factuals::new();
    let mut tree = crate::game::techtree::TechTree::default();
    let mut techs = std::collections::BTreeMap::new();
    let mut t100 = crate::game::tech::Technology::new(100, "root", 0.0, &[]);
    t100.start = true;
    t100.features = vec!["gov:fiduciary_media".into(), "law:min_reserve_ratio".into()];
    let mut t149 = crate::game::tech::Technology::new(149, "deposit banking", 2000.0, &["bureaucracy"]);
    t149.features = vec!["bank:reserve25".into()];
    let mut t150 = crate::game::tech::Technology::new(150, "modern credit", 3000.0, &["bureaucracy"]);
    t150.features = vec!["bank:reserve15".into()];
    let mut t153 = crate::game::tech::Technology::new(153, "free credit", 3600.0, &["bureaucracy"]);
    t153.features = vec!["bank:reserve0".into()];
    techs.insert(100, t100);
    techs.insert(149, t149);
    techs.insert(150, t150);
    techs.insert(153, t153);
    tree.insert_techs(techs).unwrap();
    factuals.tech_tree = tree;

    let m = market();
    let mut firm = checking_firm(10, 100.0);
    let cfg = factuals.get_finance_config();

    // Stage 148 (root testing unlock): 40% floor, 12% capital.
    assert!(crate::game::econ_module::is_fiduciary_unlocked(&factuals, &m, &firm));
    assert_eq!(crate::game::econ_module::tech_reserve_floor_and_capital(&factuals, &m, &firm), (0.40, 0.12));

    // Stage 149: 25% floor, 10% capital.
    firm.tech.unlocked.insert(149);
    assert_eq!(crate::game::econ_module::tech_reserve_floor_and_capital(&factuals, &m, &firm), (0.25, 0.10));

    // Stage 150: 15% floor, 8% capital.
    firm.tech.unlocked.insert(150);
    assert_eq!(crate::game::econ_module::tech_reserve_floor_and_capital(&factuals, &m, &firm), (0.15, 0.08));

    // Stage 153: 0% floor, 8% capital; must never divide by zero in lending capacity.
    firm.tech.unlocked.insert(153);
    assert_eq!(crate::game::econ_module::tech_reserve_floor_and_capital(&factuals, &m, &firm), (0.0, 0.08));

    // Government law hook can raise the effective floor, never lower it below tech floor.
    let mut nation = crate::game::nation::Nation::new(1, "Testland");
    assert_eq!(nation.get_min_reserve_ratio(), None);
    nation.set_min_reserve_ratio(Some(0.30));
    assert_eq!(crate::game::econ_module::effective_reserve_floor(0.15, nation.get_min_reserve_ratio()), 0.30);
    assert_eq!(crate::game::econ_module::effective_reserve_floor(0.40, nation.get_min_reserve_ratio()), 0.40);

    // 0% target reserve ratio does not divide by zero; capital & growth limits still bound capacity.
    let cb = firm.checking_bank_mut().unwrap();
    assert!(cb.set_fiduciary_enabled(true));
    cb.reserve_floor = 0.0;
    cb.target_reserve_ratio = 0.0;
    let cap0 = cb.fiduciary_lending_capacity(100.0, cfg);
    assert!(cap0.is_finite() && cap0 > 0.0);

    // Personality-driven target seeking: cautious > neutral > aggressive, bounded by max step, instant snap up on floor rise.
    cb.reserve_floor = 0.25;
    let t_agg = cb.desired_reserve_target(1.0, 100.0, cfg);
    let t_neu = cb.desired_reserve_target(0.0, 100.0, cfg);
    let t_cau = cb.desired_reserve_target(-1.0, 100.0, cfg);
    assert!(t_cau > t_neu && t_neu > t_agg && t_agg >= 0.25);

    cb.target_reserve_ratio = 0.25;
    cb.review_reserve_target(-1.0, 100.0, cfg);
    assert!((cb.target_reserve_ratio - 0.30).abs() < 1e-9, "step must be capped at 5pp per review");

    // Floor rises above target -> immediate upward snap.
    cb.reserve_floor = 0.45;
    cb.review_reserve_target(1.0, 100.0, cfg);
    assert!(cb.target_reserve_ratio >= 0.45);
}

#[test]
fn run_on_fiduciary_checking_bank_triggers_when_shortfall_exceeds_tolerance() {
    let m = market();
    let factuals = Factuals::new();
    let mut bank = checking_firm(10, 50.0);
    {
        let cb = bank.checking_bank_mut().unwrap();
        assert!(cb.set_fiduciary_enabled(true));
        cb.reserve_floor = 0.40;
        cb.target_reserve_ratio = 0.50;
        cb.auto_reserve_target = false;
        cb.credit_deposit(Actor::Pop(1), 100.0);
        cb.fiduciary_outstanding = 50.0;
        // Reserve liabilities = 150, required = 60. Held = 50 -> 16.7% shortfall > 1% tolerance -> run!
    }
    let mut pop = Pop::new(1);
    pop.set_checking_account(Some(10), 100.0);
    let mut pops = vec![pop];
    let mut firms = vec![bank];

    let before = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());
    super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);
    let after = total_coin(&pops, &firms, &HashMap::default(), &HashMap::default());

    assert!((before - after).abs() < 1e-9, "bank run withdrawals must conserve coin");
    // Bank's 50 coin was drained by the on-demand withdrawal, while 50 deposit claim remains unpaid.
    assert!(firms[0].holding(COIN) < 1e-6, "bank coin should be exhausted by run");
    assert!((pops[0].holding(COIN) - 50.0).abs() < 1e-6, "depositor receives all available coin");
    let rem_bal = firms[0].checking_bank().unwrap().balance_of(Actor::Pop(1));
    assert!(rem_bal > 49.9 && rem_bal <= 50.0, "remaining unpaid deposit claim should be ~50 less daily fee, got {rem_bal}");
}

/// # Same Bank Checking Repayment Destroys Fiduciary Credit
///
/// Pops and firms repay a fiduciary loan from their checking account at the
/// lending bank. The deposit falls by principal and interest, the bank's cash,
/// all coin and fiduciary outstanding fall by the principal, and interest
/// remains bank income.
#[test]
fn same_bank_checking_repayment_keeps_coin_deposits_and_fiduciary_credit_consistent() {
    for use_pop in [false, true] {
        let mut m = market();
        let factuals = Factuals::new();
        let mut bank = checking_firm(10, 200.0);
        {
            let cb = bank.checking_bank_mut().unwrap();
            assert!(cb.set_fiduciary_enabled(true));
            cb.reserve_floor = 0.40;
            cb.target_reserve_ratio = 0.50;
            cb.auto_reserve_target = false;
            cb.auto_rates = false;
            cb.account_fee = 0.0;
            cb.deposit_rate = 0.0;
        }
        let mut pops = vec![Pop::new(1)];
        let mut firms = vec![bank, Firm::new(20, "Borrower".into())];
        let (actor, who, pop_id, firm_id) = if use_pop {
            (Actor::Pop(1), PlayerBankActor::Pop, Some(1), None)
        } else {
            (Actor::Firm(20), PlayerBankActor::Firm, None, Some(20))
        };
        m.player_banking.manual = true;
        m.player_banking.pop = pop_id;
        m.player_banking.firm = firm_id;

        // Book a fiduciary loan: 40 created coin for the borrower, plus 5 of the
        // borrower's own coin to pay interest.
        if use_pop {
            pops[0].receive_payment(COIN, 45.0);
        } else {
            firms[1].receive_good(COIN, 45.0);
        }
        {
            let cb = firms[0].checking_bank_mut().unwrap();
            cb.fiduciary_outstanding = 40.0;
            cb.loans.push(Loan::new(actor, 40.0, 0.025, 1));
        }
        assert_eq!(player_checking_deposit(who, 10, 1.0, COIN, &mut pops, &mut firms, pop_id, firm_id), 45.0);

        let coin_of = |pops: &[Pop], firms: &[Firm]| total_coin(pops, firms, &HashMap::default(), &HashMap::default());
        let borrower_cash = |pops: &[Pop], firms: &[Firm]| if use_pop { pops[0].holding(COIN) } else { firms[1].holding(COIN) };
        let total_before = coin_of(&pops, &firms);
        let bank_before = firms[0].holding(COIN);
        let cb = firms[0].checking_bank().unwrap();
        let deposit_before = cb.balance_of(actor);
        let deposits_before = cb.total_deposits();
        let outstanding_before = cb.get_fiduciary_outstanding();
        let equity_before = cb.equity(bank_before);
        assert_eq!(borrower_cash(&pops, &firms), 0.0);

        let flows = super::checking_phase::run_checking_phase(&m, &factuals, &mut pops, &mut firms);

        let principal = 40.0;
        let interest = 1.0;
        let n = |a: f64, b: f64, what: &str| assert!((a - b).abs() < 1e-9, "{what} (pop={use_pop}): {a} != {b}");
        let total_after = coin_of(&pops, &firms);
        let bank_after = firms[0].holding(COIN);
        let cb = firms[0].checking_bank().unwrap();
        n(flows.created, 0.0, "no new credit");
        n(flows.retired_by_repayment, principal, "principal retired");
        n(flows.retired_by_bank, 0.0, "no voluntary retirement");
        n(deposit_before - cb.balance_of(actor), principal + interest, "borrower deposit");
        n(deposits_before - cb.total_deposits(), principal + interest, "total deposits");
        n(bank_before - bank_after, principal, "bank cash");
        n(total_before - total_after, principal, "coin in circulation");
        n(outstanding_before - cb.get_fiduciary_outstanding(), principal, "fiduciary outstanding");
        n(total_after - cb.get_fiduciary_outstanding(), total_before - outstanding_before, "base coin");
        n(borrower_cash(&pops, &firms), 0.0, "borrower cash");
        n(cb.total_loans(), 0.0, "loan cleared");
        n(cb.stats.interest_income, interest, "interest income");
        n(cb.equity(bank_after), equity_before + interest, "bank equity");

        let mut day = crate::game::ledger::CoinFlows { opening: total_before, closing: total_after, ..Default::default() };
        flows.apply_to(&mut day);
        assert!(day.balances(), "ledger must balance, imbalance={}", day.imbalance());
        n(day.net_fiduciary_flow(), -principal, "net fiduciary flow");
        n(day.base_sources(), 0.0, "base sources");
        n(day.base_sinks(), 0.0, "base sinks");
    }
}
