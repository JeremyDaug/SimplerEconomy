//! Player savings-bank actions, and automatic or manual banking for the player.

use crate::game::actor::Actor;
use crate::game::econ_module::{Bank, Loan, LoanKind, BANK_MIN_AMOUNT};
use crate::game::firm::Firm;
use crate::game::pop::Pop;

/// Which player actor a banking action applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerBankActor {
    Pop,
    Firm,
}

/// Player banking choices. Automatic is the default and matches earlier
/// player banking, except that automatic banking avoids troubled banks.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerBanking {
    /// When true, the player pop and firm do not deposit, withdraw, borrow,
    /// or repay early on their own.
    pub manual: bool,
    /// Savings bank the player chose, if any.
    pub preferred_bank: Option<usize>,
    /// Checking bank the player chose, if any.
    pub preferred_checking_bank: Option<usize>,
    /// Player pop id, copied from the play state before the bank phase.
    pub pop: Option<usize>,
    /// Player firm id, copied from the play state before the bank phase.
    pub firm: Option<usize>,
}

impl Default for PlayerBanking {
    fn default() -> Self {
        Self { manual: false, preferred_bank: None, preferred_checking_bank: None, pop: None, firm: None }
    }
}

impl PlayerBanking {
    /// # Is Player Actor
    ///
    /// Whether [actor] is the player pop or the player firm.
    pub fn is_player_actor(&self, actor: Actor) -> bool {
        match actor {
            Actor::Pop(id) => self.pop == Some(id),
            Actor::Firm(id) => self.firm == Some(id),
            _ => false,
        }
    }

    /// # Skips Automatic Banking
    ///
    /// Whether [actor] is a player actor and manual banking is on.
    pub fn skips_automatic(&self, actor: Actor) -> bool {
        self.manual && self.is_player_actor(actor)
    }
}

/// # Troubled Savings Bank
///
/// Whether a savings bank is troubled: it is closed to new business, has
/// queued withdrawals, holds less cash than its required reserves, or has
/// an arrears share at or above [arrears_ratio].
pub fn is_troubled_savings_bank(bank: &Bank, cash: f64, arrears_ratio: f64) -> bool {
    if !bank.enabled {
        return true;
    }
    if bank.total_pending_withdrawals() > BANK_MIN_AMOUNT {
        return true;
    }
    if cash + BANK_MIN_AMOUNT < bank.required_reserves() {
        return true;
    }
    bank.arrears_share() + 1e-12 >= arrears_ratio.max(0.0) && bank.arrears_share() > 0.0
}

fn bank_of(firm: &Firm) -> Option<&Bank> {
    firm.bank()
}

/// # Apply Player Deposit
///
/// Moves up to [share] of the actor's coin into savings bank [bank_id].
/// [share] is a ratio of the actor's coin. Returns the coin deposited.
pub fn player_deposit(
    who: PlayerBankActor,
    bank_id: usize,
    share: f64,
    coin: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
    pop_id: Option<usize>,
    firm_id: Option<usize>,
) -> f64 {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let Some(bank_idx) = firms.iter().position(|f| f.id == bank_id && !f.is_dead() && f.bank().is_some()) else {
        return 0.0;
    };
    if !bank_of(&firms[bank_idx]).is_some_and(|b| b.enabled) {
        return 0.0;
    }
    let actor = match who {
        PlayerBankActor::Pop => {
            let Some(id) = pop_id else { return 0.0 };
            Actor::Pop(id)
        }
        PlayerBankActor::Firm => {
            let Some(id) = firm_id else { return 0.0 };
            if id == bank_id {
                return 0.0;
            }
            Actor::Firm(id)
        }
    };
    let available = match actor {
        Actor::Pop(id) => pops.iter().find(|p| p.id == id).map(|p| p.holding(coin)).unwrap_or(0.0),
        Actor::Firm(id) => firms.iter().find(|f| f.id == id && !f.is_dead()).map(|f| f.holding(coin)).unwrap_or(0.0),
        _ => 0.0,
    };
    let offer = available * share;
    if offer <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let moved = match actor {
        Actor::Pop(id) => {
            let Some(pop) = pops.iter_mut().find(|p| p.id == id) else { return 0.0 };
            let take = offer.min(pop.holding(coin)).max(0.0);
            pop.pay_out(coin, take);
            take
        }
        Actor::Firm(id) => {
            let Some(firm) = firms.iter_mut().find(|f| f.id == id && !f.is_dead()) else { return 0.0 };
            firm.release_good(coin, offer)
        }
        _ => 0.0,
    };
    if moved <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    firms[bank_idx].receive_good(coin, moved);
    if let Some(bank) = firms[bank_idx].bank_mut() {
        *bank.deposits.entry(actor).or_insert(0.0) += moved;
        bank.stats.deposits_received += moved;
    }
    moved
}

