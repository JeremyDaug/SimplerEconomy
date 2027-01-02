//! Tests for residual cash and removal after an orderly checking bank closure.

use crate::game::actor::Actor;
use crate::game::actors::Actors;
use crate::game::econ_module::{run_bank_closure, Bank, CheckingBank, EconomicModule, ProductionLine, CLOSED_BANK_GRACE_DAYS};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::ledger::CoinLedger;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::pop::Pop;
use crate::playstate::PlayState;

const COIN: usize = 1;

/// # World
///
/// A small market with a depositor and two possible owners.
fn world() -> PlayState {
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    market.amv.insert(COIN, 1.0);
    let mut state = PlayState {
        factuals: Factuals::new(),
        market,
        actors: Actors::new(),
        ledger: CoinLedger::default(),
        turn: 5,
        is_paused: false,
        player_pop: None,
        player_firm: None,
    };
    for id in 1..=3 {
        let mut pop = Pop::new(id);
        pop.demographics.household.count = 10.0;
        state.actors.pops.insert(id, pop);
        state.market.pops.insert(id);
    }
    state
}

/// # Add Bank
///
/// Adds a bank firm [id] with [cash], optionally hosted by a production firm.
/// The bank owes pop 3 the given [deposit].
fn add_bank(state: &mut PlayState, id: usize, cash: f64, deposit: f64, hosted: bool) {
    let mut f = Firm::new(id, format!("Bank {id}"));
    f.receive_good(COIN, cash);
    let mut b = CheckingBank::new();
    if deposit > 0.0 {
        b.deposits.insert(Actor::Pop(3), deposit);
    }
    let shield = b.reserve_need(cash);
    f.econ_modules.push(EconomicModule::CheckingBank(b));
    if hosted {
        f.add_production_line(ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
    }
    if let Some(row) = f.property.get_mut(&COIN) {
        row.reserve = shield;
    }
    state.actors.firms.insert(id, f);
    state.market.firms.insert(id);
}

/// # Close
///
/// Requests closure of bank [id], optionally dropping its module.
fn close(state: &mut PlayState, id: usize, drop: bool) {
    let b = state.actors.firms.get_mut(&id).unwrap().checking_bank_mut().unwrap();
    b.closing = true;
    b.enabled = false;
    b.drop_requested = drop;
}

/// # Total
///
/// Every coin held by pops and firms in [state].
fn total(state: &PlayState) -> f64 {
    state.actors.pops.values().map(|p| p.holding(COIN)).sum::<f64>()
        + state.actors.firms.values().map(|f| f.holding(COIN)).sum::<f64>()
}

/// # Day
///
/// Runs closure and liquidation and checks the coin ledger.
fn day(state: &mut PlayState) {
    let mut ledger = state.open_ledger_day();
    state.liquidate_dead_firms(&mut ledger);
    state.close_ledger_day(&mut ledger);
    if let Some(c) = ledger.coins.get(&COIN) {
        assert!(c.balances(), "ledger must balance: {c:?}");
    }
}

/// # Hosted Closure Releases General Cash
///
/// A surviving host receives the remaining bank cash exactly once as general
/// cash, whether the module closes or is dropped.
#[test]
fn checking_hosted_closure_releases_exact_cash_to_general_cash() {
    for drop in [false, true] {
        let mut s = world();
        add_bank(&mut s, 10, 100.25, 40.0, true);
        s.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);
        close(&mut s, 10, drop);
        let before = total(&s);
        day(&mut s);
        let host = &s.actors.firms[&10];
        assert!(!host.is_dead());
        assert_eq!(host.holding(COIN), 60.25);
        assert_eq!(host.property[&COIN].reserve, 0.0);
        assert_eq!(host.econ_reserve_need(&s.market, &s.factuals), 0.0);
        assert_eq!(s.actors.pops[&3].holding(COIN), 40.0);
        assert_eq!(s.actors.pops[&1].holding(COIN), 0.0);
        if drop {
            assert!(host.checking_bank().is_none());
        } else {
            let b = host.checking_bank().unwrap();
            assert!(b.is_closed());
            assert!(b.get_deposits().is_empty() && b.loans.is_empty());
            assert_eq!(b.reserve_need(host.holding(COIN)), 0.0);
        }
        assert_eq!(total(&s), before);
        s.turn += 1;
        day(&mut s);
        assert_eq!(s.actors.firms[&10].holding(COIN), 60.25);
        assert_eq!(total(&s), before);
    }
}

