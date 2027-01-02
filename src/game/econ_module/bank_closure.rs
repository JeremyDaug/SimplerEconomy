//! Orderly savings-bank closure: sell loans, repay deposits, then close.

use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::econ_module::{Bank, EconomicModule, BANK_MIN_AMOUNT};
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::pop::Pop;
use crate::game::institution::Institution;
use crate::game::nation::Nation;
use crate::game::factuals::Factuals;

/// Starts closure on banks that should wind down and still have accounts,
/// then advances every closing bank by one day.
pub fn run_bank_closure(
    market: &Market,
    turn: u64,
    factuals: &Factuals,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
    institutions: &mut HashMap<usize, Institution>,
    nations: &mut HashMap<usize, Nation>,
) {
    let Some(coin) = market.principal() else { return };
    let mut ids: Vec<usize> = firms.keys().copied().collect();
    ids.sort_unstable();
    for id in &ids {
        let Some(firm) = firms.get_mut(id) else { continue };
        let dead = firm.is_dead();
        // Review closes empty banks without knowing the day; stamp that day now.
        if firm.bank().is_some_and(|b| b.closed_on == Some(u64::MAX)) {
            let cash = firm.holding(coin);
            if let Some(bank) = firm.bank_mut() {
                bank.closed_on = Some(turn);
            }
            // The former shield of an empty bank.
            let shield = Bank::new().reserve_need(cash);
            let stored = firm.property.get(&coin).map(|r| r.reserve).unwrap_or(0.0);
            free_bank_reserve(firm, coin, shield);
            let others = firm.econ_reserve_need(market, factuals);
            if let Some(row) = firm.property.get_mut(&coin) {
                row.reserve = row.reserve.max(stored.min(others));
            }
        }
        let expired = firm.bank().is_some_and(|b| {
            b.is_closed() && b.closed_on.is_some_and(|d| turn.saturating_sub(d) >= CLOSED_BANK_GRACE_DAYS)
        });
        if expired {
            firm.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(b) if b.is_closed()));
            if !host_survives(firm) {
                firm.dead = true;
            }
            continue;
        }
        let Some(bank) = firm.bank_mut() else { continue };
        if bank.closing || bank.is_closed() {
            continue;
        }
        let books = bank.total_deposits() >= BANK_MIN_AMOUNT || !bank.loans.is_empty() || bank.total_pending_withdrawals() > BANK_MIN_AMOUNT;
        if books && (bank.should_close() || dead || bank.drop_requested) {
            bank.closing = true;
            bank.enabled = false;
            bank.closing_days = 0;
        }
    }
    for id in ids {
        let closing = firms.get(&id).and_then(|f| f.bank()).is_some_and(|b| b.closing);
        if !closing {
            continue;
        }
        if transfer_to_group_bank(coin, id, market, firms) {
            continue;
        }
        step_closure(coin, turn, id, market, factuals, pops, firms, institutions, nations);
    }
}

fn step_closure(
    coin: usize,
    turn: u64,
    id: usize,
    market: &Market,
    factuals: &Factuals,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
    institutions: &mut HashMap<usize, Institution>,
    nations: &mut HashMap<usize, Nation>,
) {
    let cfg = &factuals.config.finance;
    let window = cfg.failed_bank_loan_sale_days.max(1);
    if let Some(bank) = firms.get_mut(&id).and_then(|f| f.bank_mut()) {
        if bank.closure_step_turn == turn {
            return;
        }
        bank.closure_step_turn = turn;
        bank.closing_days = bank.closing_days.saturating_add(1);
        bank.enabled = false;
    }
    let days = firms.get(&id).and_then(|f| f.bank()).map(|b| b.closing_days).unwrap_or(0);
    let deeper = days > window;
    let forgive = days > window.saturating_mul(2);

    // Sell loans, defaulted and arrears first.
    sell_loans(coin, id, deeper, market, factuals, firms);

    if forgive {
        if let Some(bank) = firms.get_mut(&id).and_then(|f| f.bank_mut()) {
            if !bank.loans.is_empty() {
                bank.closure_note = "Unsold loans were forgiven.".into();
                bank.loans.clear();
            }
        }
    }

    let loans_left = firms.get(&id).and_then(|f| f.bank()).map(|b| !b.loans.is_empty()).unwrap_or(false);
    repay_deposits(coin, id, !loans_left || forgive, pops, firms, institutions, nations);

    let done = firms.get(&id).and_then(|f| f.bank()).is_some_and(|b| {
        b.loans.is_empty() && b.total_deposits() < BANK_MIN_AMOUNT && b.total_pending_withdrawals() <= BANK_MIN_AMOUNT
    });
    if done {
        finalize_closure(coin, turn, id, market, factuals, firms);
    }
}

