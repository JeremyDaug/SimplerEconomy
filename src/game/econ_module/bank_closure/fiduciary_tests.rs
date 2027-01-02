//! Tests for destroying fiduciary credit when a bank closes.

use crate::game::actor::Actor;
use crate::game::econ_module::{run_bank_closure, Bank, CheckingBank, EconomicModule, Loan, ProductionLine};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::institution::Institution;
use crate::game::ledger::{CoinFlows, FiduciaryFlows};
use crate::game::market::Market;
use crate::game::nation::Nation;
use crate::game::pop::Pop;
use crate::game::util::HashMap;

const COIN: usize = 1;

struct World {
    market: Market,
    factuals: Factuals,
    pops: HashMap<usize, Pop>,
    firms: HashMap<usize, Firm>,
    day: u64,
}

impl World {
    /// # New
    ///
    /// Creates a hosted closing fiduciary checking bank, firm 10, with [cash]
    /// and [fid] of created coin outstanding.
    fn new(cash: f64, fid: f64) -> Self {
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.amv.insert(COIN, 1.0);
        let mut w = Self { market, factuals: Factuals::new(), pops: HashMap::default(), firms: HashMap::default(), day: 10 };
        w.checking(10, cash, true);
        let cb = w.cb();
        assert!(cb.set_fiduciary_enabled(true));
        cb.fiduciary_outstanding = fid;
        cb.closing = true;
        cb.enabled = false;
        w
    }

    /// # Checking
    ///
    /// Adds an open checking bank firm [id] with [cash]. [hosted] adds a
    /// production line. The bank is local to the market.
    fn checking(&mut self, id: usize, cash: f64, hosted: bool) {
        self.firm(id, cash, true);
        let f = self.firms.get_mut(&id).unwrap();
        f.econ_modules.push(EconomicModule::CheckingBank(CheckingBank::new()));
        if hosted {
            f.add_production_line(ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        }
    }

    /// # Savings
    ///
    /// Adds an open hosted savings bank firm [id] with [cash].
    fn savings(&mut self, id: usize, cash: f64) {
        self.firm(id, cash, true);
        let f = self.firms.get_mut(&id).unwrap();
        f.econ_modules.push(EconomicModule::Bank(Bank::new()));
        f.add_production_line(ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
    }

    /// # Firm
    ///
    /// Adds firm [id] with [cash], inside the market when [local].
    fn firm(&mut self, id: usize, cash: f64, local: bool) {
        let mut f = Firm::new(id, format!("Firm {id}"));
        if cash > 0.0 {
            f.receive_good(COIN, cash);
        }
        self.firms.insert(id, f);
        if local {
            self.market.firms.insert(id);
        }
    }

    /// # Pop
    ///
    /// Adds pop [id] with [cash], inside the market when [local].
    fn pop(&mut self, id: usize, cash: f64, local: bool) {
        let mut p = Pop::new(id);
        p.demographics.household.count = 10.0;
        if cash > 0.0 {
            p.receive_payment(COIN, cash);
        }
        self.pops.insert(id, p);
        if local {
            self.market.pops.insert(id);
        }
    }

    /// # Closing Bank
    ///
    /// Mutable checking bank of the closing firm 10.
    fn cb(&mut self) -> &mut CheckingBank {
        self.firms.get_mut(&10).unwrap().checking_bank_mut().unwrap()
    }

    /// # Total
    ///
    /// Coin held by every pop and firm.
    fn total(&self) -> f64 {
        self.pops.values().map(|p| p.holding(COIN)).sum::<f64>()
            + self.firms.values().map(|f| f.holding(COIN)).sum::<f64>()
    }

    /// # Outstanding
    ///
    /// Fiduciary credit recorded by every checking and savings bank.
    fn outstanding(&self) -> f64 {
        self.firms.values().map(|f| {
            f.checking_bank().map(|b| b.get_fiduciary_outstanding()).unwrap_or(0.0)
                + f.bank().map(|b| b.get_fiduciary_outstanding()).unwrap_or(0.0)
        }).sum()
    }

    /// # Assert Conserved
    ///
    /// Checks that the change since [before] coin and [outstanding] credit
    /// matches [flows], that the ledger balances, and that no balance is negative.
    fn assert_conserved(&self, before: f64, outstanding: f64, flows: FiduciaryFlows) {
        let after = self.total();
        let destroyed = flows.retired_by_repayment + flows.retired_by_bank + flows.destroyed_on_failure
            + flows.destroyed_by_deposit_haircut + flows.destroyed_scattered;
        near(before - after, destroyed - flows.created);
        near(outstanding - self.outstanding(), destroyed - flows.created);
        let mut ledger = CoinFlows { opening: before, closing: after, ..Default::default() };
        flows.apply_to(&mut ledger);
        assert!(ledger.balances(), "ledger must balance: {ledger:?}");
        for p in self.pops.values() {
            assert!(p.holding(COIN) >= 0.0);
        }
        for f in self.firms.values() {
            assert!(f.holding(COIN) >= 0.0);
        }
    }

    /// # Close Day
    ///
    /// Advances bank closure by one day, checks conservation, and returns its flows.
    fn close_day(&mut self) -> FiduciaryFlows {
        self.day += 1;
        let before = self.total();
        let outstanding = self.outstanding();
        let mut institutions: HashMap<usize, Institution> = HashMap::default();
        let mut nations: HashMap<usize, Nation> = HashMap::default();
        let flows = run_bank_closure(&self.market, self.day, &self.factuals, &mut self.pops, &mut self.firms, &mut institutions, &mut nations);
        self.assert_conserved(before, outstanding, flows);
        flows
    }

    /// # Bank Day
    ///
    /// Runs one daily banking phase, checks conservation, and returns its flows.
    fn bank_day(&mut self, checking_only: bool) -> FiduciaryFlows {
        let before = self.total();
        let outstanding = self.outstanding();
        let mut pops: Vec<Pop> = self.pops.values().cloned().collect();
        let mut firms: Vec<Firm> = self.firms.values().cloned().collect();
        let flows = if checking_only {
            crate::game::econ_module::checking_phase::run_checking_phase(&self.market, &self.factuals, &mut pops, &mut firms)
        } else {
            crate::game::econ_module::run_bank_phase(&mut self.market, &self.factuals, &mut pops, &mut firms, None)
        };
        for p in pops { self.pops.insert(p.id, p); }
        for f in firms { self.firms.insert(f.id, f); }
        self.assert_conserved(before, outstanding, flows);
        flows
    }

    /// # Assert Finalized
    ///
    /// The hosted closing bank is closed with no fiduciary credit.
    fn assert_finalized(&self) {
        let cb = self.firms[&10].checking_bank().expect("hosted closed record");
        assert!(cb.is_closed(), "bank should finalize: {:?}", cb);
        assert_eq!(cb.get_fiduciary_outstanding(), 0.0);
    }
}

/// # Near
///
/// Asserts that [actual] and [expected] differ by at most a small tolerance.
#[track_caller]
fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-8, "actual {actual}, expected {expected}");
}