/// # Dedicated Closure Pays Owner
///
/// A dedicated bank that closes pays every remaining coin to its owner and
/// leaves no firm behind.
#[test]
fn checking_dedicated_closure_pays_single_owner_exactly() {
    for (drop, dead) in [(false, false), (true, false), (false, true)] {
        let mut s = world();
        add_bank(&mut s, 10, 100.25, 40.0, false);
        s.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);
        close(&mut s, 10, drop);
        s.actors.firms.get_mut(&10).unwrap().dead = dead;
        let before = total(&s);
        day(&mut s);
        assert!(!s.actors.firms.contains_key(&10), "closed bank firm must be liquidated");
        assert_eq!(s.actors.pops[&1].holding(COIN), 60.25);
        assert_eq!(s.actors.pops[&2].holding(COIN), 0.0);
        assert_eq!(s.actors.pops[&3].holding(COIN), 40.0);
        assert_eq!(total(&s), before);
    }
}

/// # Dedicated Closure Pays Shareholders
///
/// Multiple shareholders, including a parent firm, receive the residual
/// coin pro rata after depositors are paid.
#[test]
fn checking_dedicated_closure_pays_shareholders_pro_rata() {
    let mut s = world();
    add_bank(&mut s, 10, 103.125, 30.0, false);
    let mut parent = Firm::new(20, "Parent".into());
    let share = crate::game::share::share_id(10);
    for (holder, units) in [(1usize, 1.0), (2, 2.0)] {
        s.actors.pops.get_mut(&holder).unwrap().property.entry(share).or_default().quantity += units;
    }
    parent.receive_good(share, 1.0);
    s.actors.firms.insert(20, parent);
    s.market.firms.insert(20);
    close(&mut s, 10, true);
    let before = total(&s);
    // The parent is not a bank, so this is not an intra-group bank transfer.
    day(&mut s);
    assert!(!s.actors.firms.contains_key(&10));
    let rest = 73.125;
    let p1 = s.actors.pops[&1].holding(COIN);
    let p2 = s.actors.pops[&2].holding(COIN);
    let p20 = s.actors.firms[&20].holding(COIN);
    assert_eq!(p1, rest / 4.0);
    assert_eq!(p2, rest / 2.0);
    assert_eq!(p20, rest / 4.0);
    assert_eq!(s.actors.pops[&3].holding(COIN), 30.0);
    assert_eq!(total(&s), before);
}

/// # Immediate Removal Settles Empty Banks
///
/// Directly removing an empty bank frees a surviving host's cash and sends a
/// dedicated bank to its owner.
#[test]
fn checking_immediate_removal_frees_or_pays_out_cash() {
    for hosted in [false, true] {
        let mut s = world();
        add_bank(&mut s, 10, 80.5, 0.0, hosted);
        s.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);
        let before = total(&s);
        let f = s.actors.firms.get_mut(&10).unwrap();
        let shield = f.checking_bank().unwrap().former_reserve_need(f.holding(COIN));
        f.econ_modules.retain(|m| !matches!(m, EconomicModule::CheckingBank(_)));
        crate::game::econ_module::finish_removed_checking_bank(f, COIN, shield);
        assert_eq!(f.property[&COIN].reserve, 0.0);
        day(&mut s);
        if hosted {
            assert_eq!(s.actors.firms[&10].holding(COIN), 80.5);
        } else {
            assert!(!s.actors.firms.contains_key(&10));
            assert_eq!(s.actors.pops[&1].holding(COIN), 80.5);
        }
        assert_eq!(total(&s), before);
    }
}