/// Days a finalized closed bank stays on the bank list before it is removed.
pub const CLOSED_BANK_GRACE_DAYS: u64 = 30;

/// # Host Survives
///
/// Whether [firm] is alive and runs another active business besides its
/// bank. A share registry alone is not a business.
fn host_survives(firm: &Firm) -> bool {
    !firm.is_dead() && firm.econ_modules.iter().any(|m| match m {
        EconomicModule::Bank(_) | EconomicModule::ShareRegistry(_) => false,
        _ => m.is_active(),
    })
}

/// # Free Bank Reserve
///
/// Clears the earmark of a bank that stopped operating from [firm]'s coin,
/// leaving the coin itself where it is and preserving the reserve of the
/// firm's other modules. [shield] is the bank's former reserve.
pub(crate) fn free_bank_reserve(firm: &mut Firm, coin: usize, shield: f64) {
    if let Some(row) = firm.property.get_mut(&coin) {
        row.reserve = (row.reserve - shield.max(0.0)).max(0.0);
    }
}

/// # Finalize Closure
///
/// Finishes the closure of settled bank [id] on [turn]. A surviving host
/// releases the bank's reserve into its general cash. A dedicated bank
/// firm, or an already dead firm, is marked dead so firm liquidation pays
/// its owner and shareholders pro rata.
fn finalize_closure(coin: usize, turn: u64, id: usize, market: &Market, factuals: &Factuals, firms: &mut HashMap<usize, Firm>) {
    let Some(firm) = firms.get_mut(&id) else { return };
    let survives = host_survives(firm);
    let cash = firm.holding(coin);
    let shield = firm.bank().map(|b| b.reserve_need(cash)).unwrap_or(0.0);
    let drop = survives && firm.bank().is_some_and(|b| b.drop_requested);
    if drop {
        firm.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(_)));
    } else if let Some(bank) = firm.bank_mut() {
        bank.closing = false;
        bank.enabled = false;
        bank.closed_on = Some(turn);
        bank.deposits.clear();
        bank.pending_withdrawals.clear();
    }
    let previous = firm.property.get(&coin).map(|r| r.reserve).unwrap_or(0.0);
    free_bank_reserve(firm, coin, shield);
    let others = firm.econ_reserve_need(market, factuals);
    if let Some(row) = firm.property.get_mut(&coin) {
        row.reserve = row.reserve.max(previous.min(others));
    }
    if !survives {
        firm.dead = true;
    }
}

/// # Finish Removed Bank
///
/// Settles [firm] after its empty bank module was removed directly.
/// [shield] is the reserve that bank held before removal. A surviving host
/// gets the reserve back as general cash; a firm with no other business is
/// marked dead for liquidation to its owners and shareholders.
pub fn finish_removed_bank(firm: &mut Firm, coin: usize, shield: f64) {
    free_bank_reserve(firm, coin, shield);
    if !host_survives(firm) {
        firm.dead = true;
    }
}


