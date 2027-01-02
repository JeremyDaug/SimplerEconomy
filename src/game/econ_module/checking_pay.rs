//! Shared checking payment bookkeeping for purchases, wages, dividends and loans.
//!
//! Checking balances are claims on ordinary coin of the one currency.

use crate::game::actor::Actor;
use crate::game::firm::Firm;
use crate::game::pop::Pop;

use super::BANK_MIN_AMOUNT;

/// Access to the pops and firms involved in a checking payment.
pub(crate) trait CheckingBooks {
    /// # Get Firm
    ///
    /// Returns the firm with id [id], if this view holds it.
    fn get_firm(&self, id: usize) -> Option<&Firm>;
    /// # Get Firm Mut
    ///
    /// Returns a mutable firm with id [id], if this view holds it.
    fn get_firm_mut(&mut self, id: usize) -> Option<&mut Firm>;
    /// # Get Pop
    ///
    /// Returns the pop with id [id], if this view holds it.
    fn get_pop(&self, id: usize) -> Option<&Pop>;
    /// # Get Pop Mut
    ///
    /// Returns a mutable pop with id [id], if this view holds it.
    fn get_pop_mut(&mut self, id: usize) -> Option<&mut Pop>;
}

/// Pops and firm slices, including a firm temporarily taken out of its slice.
pub(crate) struct SliceBooks<'a> {
    pops: &'a mut [Pop],
    before: &'a mut [Firm],
    after: &'a mut [Firm],
    detached: Option<&'a mut Firm>,
}

impl<'a> SliceBooks<'a> {
    /// # New
    ///
    /// Builds a view over [pops] and [firms].
    pub(crate) fn new(pops: &'a mut [Pop], firms: &'a mut [Firm]) -> Self {
        Self { pops, before: firms, after: &mut [], detached: None }
    }

    /// # Split
    ///
    /// Builds a view over [pops] and the two sides of a split firm list.
    pub(crate) fn split(pops: &'a mut [Pop], before: &'a mut [Firm], after: &'a mut [Firm]) -> Self {
        Self { pops, before, after, detached: None }
    }

    /// # Detached
    ///
    /// Builds a view over [pops] and [firms] plus [detached], a firm that the
    /// caller took out of the list while it pays.
    pub(crate) fn detached(pops: &'a mut [Pop], firms: &'a mut [Firm], detached: &'a mut Firm) -> Self {
        Self { pops, before: firms, after: &mut [], detached: Some(detached) }
    }
}

impl CheckingBooks for SliceBooks<'_> {
    /// # Get Firm
    ///
    /// Returns the firm with id [id], or None.
    fn get_firm(&self, id: usize) -> Option<&Firm> {
        if self.detached.as_ref().is_some_and(|f| f.get_id() == id) {
            return self.detached.as_deref();
        }
        self.before.iter().find(|f| f.get_id() == id)
            .or_else(|| self.after.iter().find(|f| f.get_id() == id))
    }

    /// # Get Firm Mut
    ///
    /// Returns a mutable firm with id [id], or None.
    fn get_firm_mut(&mut self, id: usize) -> Option<&mut Firm> {
        if self.detached.as_ref().is_some_and(|f| f.get_id() == id) {
            return self.detached.as_deref_mut();
        }
        if let Some(pos) = self.before.iter().position(|f| f.get_id() == id) {
            return Some(&mut self.before[pos]);
        }
        self.after.iter_mut().find(|f| f.get_id() == id)
    }

    /// # Get Pop
    ///
    /// Returns the pop with id [id], or None.
    fn get_pop(&self, id: usize) -> Option<&Pop> {
        self.pops.iter().find(|p| p.get_id() == id)
    }

    /// # Get Pop Mut
    ///
    /// Returns a mutable pop with id [id], or None.
    fn get_pop_mut(&mut self, id: usize) -> Option<&mut Pop> {
        self.pops.iter_mut().find(|p| p.get_id() == id)
    }
}

/// Result of a checking payment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct CheckingPaid {
    /// Amount debited from the payer's checking account.
    pub paid: f64,
    /// Ordinary coin released by the payer's bank that the caller must hand
    /// to the payee as cash.
    pub cash: f64,
}

/// # Actor Checking Bank
///
/// Returns the primary checking bank cached on [actor], or None.
pub(crate) fn actor_checking_bank(books: &impl CheckingBooks, actor: Actor) -> Option<usize> {
    match actor {
        Actor::Pop(id) => books.get_pop(id).and_then(|p| p.checking_bank()),
        Actor::Firm(id) => books.get_firm(id).and_then(|f| f.checking_bank_account()),
        _ => None,
    }
}