/// # Apply Player Withdrawal
///
/// Pays up to [share] of the actor's deposit at savings bank [bank_id],
/// limited by the bank's cash. [share] is a ratio of that deposit.
/// Returns the coin paid.
pub fn player_withdraw(
    who: PlayerBankActor,
    bank_id: usize,
    share: f64,
    coin: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
    pop_id: Option<usize>,
    firm_id: Option<usize>,
) -> f64 {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let actor = match who {
        PlayerBankActor::Pop => pop_id.map(Actor::Pop),
        PlayerBankActor::Firm => firm_id.map(Actor::Firm),
    };
    let Some(actor) = actor else { return 0.0 };
    let Some(bank_idx) = firms.iter().position(|f| f.id == bank_id && !f.is_dead()) else {
        return 0.0;
    };
    let balance = firms[bank_idx].bank().and_then(|b| b.deposits.get(&actor).copied()).unwrap_or(0.0);
    let want = balance * share;
    let cash = firms[bank_idx].holding(coin);
    let pay = want.min(cash);
    if pay <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let paid = firms[bank_idx].release_good(coin, pay);
    if paid <= 0.0 {
        return 0.0;
    }
    match actor {
        Actor::Pop(id) => {
            if let Some(pop) = pops.iter_mut().find(|p| p.id == id) {
                pop.receive_payment(coin, paid);
            }
        }
        Actor::Firm(id) => {
            if let Some(firm) = firms.iter_mut().find(|f| f.id == id) {
                firm.receive_good(coin, paid);
            }
        }
        _ => {}
    }
    if let Some(bank) = firms[bank_idx].bank_mut() {
        if let Some(bal) = bank.deposits.get_mut(&actor) {
            *bal = (*bal - paid).max(0.0);
        }
        if bank.deposits.get(&actor).copied().unwrap_or(0.0) <= BANK_MIN_AMOUNT {
            bank.deposits.remove(&actor);
        }
        bank.stats.withdrawals_paid += paid;
    }
    paid
}

/// # Player Loan Preview
///
/// Loan rate and the most coin savings bank [bank_id] can lend now.
/// Returns None when the bank is missing.
pub fn player_loan_preview(bank_id: usize, coin: usize, firms: &[Firm]) -> Option<(f64, f64)> {
    let firm = firms.iter().find(|f| f.id == bank_id && !f.is_dead())?;
    let bank = firm.bank()?;
    if !bank.enabled {
        return Some((bank.loan_rate, 0.0));
    }
    Some((bank.loan_rate, bank.lendable_cash(firm.holding(coin)) * bank.fulfillment))
}

/// # Apply Player Loan
///
/// Lends up to [share] of the bank's lendable cash to the player actor.
/// [share] is a ratio of that lendable cash. Returns the coin lent.
pub fn player_borrow(
    who: PlayerBankActor,
    bank_id: usize,
    share: f64,
    coin: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
    pop_id: Option<usize>,
    firm_id: Option<usize>,
) -> f64 {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let actor = match who {
        PlayerBankActor::Pop => pop_id.map(Actor::Pop),
        PlayerBankActor::Firm => firm_id.map(Actor::Firm),
    };
    let Some(actor) = actor else { return 0.0 };
    if matches!(actor, Actor::Firm(id) if id == bank_id) {
        return 0.0;
    }
    let Some(bank_idx) = firms.iter().position(|f| f.id == bank_id && !f.is_dead()) else {
        return 0.0;
    };
    let Some((rate, lendable, enabled)) = firms[bank_idx].bank().map(|b| {
        (b.loan_rate, b.lendable_cash(firms[bank_idx].holding(coin)) * b.fulfillment, b.enabled)
    }) else {
        return 0.0;
    };
    if !enabled {
        return 0.0;
    }
    let grant = lendable * share;
    if grant <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let paid = firms[bank_idx].release_good(coin, grant);
    if paid <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    match actor {
        Actor::Pop(id) => {
            if let Some(pop) = pops.iter_mut().find(|p| p.id == id) {
                pop.receive_payment(coin, paid);
            }
        }
        Actor::Firm(id) => {
            if let Some(firm) = firms.iter_mut().find(|f| f.id == id && !f.is_dead()) {
                firm.receive_good(coin, paid);
            }
        }
        _ => {}
    }
    if let Some(bank) = firms[bank_idx].bank_mut() {
        bank.loans.push(Loan::new(actor, paid, rate, crate::game::econ_module::LOAN_DEFAULT_TERM_DAYS));
        bank.stats.loans_originated += paid;
    }
    let _ = LoanKind::WorkingCapital;
    paid
}