fn sell_loans(
    coin: usize,
    seller_id: usize,
    deeper: bool,
    _market: &Market,
    factuals: &Factuals,
    firms: &mut HashMap<usize, Firm>,
) {
    let cfg = &factuals.config.finance;
    let mut order: Vec<usize> = {
        let Some(bank) = firms.get(&seller_id).and_then(|f| f.bank()) else { return };
        let mut idx: Vec<usize> = (0..bank.loans.len()).collect();
        idx.sort_by(|&a, &b| bank.loans[b].arrears.cmp(&bank.loans[a].arrears).then(a.cmp(&b)));
        idx
    };
    // Sell from the end so indices stay valid when removing.
    let mut sold_positions = Vec::new();
    for i in order.drain(..) {
        let Some(loan) = firms.get(&seller_id).and_then(|f| f.bank()).and_then(|b| b.loans.get(i)).cloned() else { continue };
        if loan.principal <= BANK_MIN_AMOUNT {
            sold_positions.push(i);
            continue;
        }
        let mut ratio = if loan.arrears > 0 { cfg.defaulted_loan_sale_ratio } else { cfg.performing_loan_sale_ratio };
        if deeper {
            ratio *= cfg.closing_deeper_discount_ratio.clamp(0.0, 1.0);
        }
        let price = (loan.principal.max(0.0) * ratio.max(0.0)).max(0.0);
        let mut buyers: Vec<usize> = firms.iter().filter_map(|(&bid, f)| {
            if bid == seller_id || f.is_dead() {
                return None;
            }
            let bank = f.bank()?;
            if bank.closing || !bank.enabled {
                return None;
            }
            let cash = f.holding(coin);
            let spare = cash - bank.reserve_need(cash);
            if spare + 1e-9 >= price && price >= 0.0 {
                Some(bid)
            } else {
                None
            }
        }).collect();
        buyers.sort_unstable();
        let Some(buyer_id) = buyers.first().copied() else { continue };
        if price > 0.0 {
            let paid = firms.get_mut(&buyer_id).map(|f| f.release_good(coin, price)).unwrap_or(0.0);
            if paid + 1e-9 < price {
                if paid > 0.0 {
                    if let Some(b) = firms.get_mut(&buyer_id) { b.receive_good(coin, paid); }
                }
                continue;
            }
            if let Some(s) = firms.get_mut(&seller_id) {
                s.receive_good(coin, paid);
            }
        }
        if let Some(buyer) = firms.get_mut(&buyer_id).and_then(|f| f.bank_mut()) {
            buyer.loans.push(loan.clone());
        }
        sold_positions.push(i);
        if let Some(seller) = firms.get_mut(&seller_id).and_then(|f| f.bank_mut()) {
            seller.loans_sold += loan.principal.max(0.0);
        }
    }
    if let Some(bank) = firms.get_mut(&seller_id).and_then(|f| f.bank_mut()) {
        sold_positions.sort_unstable();
        sold_positions.dedup();
        for i in sold_positions.into_iter().rev() {
            if i < bank.loans.len() {
                bank.loans.remove(i);
            }
        }
    }
}

fn repay_deposits(
    coin: usize,
    id: usize,
    allow_haircut: bool,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
    institutions: &mut HashMap<usize, Institution>,
    nations: &mut HashMap<usize, Nation>,
) {
    let deposits: Vec<(Actor, f64)> = firms.get(&id).and_then(|f| f.bank()).map(|b| {
        b.deposits.iter().map(|(&a, &v)| (a, v.max(0.0))).filter(|(_, v)| *v > 0.0).collect()
    }).unwrap_or_default();
    let total: f64 = deposits.iter().map(|(_, v)| *v).sum();
    if total <= BANK_MIN_AMOUNT {
        if let Some(bank) = firms.get_mut(&id).and_then(|f| f.bank_mut()) {
            bank.deposits.clear();
            bank.pending_withdrawals.clear();
        }
        return;
    }
    let cash = firms.get(&id).map(|f| f.holding(coin)).unwrap_or(0.0);
    if cash + 1e-9 < total && !allow_haircut {
        return;
    }
    let ratio = if total > 0.0 { (cash / total).min(1.0) } else { 1.0 };
    let player_note;
    let mut paid_total = 0.0;
    for (actor, bal) in deposits {
        let want = bal * ratio;
        if want <= 0.0 {
            continue;
        }
        let paid = firms.get_mut(&id).map(|f| f.release_good(coin, want)).unwrap_or(0.0);
        if paid <= 0.0 {
            continue;
        }
        paid_total += paid;
        match actor {
            Actor::Pop(pid) => { if let Some(p) = pops.get_mut(&pid) { p.receive_payment(coin, paid); } }
            Actor::Firm(fid) => { if let Some(f) = firms.get_mut(&fid) { f.receive_good(coin, paid); } }
            Actor::Institution(iid) => { if let Some(inst) = institutions.get_mut(&iid) { inst.receive(coin, paid); } }
            Actor::Nation(nid) => { if let Some(n) = nations.get_mut(&nid) { n.receive(coin, paid); } }
        }
    }
    player_note = if ratio < 1.0 - 1e-9 {
        format!("Deposits repaid at {:.1}% of face value.", ratio * 100.0)
    } else {
        "Deposits repaid in full.".to_string()
    };
    if let Some(bank) = firms.get_mut(&id).and_then(|f| f.bank_mut()) {
        bank.deposits_repaid += paid_total;
        bank.haircut = (1.0 - ratio).max(0.0);
        bank.closure_note = player_note;
        bank.deposits.clear();
        bank.pending_withdrawals.clear();
    }
}