/// # Closing Repayment Destroys Credit First
///
/// Principal collected while the bank is still selling loans destroys its
/// fiduciary credit before any closure payout.
#[test]
fn principal_collected_during_closure_destroys_fiduciary_credit() {
    let mut w = World::new(5.0, 40.0);
    w.pop(1, 0.0, true);
    w.cb().deposits.insert(Actor::Pop(1), 5.0);
    w.cb().loans.push(Loan::new(Actor::Firm(20), 40.0, 0.01, 4));
    w.firm(20, 0.0, true);
    w.firms.get_mut(&20).unwrap().receive_good(COIN, 10.4);

    let flows = w.bank_day(true);
    near(flows.retired_by_repayment, 10.0);
    near(w.firms[&10].checking_bank().unwrap().get_fiduciary_outstanding(), 30.0);
    near(w.firms[&10].holding(COIN), 5.4);

    // No buyer: the bank still holds the loan and has not paid depositors.
    let flows = w.close_day();
    near(flows.destroyed_on_failure + flows.destroyed_by_deposit_haircut + flows.destroyed_scattered, 0.0);
    assert!(w.firms[&10].checking_bank().unwrap().closing);
    near(w.pops[&1].holding(COIN), 0.0);
}

/// # Sold Loan Carries Credit To Checking Buyer
///
/// When one of two equal loans is sold, half the outstanding credit moves to
/// a non-fiduciary checking buyer. The buyer's later collections destroy it.
#[test]
fn sold_loans_transfer_fiduciary_credit_to_non_fiduciary_checking_bank() {
    let mut w = World::new(0.0, 80.0);
    // Different principal puts the small loan first only if it is in arrears.
    let mut first = Loan::new(Actor::Firm(20), 30.0, 0.0, 3);
    first.arrears = 1;
    w.cb().loans.push(first);
    w.cb().loans.push(Loan::new(Actor::Firm(21), 90.0, 0.0, 3));
    w.firm(20, 0.0, true);
    w.firm(21, 0.0, true);
    // Enough to buy the first loan, not the second.
    w.checking(11, 40.0, false);
    assert!(!w.firms[&11].checking_bank().unwrap().fiduciary_enabled);

    let flows = w.close_day();
    let buyer = w.firms[&11].checking_bank().unwrap();
    assert_eq!(buyer.loans.len(), 1);
    near(buyer.loans[0].principal, 30.0);
    near(buyer.loans[0].transferred_fiduciary, 20.0);
    near(buyer.get_fiduciary_outstanding(), 20.0);
    near(flows.transferred_with_loans, 20.0);
    near(w.firms[&10].checking_bank().unwrap().get_fiduciary_outstanding(), 60.0);

    w.firms.get_mut(&20).unwrap().receive_good(COIN, 10.0);
    let flows = w.bank_day(true);
    near(flows.retired_by_repayment, 10.0);
    near(w.firms[&11].checking_bank().unwrap().get_fiduciary_outstanding(), 10.0);

    w.firms.get_mut(&20).unwrap().receive_good(COIN, 20.0);
    w.bank_day(true);
    near(w.firms[&11].checking_bank().unwrap().get_fiduciary_outstanding(), 0.0);
}