/// # Apply Player Repayment
///
/// Repays up to [share] of the actor's loan principal at savings bank
/// [bank_id], limited by the actor's checking and coin, checking first. [share] is a ratio of that
/// principal. Returns the coin repaid.
pub fn player_repay(
    who: PlayerBankActor,
    bank_id: usize,
    share: f64,
    coin: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
    pop_id: Option<usize>,
    firm_id: Option<usize>,
) -> f64 {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let actor = match who {
        PlayerBankActor::Pop => pop_id.map(Actor::Pop),
        PlayerBankActor::Firm => firm_id.map(Actor::Firm),
    };
    let Some(actor) = actor else { return 0.0 };
    let Some(bank_idx) = firms.iter().position(|f| f.id == bank_id && !f.is_dead()) else {
        return 0.0;
    };
    let principal: f64 = firms[bank_idx]
        .bank()
        .map(|b| b.loans.iter().filter(|l| l.borrower == actor).map(|l| l.principal.max(0.0)).sum())
        .unwrap_or(0.0);
    let cash = match actor {
        Actor::Pop(id) => pops.iter().find(|p| p.id == id).map(|p| p.holding(coin)).unwrap_or(0.0),
        Actor::Firm(id) => firms.iter().find(|f| f.id == id).map(|f| f.holding(coin)).unwrap_or(0.0),
        _ => 0.0,
    };
    let checking_available = crate::game::econ_module::checking_pay::checking_spendable(
        &crate::game::econ_module::checking_pay::SliceBooks::new(pops, firms),
        actor, Actor::Firm(bank_id), principal * share, coin, true,
    );
    let want = (principal * share).min(cash + checking_available);
    if want <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let from_checking = crate::game::econ_module::checking_pay::pay_checking_portion(
        &mut crate::game::econ_module::checking_pay::SliceBooks::new(pops, firms),
        actor, Actor::Firm(bank_id), coin, want, true,
    );
    let cash_want = if from_checking > 0.0 { (want - from_checking).max(0.0).min(cash.max(0.0)) } else { want };
    let cash_paid = match actor {
        Actor::Pop(id) => {
            let Some(pop) = pops.iter_mut().find(|p| p.id == id) else { return 0.0 };
            let take = cash_want.min(pop.holding(coin)).max(0.0);
            pop.pay_out(coin, take);
            take
        }
        Actor::Firm(id) => {
            let Some(firm) = firms.iter_mut().find(|f| f.id == id) else { return 0.0 };
            firm.release_good(coin, cash_want)
        }
        _ => 0.0,
    };
    let paid = from_checking + cash_paid;
    if paid <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    firms[bank_idx].receive_good(coin, cash_paid);
    if let Some(bank) = firms[bank_idx].bank_mut() {
        let mut left = paid;
        for loan in bank.loans.iter_mut().filter(|l| l.borrower == actor) {
            if left <= BANK_MIN_AMOUNT {
                break;
            }
            let cut = loan.principal.min(left);
            loan.principal -= cut;
            left -= cut;
        }
        bank.loans.retain(|l| l.principal > BANK_MIN_AMOUNT);
        bank.stats.loans_repaid += paid;
        bank.stats.early_repayments += paid;
    }
    paid
}