/// # Set Actor Checking
///
/// Stores [bank] and [balance] as the checking cache of [actor].
fn set_actor_checking(books: &mut impl CheckingBooks, actor: Actor, bank: usize, balance: f64) {
    match actor {
        Actor::Pop(id) => {
            if let Some(p) = books.get_pop_mut(id) {
                p.set_checking_account(Some(bank), balance);
            }
        }
        Actor::Firm(id) => {
            if let Some(f) = books.get_firm_mut(id) {
                f.set_checking_account(Some(bank), balance);
            }
        }
        _ => {}
    }
}

/// # Transfer From Checking
///
/// Pays up to [want] of [currency] from [payer]'s primary checking account at
/// [payer_bank_id] to [payee]. Same-bank transfers debit and credit instantly;
/// cross-bank transfers credit instantly and record a daily net settlement
/// position. A payment to the payer's own bank only debits the deposit. Other
/// payments release ordinary coin from the paying bank for the caller to hand
/// to the payee; [to_lender] always routes a loan repayment into the lending
/// bank itself. Returns the paid amount and any released coin.
pub(crate) fn transfer_from_checking(
    books: &mut impl CheckingBooks,
    payer: Actor,
    payee: Actor,
    currency: usize,
    principal: Option<usize>,
    want: f64,
    payer_bank_id: usize,
    to_lender: bool,
) -> CheckingPaid {
    let none = CheckingPaid::default();
    if principal != Some(currency) || want <= 1e-9 {
        return none;
    }
    let Some(bal) = books.get_firm(payer_bank_id)
        .and_then(|f| f.checking_bank())
        .filter(|cb| cb.is_open_for_accounts())
        .map(|cb| cb.balance_of(payer))
    else {
        return none;
    };
    if bal <= 1e-9 {
        return none;
    }

    // Paying the checking bank host firm itself: debit deposit, coin stays in bank.
    if payee == Actor::Firm(payer_bank_id) {
        let pay = want.min(bal);
        if let Some(cb) = books.get_firm_mut(payer_bank_id).and_then(|f| f.checking_bank_mut()) {
            let debited = cb.debit_deposit(payer, pay);
            cb.transfers_today = cb.transfers_today.saturating_add(1);
            cb.transfer_volume_today += debited;
            return CheckingPaid { paid: debited, cash: 0.0 };
        }
        return none;
    }

    let payee_bank_id = if to_lender { None } else { actor_checking_bank(books, payee) };

    // Case 1: Same checking bank — instant book transfer, coin stays in bank.
    // Case 2: Another open checking bank — instant credit + daily net settlement position.
    if let Some(other_bank_id) = payee_bank_id {
        let same = other_bank_id == payer_bank_id;
        let other_open = same || books.get_firm(other_bank_id)
            .and_then(|f| f.checking_bank())
            .is_some_and(|cb| cb.is_open_for_accounts());
        if other_open {
            let pay = want.min(bal);
            let Some(cb) = books.get_firm_mut(payer_bank_id).and_then(|f| f.checking_bank_mut()) else {
                return none;
            };
            let debited = cb.debit_deposit(payer, pay);
            if same {
                cb.credit_deposit(payee, debited);
                cb.transfers_today = cb.transfers_today.saturating_add(1);
                cb.transfer_volume_today += debited;
            } else if debited > 0.0 {
                *cb.net_due.entry(other_bank_id).or_insert(0.0) += debited;
                cb.transfers_today = cb.transfers_today.saturating_add(1);
                cb.transfer_volume_today += debited;
                if let Some(other) = books.get_firm_mut(other_bank_id).and_then(|f| f.checking_bank_mut()) {
                    other.credit_deposit(payee, debited);
                    other.transfers_today = other.transfers_today.saturating_add(1);
                    other.transfer_volume_today += debited;
                }
            } else {
                return none;
            }
            let sbal = books.get_firm(other_bank_id)
                .and_then(|f| f.checking_bank())
                .map(|cb| cb.balance_of(payee))
                .unwrap_or(0.0);
            set_actor_checking(books, payee, other_bank_id, sbal);
            return CheckingPaid { paid: debited, cash: 0.0 };
        }
    }

    // Case 3: Recipient without checking — paying bank releases ordinary coin.
    let bank_cash = books.get_firm(payer_bank_id)
        .map(|f| f.holding(currency).max(0.0))
        .unwrap_or(0.0);
    let pay = want.min(bal).min(bank_cash);
    if pay <= 1e-9 {
        return none;
    }
    let moved = if let Some(payer_bank) = books.get_firm_mut(payer_bank_id) {
        let m = payer_bank.release_good(currency, pay);
        if m > 0.0 {
            if let Some(cb) = payer_bank.checking_bank_mut() {
                cb.debit_deposit(payer, m);
                cb.transfers_today = cb.transfers_today.saturating_add(1);
                cb.transfer_volume_today += m;
            }
        }
        m
    } else {
        0.0
    };
    CheckingPaid { paid: moved, cash: moved }
}