fn group_members(id: usize, market: &Market, firms: &HashMap<usize, Firm>) -> Vec<usize> {
    let graph = &market.ownership_graph;
    let mut ids = std::collections::BTreeSet::new();
    for (parent, _, _) in graph.parents_of(id) {
        ids.insert(parent);
        for (sib, _, _) in graph.children_of(parent) {
            if sib != id {
                ids.insert(sib);
            }
        }
    }
    for (child, _, _) in graph.children_of(id) {
        ids.insert(child);
    }
    ids.into_iter().filter(|other| firms.get(other).is_some_and(|f| !f.is_dead())).collect()
}

/// Moves a closing bank's books at par into the healthiest bank in its ownership group.
fn transfer_to_group_bank(
    coin: usize,
    id: usize,
    market: &Market,
    firms: &mut HashMap<usize, Firm>,
) -> bool {
    let members = group_members(id, market, firms);
    let mut best: Option<(usize, f64)> = None;
    for other in members {
        let Some(firm) = firms.get(&other) else { continue };
        let Some(bank) = firm.bank() else { continue };
        if bank.closing || !bank.enabled {
            continue;
        }
        let score = bank.equity(firm.holding(coin), 0.0) - bank.arrears_share() * bank.total_loans();
        if best.is_none_or(|(_, s)| score > s) {
            best = Some((other, score));
        }
    }
    let Some((target, _)) = best else { return false };
    let cash = firms.get(&id).map(|f| f.holding(coin)).unwrap_or(0.0);
    let deposits = firms.get(&id).and_then(|f| f.bank()).map(|b| b.total_deposits()).unwrap_or(0.0);
    let host_continues = firms.get(&id).is_some_and(|f| !f.is_dead() && f.production_lines().next().is_some());
    let move_cash = if host_continues { cash.min(deposits.max(0.0)) } else { cash };
    if move_cash > 0.0 {
        let moved = firms.get_mut(&id).map(|f| f.release_good(coin, move_cash)).unwrap_or(0.0);
        if moved > 0.0 {
            if let Some(dst) = firms.get_mut(&target) {
                dst.receive_good(coin, moved);
            }
        }
    }
    let mut from = firms.remove(&id).unwrap();
    let mut to = firms.remove(&target).unwrap();
    let shield = from.bank().map(|b| b.reserve_need(from.holding(coin))).unwrap_or(0.0);
    merge_bank_books(&mut from, &mut to);
    if host_continues {
        // What the continuing host kept is now its general cash.
        free_bank_reserve(&mut from, coin, shield);
    }
    firms.insert(id, from);
    firms.insert(target, to);
    true
}

/// Moves a bank's books from [from] into [to] with no discount.
/// If [to] has no bank, it inherits the module.
pub fn merge_bank_books(from: &mut Firm, to: &mut Firm) {
    let Some(src) = from.bank().cloned() else { return };
    // A closed record must not absorb or block an operating bank being bought.
    if !src.is_closed() && to.bank().is_some_and(|b| b.is_closed()) {
        to.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(b) if b.is_closed()));
    }
    if to.bank().is_none() {
        from.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(_)));
        to.econ_modules.push(EconomicModule::Bank(src));
        return;
    }
    if let Some(dst) = to.bank_mut() {
        for (actor, amount) in src.deposits {
            *dst.deposits.entry(actor).or_insert(0.0) += amount;
        }
        for (actor, amount) in src.pending_withdrawals {
            *dst.pending_withdrawals.entry(actor).or_insert(0.0) += amount;
        }
        dst.loans.extend(src.loans);
    }
    from.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(_)));
}