/// # Sold Loan Carries Credit To Savings Buyer
///
/// A savings bank that buys a closing bank's loans records the carried credit
/// and destroys its proportional share as principal is collected.
#[test]
fn sold_loans_transfer_fiduciary_credit_to_savings_bank() {
    let mut w = World::new(0.0, 60.0);
    let mut loan = Loan::new(Actor::Firm(20), 30.0, 0.0, 3);
    loan.daily_payment = 10.0;
    w.cb().loans.push(loan);
    w.firm(20, 0.0, true);
    // Force the savings bank to be the only buyer.
    w.savings(11, 1000.0);

    let flows = w.close_day();
    near(flows.transferred_with_loans, 60.0);
    let buyer = w.firms[&11].bank().unwrap();
    assert_eq!(buyer.loans.len(), 1);
    near(buyer.get_fiduciary_outstanding(), 60.0);
    w.assert_finalized();

    let mut days = 0;
    while w.firms[&11].bank().unwrap().get_fiduciary_outstanding() > 0.0 {
        days += 1;
        assert!(days <= 30, "transferred credit should be retired by repayment");
        let principal = |w: &World| w.firms[&11].bank().unwrap().loans.iter().map(|l| l.principal).sum::<f64>();
        let before = principal(&w);
        let credit = w.firms[&11].bank().unwrap().get_fiduciary_outstanding();
        let held = w.firms[&20].holding(COIN);
        if held < 5.0 {
            w.firms.get_mut(&20).unwrap().receive_good(COIN, 5.0);
        }
        let flows = w.bank_day(false);
        let collected = before - principal(&w);
        near(flows.retired_by_repayment, (collected * 2.0).min(credit));
        near(w.firms[&11].bank().unwrap().get_fiduciary_outstanding(), credit - flows.retired_by_repayment);
    }
    assert!(w.firms[&11].bank().unwrap().loans.is_empty());
}
/// # Last Loan Sale Clears Seller
///
/// Selling every loan transfers all created credit and destroys none.
#[test]
fn selling_all_loans_transfers_all_fiduciary_credit() {
    let mut w = World::new(0.0, 75.0);
    w.cb().loans.push(Loan::new(Actor::Firm(20), 20.0, 0.0, 3));
    w.cb().loans.push(Loan::new(Actor::Firm(20), 40.0, 0.0, 3));
    w.firm(20, 0.0, true);
    w.checking(11, 1000.0, false);
    let flows = w.close_day();
    let buyer = w.firms[&11].checking_bank().unwrap();
    assert_eq!(buyer.loans.len(), 2);
    for loan in &buyer.loans {
        near(loan.transferred_fiduciary, loan.principal * 1.25);
    }
    near(buyer.get_fiduciary_outstanding(), 75.0);
    near(flows.transferred_with_loans, 75.0);
    w.assert_finalized();
}

/// # Bank Coin Destroyed Before Host Payout
///
/// Coin above deposit claims destroys fiduciary credit first. Depositors are
/// paid in full and the host keeps only what remains.
#[test]
fn closure_destroys_bank_coin_before_host_keeps_remainder() {
    let mut w = World::new(100.0, 35.0);
    w.pop(1, 0.0, true);
    w.cb().deposits.insert(Actor::Pop(1), 40.0);
    let flows = w.close_day();
    near(flows.destroyed_on_failure, 35.0);
    near(flows.destroyed_by_deposit_haircut, 0.0);
    near(flows.destroyed_scattered, 0.0);
    near(w.pops[&1].holding(COIN), 40.0);
    near(w.firms[&10].holding(COIN), 25.0);
    w.assert_finalized();
}