/// # Player Checking Deposit
///
/// Moves up to [share] of the actor's coin into checking bank [bank_id].
/// Returns the coin deposited.
pub fn player_checking_deposit(
    who: PlayerBankActor,
    bank_id: usize,
    share: f64,
    coin: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
    pop_id: Option<usize>,
    firm_id: Option<usize>,
) -> f64 {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let Some(bank_idx) = firms.iter().position(|f| f.id == bank_id && !f.is_dead() && f.checking_bank().is_some()) else {
        return 0.0;
    };
    if !firms[bank_idx].checking_bank().is_some_and(|cb| cb.enabled && !cb.closing) {
        return 0.0;
    }
    let actor = match who {
        PlayerBankActor::Pop => {
            let Some(id) = pop_id else { return 0.0 };
            Actor::Pop(id)
        }
        PlayerBankActor::Firm => {
            let Some(id) = firm_id else { return 0.0 };
            if id == bank_id {
                return 0.0;
            }
            Actor::Firm(id)
        }
    };
    let available = match actor {
        Actor::Pop(id) => pops.iter().find(|p| p.id == id).map(|p| p.holding(coin)).unwrap_or(0.0),
        Actor::Firm(id) => firms.iter().find(|f| f.id == id && !f.is_dead()).map(|f| f.holding(coin)).unwrap_or(0.0),
        _ => 0.0,
    };
    let offer = available * share;
    if offer <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let moved = match actor {
        Actor::Pop(id) => {
            let Some(pop) = pops.iter_mut().find(|p| p.id == id) else { return 0.0 };
            let take = offer.min(pop.holding(coin)).max(0.0);
            pop.pay_out(coin, take);
            take
        }
        Actor::Firm(id) => {
            let Some(firm) = firms.iter_mut().find(|f| f.id == id && !f.is_dead()) else { return 0.0 };
            firm.release_good(coin, offer)
        }
        _ => 0.0,
    };
    if moved <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    firms[bank_idx].receive_good(coin, moved);
    if let Some(cb) = firms[bank_idx].checking_bank_mut() {
        cb.credit_deposit(actor, moved);
    }
    crate::game::econ_module::refresh_checking_caches(pops, firms);
    moved
}

/// # Player Checking Withdraw
///
/// Withdraws up to [share] of the actor's checking deposit at [bank_id] on
/// demand. Returns the coin received.
pub fn player_checking_withdraw(
    who: PlayerBankActor,
    bank_id: usize,
    share: f64,
    coin: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
    pop_id: Option<usize>,
    firm_id: Option<usize>,
) -> f64 {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let Some(bank_idx) = firms.iter().position(|f| f.id == bank_id && !f.is_dead() && f.checking_bank().is_some()) else {
        return 0.0;
    };
    let actor = match who {
        PlayerBankActor::Pop => {
            let Some(id) = pop_id else { return 0.0 };
            Actor::Pop(id)
        }
        PlayerBankActor::Firm => {
            let Some(id) = firm_id else { return 0.0 };
            Actor::Firm(id)
        }
    };
    let bal = firms[bank_idx].checking_bank().map(|cb| cb.balance_of(actor)).unwrap_or(0.0);
    let want = bal * share;
    let have = firms[bank_idx].holding(coin).max(0.0);
    // A closing bank keeps coin needed to destroy its created money.
    let protected = firms[bank_idx].checking_bank()
        .filter(|cb| cb.closing)
        .map(|cb| cb.get_fiduciary_outstanding())
        .unwrap_or(0.0);
    let take = want.min((have - protected).max(0.0));
    if take <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let moved = firms[bank_idx].release_good(coin, take);
    if moved <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    if let Some(cb) = firms[bank_idx].checking_bank_mut() {
        cb.debit_deposit(actor, moved);
    }
    match actor {
        Actor::Pop(id) => {
            if let Some(pop) = pops.iter_mut().find(|p| p.id == id) {
                pop.receive_payment(coin, moved);
            }
        }
        Actor::Firm(id) => {
            if let Some(firm) = firms.iter_mut().find(|f| f.id == id && !f.is_dead()) {
                firm.receive_good(coin, moved);
            }
        }
        _ => {}
    }
    crate::game::econ_module::refresh_checking_caches(pops, firms);
    moved
}