/// # Closed Bank Removed After Grace
///
/// A closed hosted bank remains for 29 days and is removed on day 30,
/// leaving the host and its cash untouched. A paused bank keeps its shield.
#[test]
fn checking_closed_hosted_bank_is_removed_after_thirty_days() {
    let mut s = world();
    add_bank(&mut s, 10, 100.0, 25.0, true);
    close(&mut s, 10, false);
    day(&mut s);
    let closed = s.turn;

    s.turn = closed + CLOSED_BANK_GRACE_DAYS - 1;
    s.actors.firms.get_mut(&10).unwrap().review_econ_modules();
    day(&mut s);
    assert!(s.actors.firms[&10].checking_bank().is_some_and(|b| b.is_closed()));

    s.turn = closed + CLOSED_BANK_GRACE_DAYS;
    day(&mut s);
    let host = &s.actors.firms[&10];
    assert!(host.checking_bank().is_none());
    assert!(!host.is_dead());
    assert_eq!(host.holding(COIN), 75.0);
    assert_eq!(total(&s), 100.0);

    let mut paused = CheckingBank::new();
    paused.enabled = false;
    paused.deposits.insert(Actor::Pop(3), 10.0);
    assert!(!paused.is_closed());
    assert!(paused.reserve_need(100.0) > 0.0);
}

/// # Review Closes Empty Banks
///
/// An empty bank that review removes releases its host's reserve, or pays a
/// dedicated bank's remaining cash to its owner.
#[test]
fn checking_review_of_empty_closing_bank_settles_cash() {
    for hosted in [false, true] {
        let mut s = world();
        add_bank(&mut s, 10, 50.0, 0.0, hosted);
        s.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);
        s.actors.firms.get_mut(&10).unwrap().checking_bank_mut().unwrap().idle_days = crate::game::econ_module::BANK_IDLE_CLOSE_DAYS;
        s.actors.firms.get_mut(&10).unwrap().review_econ_modules();
        day(&mut s);
        if hosted {
            assert_eq!(s.actors.firms[&10].property[&COIN].reserve, 0.0);
            assert!(s.actors.firms[&10].checking_bank().is_some_and(|b| b.is_closed()));
        } else {
            assert!(!s.actors.firms.contains_key(&10));
            assert_eq!(s.actors.pops[&1].holding(COIN), 50.0);
        }
        assert_eq!(total(&s), 50.0);
    }
}

/// # Group Transfers Keep Their Cash Routing
///
/// An intra-group closure still sends a dedicated bank's cash and books to
/// the group bank, while a continuing host keeps its surplus as general cash.
#[test]
fn checking_group_closure_preserves_transfer_and_releases_host_surplus() {
    for hosted in [false, true] {
        let mut s = world();
        add_bank(&mut s, 10, 90.0, 20.0, hosted);
        add_bank(&mut s, 20, 100.0, 0.0, false);
        let share = crate::game::share::share_id(10);
        s.actors.firms.get_mut(&20).unwrap().receive_good(share, 1.0);
        s.market.ownership_graph = crate::game::ownership_graph::OwnershipGraph::build_from_maps(&s.market, &s.actors.pops, &s.actors.firms);
        close(&mut s, 10, true);
        run_bank_closure(&s.market, s.turn, &s.factuals, &mut s.actors.pops, &mut s.actors.firms, &mut s.actors.institutions, &mut s.actors.nations);
        assert!(s.actors.firms[&10].checking_bank().is_none());
        assert!(!s.actors.firms[&10].is_dead());
        assert_eq!(s.actors.firms[&20].checking_bank().unwrap().total_deposits(), 20.0);
        if hosted {
            assert_eq!(s.actors.firms[&10].holding(COIN), 70.0);
            assert_eq!(s.actors.firms[&10].property[&COIN].reserve, 0.0);
            assert_eq!(s.actors.firms[&20].holding(COIN), 120.0);
        } else {
            assert_eq!(s.actors.firms[&10].holding(COIN), 0.0);
            assert_eq!(s.actors.firms[&20].holding(COIN), 190.0);
        }
        assert_eq!(total(&s), 190.0);
    }
}

