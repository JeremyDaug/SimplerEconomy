//! Tests that closed checking banks keep their records while fiduciary credit remains.

use crate::game::actor::Actor;
use crate::game::actors::Actors;
use crate::game::econ_module::{CheckingBank, EconomicModule, ProductionLine, CLOSED_BANK_GRACE_DAYS};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::ledger::CoinLedger;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::pop::Pop;
use crate::playstate::PlayState;

const COIN: usize = 1;

/// # World
///
/// A fiduciary checking bank with 50 coin, a 40 coin deposit and 50 of
/// created credit. [hosted] gives the host another business.
fn world(hosted: bool) -> PlayState {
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
    let mut pop = Pop::new(1);
    pop.demographics.household.count = 10.0;
    state.actors.pops.insert(1, pop);
    state.market.pops.insert(1);
    let mut bank = Firm::new(10, "Bank 10".into());
    bank.receive_good(COIN, 50.0);
    let mut cb = CheckingBank::new();
    assert!(cb.set_fiduciary_enabled(true));
    cb.fiduciary_outstanding = 50.0;
    cb.deposits.insert(Actor::Pop(1), 40.0);
    bank.econ_modules.push(EconomicModule::CheckingBank(cb));
    if hosted {
        bank.add_production_line(ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
    }
    state.actors.firms.insert(10, bank);
    state.market.firms.insert(10);
    state.market.issue_ownership(OwnershipSubject::Firm(10), 1, 1.0);
    state
}

/// # Day
///
/// Advances one day of bank closure and firm liquidation in [state].
fn day(state: &mut PlayState) {
    state.turn += 1;
    let mut ledger = state.open_ledger_day();
    state.liquidate_dead_firms(&mut ledger);
    state.close_ledger_day(&mut ledger);
    if let Some(c) = ledger.coins.get(&COIN) {
        assert!(c.balances(), "ledger must balance: {c:?}");
    }
}

/// # Hosted Closed Bank Retained Until Fiduciary Credit Is Zero
///
/// Neither the 30-day grace nor a requested drop removes a hosted closed
/// checking bank while fiduciary credit remains. Once it is zero, the normal
/// removal happens.
#[test]
fn hosted_closed_checking_bank_stays_until_fiduciary_outstanding_is_zero() {
    for drop in [false, true] {
        let mut s = world(true);
        {
            // An already closed record whose fiduciary credit has not been retired.
            let cb = s.actors.firms.get_mut(&10).unwrap().checking_bank_mut().unwrap();
            cb.deposits.clear();
            cb.fiduciary_outstanding = 40.0;
            cb.enabled = false;
            cb.closed_on = Some(6);
            cb.drop_requested = drop;
        }
        day(&mut s);
        let cb = s.actors.firms[&10].checking_bank().expect("closed record kept");
        assert!(cb.is_closed(), "drop={drop}");
        assert!((cb.get_fiduciary_outstanding() - 40.0).abs() < 1e-9);
        let closed_on = cb.closed_on;

        for _ in 0..(CLOSED_BANK_GRACE_DAYS + 5) {
            s.actors.firms.get_mut(&10).unwrap().review_econ_modules();
            day(&mut s);
            let host = &s.actors.firms[&10];
            assert!(!host.is_dead());
            let cb = host.checking_bank().expect("closed record kept past grace period");
            assert!(cb.is_closed());
            assert_eq!(cb.closed_on, closed_on);
            assert!((cb.get_fiduciary_outstanding() - 40.0).abs() < 1e-9);
        }

        // Simulate the later resolution that retires the remaining credit.
        s.actors.firms.get_mut(&10).unwrap().checking_bank_mut().unwrap().fiduciary_outstanding = 0.0;
        day(&mut s);
        assert!(s.actors.firms[&10].checking_bank().is_none(), "removed once outstanding is zero, drop={drop}");
    }
}

/// # Open Bank With Only Fiduciary Credit Closes In Order
///
/// A drop request for an open checking bank whose only remaining book is
/// fiduciary credit starts orderly closure and keeps the bank until that
/// credit is destroyed.
#[test]
fn dropping_checking_bank_with_only_fiduciary_credit_keeps_closed_record() {
    let mut s = world(true);
    {
        let cb = s.actors.firms.get_mut(&10).unwrap().checking_bank_mut().unwrap();
        cb.deposits.clear();
        cb.fiduciary_outstanding = 80.0;
        cb.drop_requested = true;
    }
    day(&mut s);
    let cb = s.actors.firms[&10].checking_bank().expect("closed record kept after requested drop");
    assert!(!cb.is_closed(), "cannot finalize while no coin remains to destroy");
    assert!(cb.closing || !cb.enabled);
    assert!((cb.get_fiduciary_outstanding() - 30.0).abs() < 1e-9);

    s.actors.pops.get_mut(&1).unwrap().receive_payment(COIN, 30.0);
    day(&mut s);
    assert_eq!(s.actors.pops[&1].holding(COIN), 0.0);
    assert!(s.actors.firms[&10].checking_bank().is_none(), "dropped once all credit is destroyed");
}

/// # Liquidated Bank Retained Until Fiduciary Credit Is Zero
///
/// Liquidating a dedicated checking bank keeps a closed record of its
/// remaining fiduciary credit without destroying or writing off that credit.
#[test]
fn liquidated_checking_bank_keeps_closed_record_of_fiduciary_credit() {
    let mut s = world(false);
    {
        let firm = s.actors.firms.get_mut(&10).unwrap();
        firm.dead = true;
        let cb = firm.checking_bank_mut().unwrap();
        cb.deposits.clear();
        cb.fiduciary_outstanding = 40.0;
        cb.enabled = false;
        cb.closed_on = Some(5);
    }
    day(&mut s);
    assert!(!s.actors.firms.contains_key(&10), "dedicated host liquidated");
    for _ in 0..(CLOSED_BANK_GRACE_DAYS + 5) {
        day(&mut s);
    }
    let kept = s.market.get_retained_closed_checking_banks();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].firm, 10);
    assert!(kept[0].bank.is_closed());
    assert!((kept[0].bank.get_fiduciary_outstanding() - 40.0).abs() < 1e-9);

}

/// # Merge Keeps Closed Record Credit
///
/// Moving an operating checking bank onto a firm that holds a closed record
/// preserves the closed record's outstanding fiduciary credit.
#[test]
fn merging_over_closed_checking_record_preserves_fiduciary_credit() {
    let mut from = Firm::new(1, "From".into());
    let mut src = CheckingBank::new();
    src.fiduciary_outstanding = 15.0;
    from.econ_modules.push(EconomicModule::CheckingBank(src));

    let mut to = Firm::new(2, "To".into());
    let mut dst = CheckingBank::new();
    dst.enabled = false;
    dst.closed_on = Some(3);
    dst.fiduciary_outstanding = 25.0;
    to.econ_modules.push(EconomicModule::CheckingBank(dst));

    crate::game::econ_module::merge_bank_books(&mut from, &mut to);
    assert!(from.checking_bank().is_none());
    let merged = to.checking_bank().unwrap();
    assert!(!merged.is_closed());
    assert!((merged.get_fiduciary_outstanding() - 40.0).abs() < 1e-9);
}