/// # Bank Coin Destroyed Before Owner Payout
///
/// A dedicated bank destroys fiduciary credit before its owner receives the rest.
#[test]
fn closure_destroys_bank_coin_before_owner_payout() {
    let mut state = crate::playstate::PlayState {
        factuals: Factuals::new(),
        market: Market::new(1),
        actors: crate::game::actors::Actors::new(),
        ledger: crate::game::ledger::CoinLedger::default(),
        turn: 5,
        is_paused: false,
        player_pop: None,
        player_firm: None,
    };
    state.market.currencies.push(COIN);
    state.market.amv.insert(COIN, 1.0);
    let mut owner = Pop::new(1);
    owner.demographics.household.count = 10.0;
    state.actors.pops.insert(1, owner);
    state.market.pops.insert(1);
    let mut bank = Firm::new(10, "Bank 10".into());
    bank.receive_good(COIN, 100.0);
    let mut cb = CheckingBank::new();
    assert!(cb.set_fiduciary_enabled(true));
    cb.fiduciary_outstanding = 30.0;
    cb.deposits.insert(Actor::Pop(2), 40.0);
    cb.closing = true;
    cb.enabled = false;
    bank.econ_modules.push(EconomicModule::CheckingBank(cb));
    state.actors.firms.insert(10, bank);
    state.market.firms.insert(10);
    let mut depositor = Pop::new(2);
    depositor.demographics.household.count = 10.0;
    state.actors.pops.insert(2, depositor);
    state.market.pops.insert(2);
    state.market.issue_ownership(crate::game::market::OwnershipSubject::Firm(10), 1, 1.0);

    let mut ledger = state.open_ledger_day();
    state.liquidate_dead_firms(&mut ledger);
    state.close_ledger_day(&mut ledger);
    let c = &ledger.coins[&COIN];
    assert!(c.balances(), "{c:?}");
    near(c.fiduciary_destroyed_on_failure, 30.0);
    assert!(!state.actors.firms.contains_key(&10));
    near(state.actors.pops[&1].holding(COIN), 30.0);
    near(state.actors.pops[&2].holding(COIN), 40.0);
    assert!(state.market.get_retained_closed_checking_banks().is_empty());
}

/// # Deposit Haircut Destroys Credit Pro Rata
///
/// After the bank's excess coin is gone, coin otherwise owed to depositors is
/// destroyed, and the remaining coin is paid to depositors pro rata.
#[test]
fn closure_cuts_deposit_payouts_pro_rata_to_destroy_fiduciary_credit() {
    let mut w = World::new(100.0, 40.0);
    w.pop(1, 0.0, true);
    w.pop(2, 0.0, true);
    w.cb().deposits.insert(Actor::Pop(1), 20.0);
    w.cb().deposits.insert(Actor::Pop(2), 60.0);
    let flows = w.close_day();
    near(flows.destroyed_on_failure, 20.0);
    near(flows.destroyed_by_deposit_haircut, 20.0);
    near(flows.destroyed_scattered, 0.0);
    near(w.pops[&1].holding(COIN), 15.0);
    near(w.pops[&2].holding(COIN), 45.0);
    near(w.firms[&10].checking_bank().unwrap().haircut, 20.0);
    near(flows.checking_deposit_losses, 20.0);

    let mut ledger = CoinFlows::default();
    flows.apply_to(&mut ledger);
    near(ledger.fiduciary_destroyed_by_deposit_haircut, 20.0);
    w.assert_finalized();
}

/// # Scattered World
///
/// A closing bank that exhausted its own coin, with local and outside holders.
fn scattered_world(seed: u64, fid: f64) -> World {
    let mut w = World::new(15.0, fid);
    w.market.day_seed = seed;
    w.pop(1, 0.0, true);
    w.cb().deposits.insert(Actor::Pop(1), 30.0);
    for id in 2..=7 {
        w.pop(id, (id as f64) * 10.0, true);
    }
    w.firm(20, 35.0, true);
    w.firm(21, 0.0, true);
    w.pop(8, 200.0, false);
    w
}

/// # Scattered Holdings
///
/// Sorted pop and firm coin balances of [w], for comparing two runs.
fn scattered_holdings(w: &World) -> Vec<f64> {
    let mut pops: Vec<_> = w.pops.iter().map(|(&id, p)| (id, p.holding(COIN))).collect();
    let mut firms: Vec<_> = w.firms.iter().map(|(&id, f)| (id, f.holding(COIN))).collect();
    pops.sort_by_key(|x| x.0);
    firms.sort_by_key(|x| x.0);
    pops.into_iter().chain(firms).map(|x| x.1).collect()
}