/// # Checking Spendable
///
/// Returns how much of [want] [payer] can pay to [payee] from its primary
/// checking account, without changing anything. [to_lender] marks a loan
/// repayment into the lending bank. Returns 0 when either actor is missing.
pub(crate) fn checking_spendable(
    books: &impl CheckingBooks,
    payer: Actor,
    payee: Actor,
    want: f64,
    coin: usize,
    to_lender: bool,
) -> f64 {
    if !(want.is_finite() && want > BANK_MIN_AMOUNT) || payer == payee {
        return 0.0;
    }
    let payee_exists = match payee {
        Actor::Pop(id) => books.get_pop(id).is_some(),
        Actor::Firm(id) => books.get_firm(id).is_some_and(|f| !f.is_dead()),
        _ => false,
    };
    if !payee_exists {
        return 0.0;
    }
    let Some(bank_id) = actor_checking_bank(books, payer) else { return 0.0 };
    if payer == Actor::Firm(bank_id) {
        return 0.0;
    }
    let Some(bank_firm) = books.get_firm(bank_id).filter(|f| !f.is_dead()) else { return 0.0 };
    let Some(cb) = bank_firm.checking_bank().filter(|cb| cb.is_open_for_accounts()) else { return 0.0 };
    let mut pay = want.min(cb.balance_of(payer));
    let book_transfer = payee == Actor::Firm(bank_id)
        || (!to_lender && actor_checking_bank(books, payee).is_some_and(|id| {
            id == bank_id
                || books.get_firm(id).and_then(|f| f.checking_bank()).is_some_and(|b| b.is_open_for_accounts())
        }));
    if !book_transfer {
        pay = pay.min(bank_firm.holding(coin).max(0.0));
    }
    if pay > BANK_MIN_AMOUNT { pay } else { 0.0 }
}

/// # Pay Checking Portion
///
/// Pays up to [want] of [coin] from [payer]'s primary checking account to
/// [payee], credits any cash the paying bank releases, and updates the payer's
/// cache. The caller pays any remainder from the payer's own cash. [to_lender]
/// sends a loan repayment into the lending bank itself. Returns the amount
/// paid from checking.
pub(crate) fn pay_checking_portion(
    books: &mut impl CheckingBooks,
    payer: Actor,
    payee: Actor,
    coin: usize,
    want: f64,
    to_lender: bool,
) -> f64 {
    if checking_spendable(books, payer, payee, want, coin, to_lender) <= 0.0 {
        return 0.0;
    }
    let Some(bank_id) = actor_checking_bank(books, payer) else { return 0.0 };
    let result = transfer_from_checking(books, payer, payee, coin, Some(coin), want, bank_id, to_lender);
    if result.paid <= 0.0 {
        return 0.0;
    }
    if result.cash > 0.0 {
        match payee {
            Actor::Pop(id) => {
                if let Some(p) = books.get_pop_mut(id) {
                    p.receive_payment(coin, result.cash);
                }
            }
            Actor::Firm(id) => {
                if let Some(f) = books.get_firm_mut(id) {
                    f.receive_good(coin, result.cash);
                }
            }
            _ => {}
        }
    }
    let left = books.get_firm(bank_id)
        .and_then(|f| f.checking_bank())
        .map(|cb| cb.balance_of(payer))
        .unwrap_or(0.0);
    set_actor_checking(books, payer, bank_id, left);
    result.paid
}

/// # Is Wage Good
///
/// Whether buying [good] pays for work: time, a labor process output,
/// clerical work, or managerial work.
pub(crate) fn is_wage_good(factuals: &crate::game::factuals::Factuals, good: usize) -> bool {
    if good == crate::game::good::TIME {
        return true;
    }
    if factuals.get_good(good).is_some_and(|g| {
        matches!(g.name.as_str(), "clerical_work" | "managerial_work")
    }) {
        return true;
    }
    factuals.each_process().any(|p| p.is_labor() && p.outputs.iter().any(|o| o.good == good))
}
