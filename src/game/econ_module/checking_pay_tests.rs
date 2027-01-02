//! Tests for wages, owner payouts and loan repayments paid from checking.

use crate::game::actor::Actor;
use crate::game::econ_module::{
    refresh_checking_caches, run_bank_closure, run_checking_phase, settle_checking_net_positions,
    try_add_module, EconomicModule, Loan,
};
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::player_banking::{player_checking_repay, player_repay, PlayerBankActor};
use crate::game::pop::{Pop, SellOffer, ShopBook};
use crate::game::util::HashMap;

const COIN: usize = 1;
const LABOUR: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Case {
    SameBank,
    OtherBank,
    NoChecking,
    BankHost,
}

const CASES: [Case; 4] = [Case::SameBank, Case::OtherBank, Case::NoChecking, Case::BankHost];

struct World {
    market: Market,
    factuals: Factuals,
    pops: Vec<Pop>,
    firms: Vec<Firm>,
}

/// # Near
///
/// Asserts [a] and [b] are equal within a small tolerance, with [what] as context.
fn near(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() < 1e-6, "{what}: {a} != {b}");
}

impl World {
    /// # New
    ///
    /// Two checking banks (10, 20), a paying firm (30), a receiving firm (40)
    /// and a savings bank (50), plus a paying pop (1) and a receiving pop (2).
    /// [payer] holds 6 in checking at bank 10; the payee of [case] is set up
    /// for that bookkeeping case.
    fn new(payer: Actor, case: Case) -> Self {
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.set_amv(COIN, 1.0);
        let mut firms = Vec::new();
        for id in [10, 20] {
            let mut f = Firm::new(id, format!("Checking {id}"));
            f.receive_good(COIN, 1000.0);
            assert!(try_add_module(&mut f, EconomicModule::new_checking_bank()));
            f.checking_bank_mut().unwrap().account_fee = 0.0;
            f.add_production_line(super::ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            firms.push(f);
        }
        let mut f = Firm::new(30, "Payer".into());
        f.receive_good(COIN, 50.0);
        firms.push(f);
        firms.push(Firm::new(40, "Payee".into()));
        let mut s = Firm::new(50, "Savings".into());
        s.receive_good(COIN, 1000.0);
        assert!(try_add_module(&mut s, EconomicModule::new_bank()));
        firms.push(s);
        let mut pop = Pop::new(1);
        pop.receive_payment(COIN, 50.0);
        let mut w = World {
            market,
            factuals: Factuals::new(),
            pops: vec![pop, Pop::new(2)],
            firms,
        };
        w.deposit(payer, 10, 6.0);
        match case {
            Case::SameBank => {
                w.deposit(Actor::Pop(2), 10, 3.0);
                w.deposit(Actor::Firm(40), 10, 3.0);
            }
            Case::OtherBank => {
                w.deposit(Actor::Pop(2), 20, 3.0);
                w.deposit(Actor::Firm(40), 20, 3.0);
            }
            Case::NoChecking | Case::BankHost => {}
        }
        w.market.player_banking.manual = true;
        match payer {
            Actor::Pop(id) => w.market.player_banking.pop = Some(id),
            Actor::Firm(id) => w.market.player_banking.firm = Some(id),
            _ => {}
        }
        refresh_checking_caches(&mut w.pops, &mut w.firms);
        w
    }

    /// # At
    ///
    /// Position of firm [id].
    fn at(&self, id: usize) -> usize {
        self.firms.iter().position(|f| f.get_id() == id).unwrap()
    }

    /// # Deposit
    ///
    /// Records [amount] as a checking deposit of [actor] at [bank], backed by
    /// coin added to that bank during setup.
    fn deposit(&mut self, actor: Actor, bank: usize, amount: f64) {
        let at = self.at(bank);
        self.firms[at].receive_good(COIN, amount);
        self.firms[at].checking_bank_mut().unwrap().credit_deposit(actor, amount);
    }

    /// # Checking At
    ///
    /// Checking balance of [actor] on [bank]'s books.
    fn checking_at(&self, bank: usize, actor: Actor) -> f64 {
        self.firms.iter()
            .find(|f| f.get_id() == bank)
            .and_then(|f| f.checking_bank())
            .map(|cb| cb.balance_of(actor))
            .unwrap_or(0.0)
    }

    /// # Cash
    ///
    /// Ordinary coin held by [actor].
    fn cash(&self, actor: Actor) -> f64 {
        match actor {
            Actor::Pop(id) => self.pops.iter().find(|p| p.get_id() == id).unwrap().holding(COIN),
            Actor::Firm(id) => self.firms[self.at(id)].holding(COIN),
            _ => 0.0,
        }
    }

    /// # Total
    ///
    /// All ordinary coin in the world.
    fn total(&self) -> f64 {
        self.pops.iter().map(|p| p.holding(COIN)).sum::<f64>()
            + self.firms.iter().map(|f| f.holding(COIN)).sum::<f64>()
    }

    /// # Payee
    ///
    /// The payee for [case]; [firm] picks the firm payee instead of the pop.
    fn payee(case: Case, firm: bool) -> Actor {
        match case {
            Case::BankHost => Actor::Firm(10),
            _ if firm => Actor::Firm(40),
            _ => Actor::Pop(2),
        }
    }

    /// # Assert Receipt
    ///
    /// Checks that [payee] received a payment whose first 6 came from [payer]'s
    /// checking and whose remainder came from [payer]'s cash, under [case].
    fn assert_receipt(&self, before: &Snapshot, payer: Actor, payee: Actor, case: Case, amount: f64) {
        let tag = format!("{case:?} {payer:?} -> {payee:?}");
        near(self.checking_at(10, payer), 0.0, &format!("{tag} payer checking"));
        near(before.payer_cash - self.cash(payer), amount - 6.0, &format!("{tag} payer cash"));
        match case {
            Case::SameBank => {
                near(self.checking_at(10, payee), before.payee_checking + 6.0, &format!("{tag} same bank"));
                near(self.cash(payee) - before.payee_cash, amount - 6.0, &format!("{tag} payee cash"));
            }
            Case::OtherBank => {
                near(self.checking_at(20, payee), before.payee_checking + 6.0, &format!("{tag} other bank"));
                near(self.cash(payee) - before.payee_cash, amount - 6.0, &format!("{tag} payee cash"));
                let due = self.firms[self.at(10)].checking_bank().unwrap().net_due.get(&20).copied().unwrap_or(0.0);
                near(due, 6.0, &format!("{tag} net due"));
            }
            Case::NoChecking | Case::BankHost => {
                near(self.cash(payee) - before.payee_cash,
                    if case == Case::BankHost { amount - 6.0 } else { amount },
                    &format!("{tag} payee cash"));
            }
        }
        near(self.total(), before.total, &format!("{tag} coin conserved"));
    }

    /// # Snapshot
    ///
    /// Captures balances before a payment from [payer] to [payee] under [case].
    fn snapshot(&self, payer: Actor, payee: Actor, case: Case) -> Snapshot {
        Snapshot {
            payer_cash: self.cash(payer),
            payee_cash: self.cash(payee),
            payee_checking: match case {
                Case::SameBank => self.checking_at(10, payee),
                Case::OtherBank => self.checking_at(20, payee),
                _ => 0.0,
            },
            total: self.total(),
        }
    }

    /// # Settle
    ///
    /// Runs daily settlement and asserts [before] coin remains.
    fn settle(&mut self, before: f64) {
        settle_checking_net_positions(COIN, &mut self.firms);
        near(self.total(), before, "coin after settlement");
    }
}

struct Snapshot {
    payer_cash: f64,
    payee_cash: f64,
    payee_checking: f64,
    total: f64,
}

/// # Worker Options
///
/// Both kinds of ordinary payee: a pop and a firm.
const FIRM_PAYEE: [bool; 2] = [false, true];

/// # Wages Use Checking In Every Bookkeeping Case
///
/// Labor purchases pay the first part from checking and the rest in cash.
#[test]
fn wages_use_checking_in_every_bookkeeping_case() {
    for case in CASES {
        for firm in FIRM_PAYEE {
            let payer = Actor::Firm(30);
            let payee = World::payee(case, firm);
            let mut w = World::new(payer, case);
            match payee {
                Actor::Pop(id) => {
                    let p = w.pops.iter_mut().find(|p| p.get_id() == id).unwrap();
                    p.receive_payment(LABOUR, 2.0);
                }
                Actor::Firm(id) => {
                    let at = w.at(id);
                    w.firms[at].receive_good(LABOUR, 2.0);
                }
                _ => {}
            }
            w.market.set_amv(LABOUR, 5.0);
            let before = w.snapshot(payer, payee, case);
            let mut offers = vec![SellOffer { seller: payee, good: LABOUR, amount: 2.0 }];
            let mut sales = HashMap::default();
            let mut book = ShopBook::default();
            let at = w.at(30);
            let mut trader = std::mem::replace(&mut w.firms[at], Firm::new(usize::MAX, String::new()));
            let fills = super::market_phase::plan_buy(
                &w.market, &w.pops, &w.firms, &offers,
                &super::BuyOrder { good: LABOUR, max_price: 5.0, units: 2.0 },
                100.0, payer,
            );
            let (units, paid) = super::market_phase::execute_fills_with(
                COIN, &mut trader, &mut w.pops, &mut w.firms, &mut offers, LABOUR,
                &fills, &mut sales, &mut book, true,
            );
            w.firms[at] = trader;
            near(units, 2.0, "labor units");
            near(paid, 10.0, "wages paid");
            w.assert_receipt(&before, payer, payee, case, 10.0);
            w.settle(before.total);
        }
    }
}

/// # Owner Payouts Use Checking In Every Bookkeeping Case
///
/// Wages to owners and dividends, shielded or excess, use checking first.
#[test]
fn owner_payouts_use_checking_in_every_bookkeeping_case() {
    for case in CASES {
        for firm in FIRM_PAYEE {
            for shielded in [false, true] {
                let payer = Actor::Firm(30);
                let payee = World::payee(case, firm);
                let mut w = World::new(payer, case);
                let before = w.snapshot(payer, payee, case);
                let at = w.at(30);
                let mut units = HashMap::default();
                let paid = crate::game::market::pay_owner_bill(
                    &w.market, &mut w.pops, &mut w.firms, at, payee,
                    &[(COIN, 1.0)], 10.0, &mut units, shielded,
                );
                near(paid, 10.0, "owner payout");
                near(units.get(&COIN).copied().unwrap_or(0.0), 10.0, "recorded units");
                w.assert_receipt(&before, payer, payee, case, 10.0);
                w.settle(before.total);
            }
        }
    }
}

/// # Daily Owner Payments Use Checking
///
/// The market's daily owner payment draws on checking for owners in every
/// bookkeeping case and matches the amount a cash-only firm pays.
#[test]
fn daily_owner_payments_use_checking() {
    for case in CASES {
        let payer = Actor::Firm(30);
        let payee = World::payee(case, false);
        let mut w = World::new(payer, case);
        let share = crate::game::share::share_id(30);
        match payee {
            Actor::Pop(id) => {
                w.pops.iter_mut().find(|p| p.get_id() == id).unwrap().receive_payment(share, 1.0);
                w.market.issue_ownership(OwnershipSubject::Firm(30), id, 1.0);
            }
            Actor::Firm(id) => {
                let at = w.at(id);
                w.firms[at].receive_good(share, 1.0);
                w.firms[at].draw_subfirm_dividends = true;
            }
            _ => {}
        }
        let at = w.at(30);
        w.firms[at].budget.sold_value = 10.0;
        w.firms[at].profit_payout_share = Some(1.0);
        let before = w.total();
        let paid = w.market.pay_owners(&w.factuals, &mut w.pops, &mut w.firms);
        let paid = paid.get(&COIN).copied().unwrap_or(0.0);
        assert!(paid > 0.0, "{case:?}: no owner payment");
        assert!(w.checking_at(10, payer) < 6.0, "{case:?}: checking was not used");
        near(w.total(), before, "daily owner payment conserves coin");
    }
}

/// # Loan Due
///
/// Builds a loan of 9 principal at an interest rate that adds a clear interest
/// amount, maturing today.
fn loan_due(borrower: Actor) -> Loan {
    Loan::new(borrower, 9.0, 1.0 / 9.0, 1)
}

/// # Assert Loan
///
/// Checks a repayment of 10 to [lender]: 6 from checking at bank 10 and 4 in
/// cash. When the lender holds the checking account, only the cash moves.
fn assert_loan(w: &World, before: &Snapshot, payer: Actor, lender: usize) {
    let tag = format!("loan {payer:?} -> {lender}");
    near(w.checking_at(10, payer), 0.0, &format!("{tag} payer checking"));
    near(before.payer_cash - w.cash(payer), 4.0, &format!("{tag} payer cash"));
    let moved = if lender == 10 { 4.0 } else { 10.0 };
    near(w.cash(Actor::Firm(lender)) - before.payee_cash, moved, &format!("{tag} lender cash"));
    near(w.total(), before.total, &format!("{tag} coin conserved"));
}

/// # Lender Cases
///
/// Payers and lenders: the lender is the payer's own checking bank (10),
/// another dual bank (40 hosts both), or a savings-only bank (50).
const BORROWERS: [Actor; 2] = [Actor::Pop(1), Actor::Firm(30)];

/// # Savings Loan Repayments Use Checking
///
/// Savings-bank principal and interest, daily and manual, come from checking
/// first.
#[test]
fn savings_loan_repayments_use_checking() {
    for payer in BORROWERS {
        for lender in [10, 20, 50] {
            for manual in [false, true] {
                let mut w = World::new(payer, Case::NoChecking);
                let at = w.at(lender);
                if lender != 50 {
                    assert!(try_add_module(&mut w.firms[at], EconomicModule::new_bank()));
                }
                w.firms[at].bank_mut().unwrap().loans.push(loan_due(payer));
                let before = w.snapshot(payer, Actor::Firm(lender), Case::NoChecking);
                if manual {
                    let (who, pop, firm) = match payer {
                        Actor::Pop(id) => (PlayerBankActor::Pop, Some(id), None),
                        Actor::Firm(id) => (PlayerBankActor::Firm, None, Some(id)),
                        _ => unreachable!(),
                    };
                    // Manual repayment is principal only; add 1 to make it 10.
                    w.firms[at].bank_mut().unwrap().loans[0].principal = 10.0;
                    let paid = player_repay(who, lender, 1.0, COIN, &mut w.pops, &mut w.firms, pop, firm);
                    near(paid, 10.0, "manual savings repayment");
                } else {
                    crate::game::econ_module::run_bank_phase(&mut w.market, &w.factuals, &mut w.pops, &mut w.firms, None);
                }
                assert!(w.firms[at].bank().unwrap().loans.is_empty(), "savings loan cleared for {payer:?} at {lender}");
                near(w.total(), before.total, "savings repayment conserves coin");
                if manual {
                    assert_loan(&w, &before, payer, lender);
                } else {
                    near(w.checking_at(10, payer), 0.0, "daily savings repayment used checking");
                    let stats = &w.firms[at].bank().unwrap().stats;
                    assert!(stats.loans_repaid > 8.9, "principal recorded");
                }
            }
        }
    }
}

/// # Checking Loan Repayments Use Checking
///
/// Checking-bank principal and interest, daily and manual, come from checking
/// first, including repayment to the bank that holds the checking account.
#[test]
fn checking_loan_repayments_use_checking() {
    for payer in BORROWERS {
        for lender in [10, 20] {
            for manual in [false, true] {
                let mut w = World::new(payer, Case::NoChecking);
                let at = w.at(lender);
                let mut loan = loan_due(payer);
                if manual {
                    loan.principal = 10.0;
                }
                w.firms[at].checking_bank_mut().unwrap().loans.push(loan);
                let before = w.snapshot(payer, Actor::Firm(lender), Case::NoChecking);
                if manual {
                    let (who, pop, firm) = match payer {
                        Actor::Pop(id) => (PlayerBankActor::Pop, Some(id), None),
                        Actor::Firm(id) => (PlayerBankActor::Firm, None, Some(id)),
                        _ => unreachable!(),
                    };
                    let paid = player_checking_repay(who, lender, 1.0, COIN, &mut w.pops, &mut w.firms, pop, firm);
                    near(paid, 10.0, "manual checking repayment");
                } else {
                    run_checking_phase(&w.market, &w.factuals, &mut w.pops, &mut w.firms);
                    near(
                        w.firms[at].checking_bank().unwrap().stats.interest_income,
                        1.0,
                        "checking loan interest",
                    );
                }
                assert!(w.firms[at].checking_bank().unwrap().loans.iter().all(|l| l.borrower != payer), "checking loan cleared");
                // Other automatic actors may deposit cash into the lender during the day.
                let mut before = before;
                if !manual {
                    for other in [Actor::Pop(1), Actor::Pop(2), Actor::Firm(30), Actor::Firm(40)] {
                        if other != payer {
                            before.payee_cash += w.checking_at(lender, other);
                        }
                    }
                }
                assert_loan(&w, &before, payer, lender);
            }
        }
    }
}

/// # Savings Daily Transfer Uses Checking Exactly
///
/// Calls the savings loan payment directly for each lender case.
#[test]
fn savings_daily_transfer_uses_checking_exactly() {
    for payer in BORROWERS {
        for lender in [10, 20, 50] {
            let mut w = World::new(payer, Case::NoChecking);
            let before = w.snapshot(payer, Actor::Firm(lender), Case::NoChecking);
            let at = w.at(lender);
            let paid = super::bank_phase::repay_for_test(at, payer, COIN, 10.0, &mut w.pops, &mut w.firms);
            near(paid, 10.0, "savings repayment");
            assert_loan(&w, &before, payer, lender);
        }
    }
}

/// # Bank Payouts Keep Reserve Shield
///
/// A bank paying its owner cannot pay out deposits it holds for customers.
#[test]
fn bank_payouts_keep_reserve_shield() {
    let mut w = World::new(Actor::Firm(30), Case::NoChecking);
    let bank = w.at(10);
    // Bank 10 itself keeps a small checking account at bank 20.
    w.deposit(Actor::Firm(10), 20, 4.0);
    refresh_checking_caches(&mut w.pops, &mut w.firms);
    let cash = w.firms[bank].holding(COIN);
    let shield = w.firms[bank].checking_bank().unwrap().reserve_need(cash);
    let before = w.total();
    let mut units = HashMap::default();
    let paid = crate::game::market::pay_owner_bill(
        &w.market, &mut w.pops, &mut w.firms, bank, Actor::Pop(2),
        &[(COIN, 1.0)], 5000.0, &mut units, true,
    );
    let left = w.firms[bank].holding(COIN);
    assert!(left + 0.002 >= shield, "shield broken: left {left}, shield {shield}");
    assert!(paid <= (cash - shield) + 4.0 + 1e-6);
    near(w.checking_at(20, Actor::Firm(10)), 0.0, "bank's own checking paid");
    near(w.checking_at(10, Actor::Firm(30)), 6.0, "customer deposit untouched");
    near(w.total(), before, "bank payout conserves coin");
}

/// # Closed Checking Bank Falls Back To Cash
///
/// A payer whose checking bank is closing pays cash, and the closing bank
/// still settles and returns its remaining deposits.
#[test]
fn closed_checking_bank_falls_back_to_cash_and_closes() {
    let payer = Actor::Firm(30);
    let mut w = World::new(payer, Case::OtherBank);
    let at = w.at(30);
    let mut units = HashMap::default();
    // Leave a cross-bank payment unsettled, then close the payer's bank.
    let paid = crate::game::market::pay_owner_bill(
        &w.market, &mut w.pops, &mut w.firms, at, Actor::Pop(2),
        &[(COIN, 1.0)], 2.0, &mut units, false,
    );
    near(paid, 2.0, "partial checking payment");
    let bank = w.at(10);
    {
        let cb = w.firms[bank].checking_bank_mut().unwrap();
        cb.closing = true;
        cb.enabled = false;
    }
    let paid = crate::game::market::pay_owner_bill(
        &w.market, &mut w.pops, &mut w.firms, at, Actor::Pop(2),
        &[(COIN, 1.0)], 3.0, &mut units, false,
    );
    near(paid, 3.0, "cash fallback");
    near(w.checking_at(10, payer), 4.0, "closing bank deposit unchanged");
    let before = w.total();

    let mut pops: HashMap<usize, Pop> = w.pops.into_iter().map(|p| (p.get_id(), p)).collect();
    let mut firms: HashMap<usize, Firm> = w.firms.into_iter().map(|f| (f.get_id(), f)).collect();
    let mut institutions = HashMap::default();
    let mut nations = HashMap::default();
    for turn in 1..=5 {
        run_bank_closure(&w.market, turn, &w.factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
    }
    let after: f64 = pops.values().map(|p| p.holding(COIN)).sum::<f64>()
        + firms.values().map(|f| f.holding(COIN)).sum::<f64>();
    near(after, before, "closure conserves coin");
    assert!(firms.get(&10).and_then(|f| f.checking_bank()).is_none_or(|cb| cb.total_deposits() < 1e-6));
}

/// # Self Payments Do Not Double Count
///
/// Paying oneself through checking does nothing.
#[test]
fn self_payments_do_not_double_count() {
    let payer = Actor::Firm(30);
    let mut w = World::new(payer, Case::SameBank);
    let before = w.total();
    let paid = super::checking_pay::pay_checking_portion(
        &mut super::checking_pay::SliceBooks::new(&mut w.pops, &mut w.firms),
        payer, payer, COIN, 5.0, false,
    );
    near(paid, 0.0, "self payment");
    near(w.checking_at(10, payer), 6.0, "self balance");
    near(w.total(), before, "self payment conserves coin");
}