/// Whether a dead firm still has a bank with accounts, so liquidation waits.
pub fn bank_closure_pending(firm: &Firm) -> bool {
    firm.bank().is_some_and(|b| {
        b.total_deposits() >= BANK_MIN_AMOUNT || !b.loans.is_empty() || b.total_pending_withdrawals() > BANK_MIN_AMOUNT
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::actor::Actor;
    use crate::game::econ_module::Loan;
    use crate::game::institution::Institution;
    use crate::game::nation::Nation;
    use crate::game::pop::Pop;

    const COIN: usize = 1;

    fn market() -> Market {
        let mut m = Market::new(1);
        m.currencies.push(COIN);
        m
    }

    fn bank_firm(id: usize, cash: f64) -> Firm {
        let mut f = Firm::new(id, format!("Bank {id}"));
        f.receive_good(COIN, cash);
        f.econ_modules.push(EconomicModule::Bank(Bank::new()));
        f
    }

    fn loan(borrower: usize, principal: f64, arrears: u32) -> Loan {
        let mut l = Loan::new(Actor::Pop(borrower), principal, 0.001, 30);
        l.arrears = arrears;
        l
    }

    fn coin_total(
        pops: &HashMap<usize, Pop>,
        firms: &HashMap<usize, Firm>,
        institutions: &HashMap<usize, Institution>,
        nations: &HashMap<usize, Nation>,
    ) -> f64 {
        let mut t = 0.0;
        for p in pops.values() { t += p.holding(COIN); }
        for f in firms.values() { t += f.holding(COIN); }
        for i in institutions.values() { t += i.holding(COIN); }
        for n in nations.values() { t += n.property.get(&COIN).copied().unwrap_or(0.0); }
        t
    }

    fn mark_closing(firm: &mut Firm) {
        let bank = firm.bank_mut().unwrap();
        bank.closing = true;
        bank.enabled = false;
    }

    #[test]
    fn closure_repays_deposits_in_full_and_conserves_coin() {
        let market = market();
        let factuals = Factuals::new();
        let mut pops = HashMap::default();
        pops.insert(1, Pop::new(1));
        let mut firms = HashMap::default();
        let mut bank = bank_firm(10, 100.0);
        bank.bank_mut().unwrap().deposits.insert(Actor::Pop(1), 40.0);
        bank.bank_mut().unwrap().pending_withdrawals.insert(Actor::Pop(1), 5.0);
        mark_closing(&mut bank);
        firms.insert(10, bank);
        let mut institutions = HashMap::default();
        let mut nations = HashMap::default();
        let before = coin_total(&pops, &firms, &institutions, &nations);
        run_bank_closure(&market, 1, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
        let after = coin_total(&pops, &firms, &institutions, &nations);
        assert!((before - after).abs() < 1e-6, "coin {before} -> {after}");
        assert!((pops[&1].holding(COIN) - 40.0).abs() < 1e-6);
        let settled = firms[&10].bank().expect("bank");
        assert!(!settled.closing);
        assert!(settled.total_deposits() < 1e-6 && settled.loans.is_empty());
        assert!(settled.closure_note.contains("full"));
    }

    #[test]
    fn closure_haircuts_deposits_when_cash_is_short() {
        let market = market();
        let factuals = Factuals::new();
        let mut pops = HashMap::default();
        pops.insert(1, Pop::new(1));
        pops.insert(2, Pop::new(2));
        let mut firms = HashMap::default();
        let mut bank = bank_firm(10, 30.0);
        bank.bank_mut().unwrap().deposits.insert(Actor::Pop(1), 40.0);
        bank.bank_mut().unwrap().deposits.insert(Actor::Pop(2), 20.0);
        mark_closing(&mut bank);
        firms.insert(10, bank);
        let mut institutions = HashMap::default();
        let mut nations = HashMap::default();
        let before = coin_total(&pops, &firms, &institutions, &nations);
        run_bank_closure(&market, 1, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
        let after = coin_total(&pops, &firms, &institutions, &nations);
        assert!((before - after).abs() < 1e-6);
        assert!((pops[&1].holding(COIN) - 20.0).abs() < 1e-6);
        assert!((pops[&2].holding(COIN) - 10.0).abs() < 1e-6);
        let settled = firms[&10].bank().expect("bank");
        assert!(!settled.closing && settled.deposits.is_empty());
        assert!(settled.haircut > 0.4);
    }

    #[test]
    fn closure_sells_loans_to_another_bank_on_same_terms() {
        let market = market();
        let factuals = Factuals::new();
        let mut pops = HashMap::default();
        pops.insert(1, Pop::new(1));
        pops.insert(3, Pop::new(3));
        let mut firms = HashMap::default();
        let mut seller = bank_firm(10, 10.0);
        seller.bank_mut().unwrap().loans.push(loan(3, 50.0, 0));
        seller.bank_mut().unwrap().deposits.insert(Actor::Pop(1), 40.0);
        mark_closing(&mut seller);
        let buyer = bank_firm(20, 200.0);
        firms.insert(10, seller);
        firms.insert(20, buyer);
        let mut institutions = HashMap::default();
        let mut nations = HashMap::default();
        let before = coin_total(&pops, &firms, &institutions, &nations);
        run_bank_closure(&market, 1, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
        let after = coin_total(&pops, &firms, &institutions, &nations);
        assert!((before - after).abs() < 1e-6, "coin {before} -> {after}");
        let bought = &firms[&20].bank().unwrap().loans;
        assert_eq!(bought.len(), 1);
        assert_eq!(bought[0].borrower, Actor::Pop(3));
        assert!((bought[0].principal - 50.0).abs() < 1e-6);
        assert!((bought[0].rate - 0.001).abs() < 1e-9);
        assert_eq!(bought[0].term_days, 30);
        // 90% of 50 = 45 paid by buyer, plus seller cash 10 covers 40 deposit.
        assert!((pops[&1].holding(COIN) - 40.0).abs() < 1e-6);
        let settled = firms[&10].bank().expect("bank");
        assert!(!settled.closing && settled.deposits.is_empty());
        assert!(settled.loans.is_empty());
    }

    #[test]
    fn closure_forgives_unsold_loans_after_two_windows() {
        let market = market();
        let factuals = Factuals::new();
        let mut pops = HashMap::default();
        pops.insert(3, Pop::new(3));
        let mut firms = HashMap::default();
        let mut seller = bank_firm(10, 5.0);
        seller.bank_mut().unwrap().loans.push(loan(3, 50.0, 4));
        mark_closing(&mut seller);
        firms.insert(10, seller);
        let mut institutions = HashMap::default();
        let mut nations = HashMap::default();
        let before = coin_total(&pops, &firms, &institutions, &nations);
        for day in 1..=11 {
            run_bank_closure(&market, day, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
        }
        let after = coin_total(&pops, &firms, &institutions, &nations);
        assert!((before - after).abs() < 1e-6);
        let settled = firms[&10].bank().expect("bank");
        assert!(settled.loans.is_empty(), "unsold loan should be forgiven");
        assert!(!settled.closing);
    }

    #[test]
    fn merge_moves_bank_books_without_discount_and_conserves_coin() {
        let mut from = bank_firm(10, 25.0);
        from.bank_mut().unwrap().deposits.insert(Actor::Pop(1), 12.0);
        from.bank_mut().unwrap().pending_withdrawals.insert(Actor::Pop(1), 2.0);
        from.bank_mut().unwrap().loans.push(loan(3, 18.0, 1));
        let mut to = bank_firm(20, 40.0);
        to.bank_mut().unwrap().deposits.insert(Actor::Pop(2), 7.0);
        let before = from.holding(COIN) + to.holding(COIN);
        merge_bank_books(&mut from, &mut to);
        let after = from.holding(COIN) + to.holding(COIN);
        assert!((before - after).abs() < 1e-9);
        assert!(from.bank().is_none());
        let bank = to.bank().unwrap();
        assert!((bank.deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0) - 12.0).abs() < 1e-9);
        assert!((bank.deposits.get(&Actor::Pop(2)).copied().unwrap_or(0.0) - 7.0).abs() < 1e-9);
        assert!((bank.pending_withdrawals.get(&Actor::Pop(1)).copied().unwrap_or(0.0) - 2.0).abs() < 1e-9);
        assert_eq!(bank.loans.len(), 1);
        assert!((bank.loans[0].principal - 18.0).abs() < 1e-9);
        assert_eq!(bank.loans[0].arrears, 1);

        let mut from = bank_firm(11, 8.0);
        from.bank_mut().unwrap().deposits.insert(Actor::Pop(4), 6.0);
        let mut heir = Firm::new(21, "Buyer".into());
        heir.receive_good(COIN, 3.0);
        merge_bank_books(&mut from, &mut heir);
        assert!(from.bank().is_none());
        assert!((heir.bank().unwrap().deposits.get(&Actor::Pop(4)).copied().unwrap_or(0.0) - 6.0).abs() < 1e-9);
    }

    #[test]
    fn dropping_a_live_host_bank_settles_books_before_removal_and_conserves_coin() {
        let market = market();
        let factuals = Factuals::new();
        let mut pops = HashMap::default();
        pops.insert(1, Pop::new(1));
        pops.insert(3, Pop::new(3));
        let mut firms = HashMap::default();
        let mut host = bank_firm(10, 80.0);
        // The host keeps another business, so only its bank module is dropped.
        host.add_production_line(crate::game::econ_module::ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        host.bank_mut().unwrap().deposits.insert(Actor::Pop(1), 30.0);
        host.bank_mut().unwrap().loans.push(loan(3, 20.0, 0));
        host.bank_mut().unwrap().drop_requested = true;
        host.bank_mut().unwrap().closing = true;
        host.bank_mut().unwrap().enabled = false;
        firms.insert(10, host);
        let buyer = bank_firm(20, 200.0);
        firms.insert(20, buyer);
        let mut institutions = HashMap::default();
        let mut nations = HashMap::default();
        let before = coin_total(&pops, &firms, &institutions, &nations);
        for day in 1..=12 {
            run_bank_closure(&market, day, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
            if let Some(bank) = firms[&10].bank() {
                assert!(bank.closing || (bank.total_deposits() < 1e-6 && bank.loans.is_empty()) || bank.drop_requested);
            }
        }
        let after = coin_total(&pops, &firms, &institutions, &nations);
        assert!((before - after).abs() < 1e-6, "coin {before} -> {after}");
        assert!(firms[&10].bank().is_none(), "dropped module must be removed only after settlement");
        assert!((pops[&1].holding(COIN) - 30.0).abs() < 1e-6);
    }

    #[test]
    fn group_bank_receives_closing_member_books_at_par_and_conserves_coin() {
        let mut market = market();
        let factuals = Factuals::new();
        let mut pops = HashMap::default();
        pops.insert(1, Pop::new(1));
        let mut parent = bank_firm(20, 100.0);
        let mut child = bank_firm(10, 40.0);
        child.bank_mut().unwrap().deposits.insert(Actor::Pop(1), 15.0);
        child.bank_mut().unwrap().loans.push(loan(1, 8.0, 0));
        child.bank_mut().unwrap().closing = true;
        child.bank_mut().unwrap().drop_requested = true;
        child.bank_mut().unwrap().enabled = false;
        let share = crate::game::share::share_id(10);
        parent.receive_good(share, 1.0);
        let mut firms = HashMap::default();
        firms.insert(10, child);
        firms.insert(20, parent);
        market.ownership_graph = crate::game::ownership_graph::OwnershipGraph::build_from_maps(&market, &pops, &firms);
        let mut institutions = HashMap::default();
        let mut nations = HashMap::default();
        let before = coin_total(&pops, &firms, &institutions, &nations);
        run_bank_closure(&market, 1, &factuals, &mut pops, &mut firms, &mut institutions, &mut nations);
        let after = coin_total(&pops, &firms, &institutions, &nations);
        assert!((before - after).abs() < 1e-6, "coin {before} -> {after}");
        assert!(firms[&10].bank().is_none());
        let bank = firms[&20].bank().unwrap();
        assert!((bank.deposits.get(&Actor::Pop(1)).copied().unwrap_or(0.0) - 15.0).abs() < 1e-6);
        assert_eq!(bank.loans.len(), 1);
        assert!((bank.loans[0].principal - 8.0).abs() < 1e-6);
        assert!((pops[&1].holding(COIN)).abs() < 1e-6, "depositor was not paid out; books moved");
    }

    #[test]
    fn firm_rejects_a_second_module_of_the_same_kind() {
        let mut firm = Firm::new(1, "mill".into());
        assert!(crate::game::econ_module::try_add_module(&mut firm, EconomicModule::Bank(Bank::new())));
        assert!(!crate::game::econ_module::try_add_module(&mut firm, EconomicModule::Bank(Bank::new())));
        let line = crate::game::econ_module::ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 };
        firm.add_production_line(line.clone());
        firm.add_production_line(line);
        assert_eq!(firm.production_lines().filter(|l| l.process == 4).count(), 1);
        let other = crate::game::econ_module::ProductionLine { process: 5, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 };
        firm.add_production_line(other);
        assert_eq!(firm.production_lines().count(), 2);
    }
}