/// # Scattered Destruction Is Exact
///
/// Remaining credit destroys exactly that amount from local holders first,
/// is booked separately, and leaves no negative balance.
#[test]
fn scattered_destruction_removes_exact_remainder_from_local_holders() {
    let mut w = scattered_world(1, 65.0);
    let before = w.total();
    let flows = w.close_day();
    near(flows.destroyed_on_failure, 0.0);
    near(flows.destroyed_by_deposit_haircut, 15.0);
    near(flows.destroyed_scattered, 50.0);
    near(before - w.total(), 65.0);
    near(w.pops[&1].holding(COIN), 0.0);
    near(w.pops[&8].holding(COIN), 200.0);
    near(w.firms[&21].holding(COIN), 0.0);
    let mut ledger = CoinFlows::default();
    flows.apply_to(&mut ledger);
    near(ledger.fiduciary_destroyed_scattered, 50.0);
    w.assert_finalized();
}

/// # Scattered Destruction Widens
///
/// When local holders run out, outside holders lose the rest, capped at
/// their balances.
#[test]
fn scattered_destruction_widens_after_local_coin_is_exhausted() {
    // Local holders have 20 + 30 + 40 + 50 + 60 + 70 + 35 = 305.
    let mut w = scattered_world(1, 15.0 + 305.0 + 75.0);
    let flows = w.close_day();
    near(flows.destroyed_scattered, 380.0);
    for id in 2..=7 {
        near(w.pops[&id].holding(COIN), 0.0);
    }
    near(w.firms[&20].holding(COIN), 0.0);
    near(w.pops[&8].holding(COIN), 125.0);
    w.assert_finalized();
}

/// # Scattered Destruction Without Enough Coin
///
/// If every holder is exhausted, closure logs the remainder and does not
/// write it off or create coin.
#[test]
fn scattered_destruction_stops_and_records_note_when_no_coin_is_left() {
    let mut w = scattered_world(1, 1000.0);
    let flows = w.close_day();
    near(flows.destroyed_scattered, 505.0);
    near(w.total(), 0.0);
    let cb = w.firms[&10].checking_bank().unwrap();
    near(cb.get_fiduciary_outstanding(), 1000.0 - 520.0);
    assert!(!cb.is_closed());
    assert!(cb.closure_note.contains("no holder coin is left"));
}

/// # Scattered Destruction Repeats With Seed
///
/// The same seed selects the same holders and amounts. Across several seeds,
/// the selection varies.
#[test]
fn scattered_destruction_is_deterministic_for_a_seed() {
    let mut distinct: Vec<Vec<f64>> = Vec::new();
    for seed in 1..=8 {
        let mut a = scattered_world(seed, 40.0);
        let mut b = scattered_world(seed, 40.0);
        let fa = a.close_day();
        let fb = b.close_day();
        assert_eq!(scattered_holdings(&a), scattered_holdings(&b));
        assert_eq!(fa, fb);
        let h = scattered_holdings(&a);
        if !distinct.contains(&h) {
            distinct.push(h);
        }
    }
    assert!(distinct.len() > 1, "different seeds should sometimes choose different holders");
}

/// # Savings Buyer Closes With Acquired Credit
///
/// A savings bank closing with unsold acquired loans destroys the remaining
/// credit before paying its depositors.
#[test]
fn closing_savings_bank_destroys_acquired_fiduciary_credit() {
    let mut w = World::new(0.0, 0.0);
    w.close_day();
    w.pop(1, 0.0, true);
    w.pop(2, 12.0, true);
    w.savings(11, 30.0);
    {
        let b = w.firms.get_mut(&11).unwrap().bank_mut().unwrap();
        b.fiduciary_outstanding = 35.0;
        b.deposits.insert(Actor::Pop(1), 20.0);
        b.closing = true;
        b.enabled = false;
    }
    let flows = w.close_day();
    near(flows.destroyed_on_failure, 10.0);
    near(flows.destroyed_by_deposit_haircut, 20.0);
    near(flows.destroyed_scattered, 5.0);
    near(w.pops[&1].holding(COIN), 0.0);
    near(w.pops[&2].holding(COIN), 7.0);
    let b = w.firms[&11].bank().unwrap();
    assert!(b.is_closed());
    assert_eq!(b.get_fiduciary_outstanding(), 0.0);
}