/// # Buyout Transfers Cash To Buyer
///
/// A buyout still moves all cash and bank books to the buyer, including when
/// the buyer only has a closed bank record, and later liquidation does not
/// pay the former owner again.
#[test]
fn checking_buyout_still_moves_cash_and_books_to_buyer() {
    for closed_buyer in [false, true] {
        let mut s = world();
        add_bank(&mut s, 10, 70.5, 10.0, false);
        add_bank(&mut s, 20, 100.0, 0.0, true);
        s.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);
        if closed_buyer {
            let b = s.actors.firms.get_mut(&20).unwrap().checking_bank_mut().unwrap();
            b.enabled = false;
            b.closed_on = Some(4);
        }
        let mut target = s.actors.firms.remove(&10).unwrap();
        let buyer = s.actors.firms.get_mut(&20).unwrap();
        crate::game::subfirm::merge_firm_into_buyer(buyer, &mut target);
        s.actors.firms.insert(10, target);
        day(&mut s);
        assert!(!s.actors.firms.contains_key(&10));
        let buyer = &s.actors.firms[&20];
        assert_eq!(buyer.holding(COIN), 170.5);
        let bank = buyer.checking_bank().unwrap();
        assert!(!bank.is_closed());
        assert_eq!(bank.total_deposits(), 10.0);
        assert_eq!(s.actors.pops[&1].holding(COIN), 0.0);
        assert_eq!(total(&s), 170.5);
    }
}

/// # Checking Closure Preserves Savings Bank
///
/// Closing a checking bank on a firm that still runs a savings bank keeps
/// the firm alive and preserves the savings bank's reserve. Closing the
/// savings bank afterwards liquidates the firm to its owner.
#[test]
fn checking_closure_preserves_sibling_savings_bank() {
    for order in [true, false] {
        let mut s = world();
        add_bank(&mut s, 10, 200.0, 40.0, false);
        s.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);
        let f = s.actors.firms.get_mut(&10).unwrap();
        f.econ_modules.push(EconomicModule::Bank(Bank::new()));
        let cash = f.holding(COIN);
        let reserve = f.bank().unwrap().reserve_need(cash) + f.checking_bank().unwrap().reserve_need(cash);
        f.property.get_mut(&COIN).unwrap().reserve = reserve;
        let before = total(&s);
        if order {
            close(&mut s, 10, false);
        } else {
            let b = s.actors.firms.get_mut(&10).unwrap().bank_mut().unwrap();
            b.closing = true;
            b.enabled = false;
        }
        day(&mut s);
        let f = &s.actors.firms[&10];
        assert!(!f.is_dead());
        let remaining = f.econ_reserve_need(&s.market, &s.factuals);
        assert!(remaining > 0.0);
        assert!(f.property[&COIN].reserve >= remaining);
        assert_eq!(total(&s), before);

        let f = s.actors.firms.get_mut(&10).unwrap();
        if order {
            let b = f.bank_mut().unwrap();
            b.closing = true;
            b.enabled = false;
        } else {
            let b = f.checking_bank_mut().unwrap();
            b.closing = true;
            b.enabled = false;
        }
        s.turn += 1;
        day(&mut s);
        assert!(!s.actors.firms.contains_key(&10));
        assert_eq!(s.actors.pops[&1].holding(COIN), 160.0);
        assert_eq!(s.actors.pops[&3].holding(COIN), 40.0);
        assert_eq!(total(&s), before);
    }
}