/// # Player Checking Borrow
///
/// Borrows up to [share] of checking bank [bank_id]'s free lendable coin
/// (non-fiduciary). Returns the coin borrowed.
pub fn player_checking_borrow(
    who: PlayerBankActor,
    bank_id: usize,
    share: f64,
    coin: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
    pop_id: Option<usize>,
    firm_id: Option<usize>,
) -> f64 {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let Some(bank_idx) = firms.iter().position(|f| f.id == bank_id && !f.is_dead() && f.checking_bank().is_some()) else {
        return 0.0;
    };
    let actor = match who {
        PlayerBankActor::Pop => {
            let Some(id) = pop_id else { return 0.0 };
            Actor::Pop(id)
        }
        PlayerBankActor::Firm => {
            let Some(id) = firm_id else { return 0.0 };
            if id == bank_id {
                return 0.0;
            }
            Actor::Firm(id)
        }
    };
    let cash = firms[bank_idx].holding(coin);
    let (lendable, rate) = match firms[bank_idx].checking_bank() {
        Some(cb) if cb.enabled && !cb.closing => (cb.lendable_cash(cash), cb.loan_rate),
        _ => return 0.0,
    };
    let want = lendable * share;
    if want <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let moved = firms[bank_idx].release_good(coin, want);
    if moved <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    match actor {
        Actor::Pop(id) => {
            if let Some(pop) = pops.iter_mut().find(|p| p.id == id) {
                pop.receive_payment(coin, moved);
            }
        }
        Actor::Firm(id) => {
            if let Some(firm) = firms.iter_mut().find(|f| f.id == id && !f.is_dead()) {
                firm.receive_good(coin, moved);
            }
        }
        _ => {}
    }
    if let Some(cb) = firms[bank_idx].checking_bank_mut() {
        let mut loan = Loan::new(actor, moved, rate, crate::game::econ_module::LOAN_DEFAULT_TERM_DAYS);
        loan.kind = LoanKind::WorkingCapital;
        cb.loans.push(loan);
    }
    moved
}

/// # Player Checking Repay
///
/// Repays up to [share] of the actor's loan principal at checking bank
/// [bank_id] from checking first, then coin on hand. Returns the coin repaid.
pub fn player_checking_repay(
    who: PlayerBankActor,
    bank_id: usize,
    share: f64,
    coin: usize,
    pops: &mut [Pop],
    firms: &mut [Firm],
    pop_id: Option<usize>,
    firm_id: Option<usize>,
) -> f64 {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let Some(bank_idx) = firms.iter().position(|f| f.id == bank_id && !f.is_dead() && f.checking_bank().is_some()) else {
        return 0.0;
    };
    let actor = match who {
        PlayerBankActor::Pop => {
            let Some(id) = pop_id else { return 0.0 };
            Actor::Pop(id)
        }
        PlayerBankActor::Firm => {
            let Some(id) = firm_id else { return 0.0 };
            if id == bank_id {
                return 0.0;
            }
            Actor::Firm(id)
        }
    };
    let owed: f64 = firms[bank_idx]
        .checking_bank()
        .map(|cb| cb.loans.iter().filter(|l| l.borrower == actor).map(|l| l.principal.max(0.0)).sum())
        .unwrap_or(0.0);
    let want = owed * share;
    if want <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    let from_checking = crate::game::econ_module::checking_pay::pay_checking_portion(
        &mut crate::game::econ_module::checking_pay::SliceBooks::new(pops, firms),
        actor, Actor::Firm(bank_id), coin, want, true,
    );
    let cash_want = if from_checking > 0.0 { (want - from_checking).max(0.0) } else { want };
    let cash_moved = match actor {
        Actor::Pop(id) => {
            let Some(pop) = pops.iter_mut().find(|p| p.id == id) else { return 0.0 };
            let take = cash_want.min(pop.holding(coin)).max(0.0);
            pop.pay_out(coin, take);
            take
        }
        Actor::Firm(id) => {
            let Some(firm) = firms.iter_mut().find(|f| f.id == id && !f.is_dead()) else { return 0.0 };
            firm.release_good(coin, cash_want)
        }
        _ => 0.0,
    };
    let moved = from_checking + cash_moved;
    if moved <= BANK_MIN_AMOUNT {
        return 0.0;
    }
    firms[bank_idx].receive_good(coin, cash_moved);
    if let Some(cb) = firms[bank_idx].checking_bank_mut() {
        let mut rem = moved;
        for loan in &mut cb.loans {
            if loan.borrower != actor || rem <= BANK_MIN_AMOUNT {
                continue;
            }
            let take = rem.min(loan.principal);
            loan.principal = (loan.principal - take).max(0.0);
            rem -= take;
        }
        cb.loans.retain(|l| l.principal >= BANK_MIN_AMOUNT);
    }
    moved
}
