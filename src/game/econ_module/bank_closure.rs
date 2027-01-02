//! Orderly savings-bank closure: sell loans, repay deposits, then close.

mod fiduciary;
#[cfg(test)]
mod fiduciary_tests;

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
) -> crate::game::ledger::FiduciaryFlows {
    let mut flows = crate::game::ledger::FiduciaryFlows::default();
    let Some(coin) = market.principal() else { return flows };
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
            b.is_closed() && b.get_fiduciary_outstanding() <= 0.0 && b.closed_on.is_some_and(|d| turn.saturating_sub(d) >= CLOSED_BANK_GRACE_DAYS)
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
        let books = bank.total_deposits() >= BANK_MIN_AMOUNT || !bank.loans.is_empty() || bank.total_pending_withdrawals() > BANK_MIN_AMOUNT || bank.get_fiduciary_outstanding() > 0.0;
        if books && (bank.should_close() || dead || bank.drop_requested) {
            bank.closing = true;
            bank.enabled = false;
            bank.closing_days = 0;
        }
    }
    for id in &ids {
        let Some(firm) = firms.get_mut(id) else { continue };
        let dead = firm.is_dead();
        // Review closes empty checking banks without knowing the day; stamp that day now.
        if firm.checking_bank().is_some_and(|cb| cb.closed_on == Some(u64::MAX)) {
            let cash = firm.holding(coin);
            if let Some(cb) = firm.checking_bank_mut() {
                cb.closed_on = Some(turn);
            }
            let shield = super::CheckingBank::new().reserve_need(cash);
            let stored = firm.property.get(&coin).map(|r| r.reserve).unwrap_or(0.0);
            free_bank_reserve(firm, coin, shield);
            let others = firm.econ_reserve_need(market, factuals);
            if let Some(row) = firm.property.get_mut(&coin) {
                row.reserve = row.reserve.max(stored.min(others));
            }
        }
        let expired = firm.checking_bank().is_some_and(|cb| {
            cb.is_closed() && !cb.has_outstanding_fiduciary() && (
                (cb.closed_on.is_some_and(|d| turn.saturating_sub(d) >= CLOSED_BANK_GRACE_DAYS))
                || (cb.drop_requested && host_survives_checking(firm))
            )
        });
        if expired {
            firm.econ_modules.retain(|m| !matches!(m, EconomicModule::CheckingBank(cb) if cb.is_closed()));
            if !host_survives_checking(firm) {
                firm.dead = true;
            }
            continue;
        }
        let Some(cb) = firm.checking_bank_mut() else { continue };
        if cb.closing || cb.is_closed() {
            continue;
        }
        if (cb.has_unsettled_obligations() || cb.has_outstanding_fiduciary()) && (cb.should_close() || dead || cb.drop_requested) {
            cb.closing = true;
            cb.enabled = false;
            cb.closing_days = 0;
        }
    }
    for id in ids {
        if firms.get(&id).and_then(|f| f.bank()).is_some_and(|b| b.closing) {
            if !transfer_to_group_bank(coin, id, market, firms) {
                let s_loss = step_closure(coin, turn, id, market, factuals, pops, firms, institutions, nations, &mut flows);
                flows.savings_deposit_losses += s_loss;
            }
        }
        if firms.get(&id).and_then(|f| f.checking_bank()).is_some_and(|cb| cb.closing) {
            if !transfer_to_group_checking_bank(coin, id, market, firms) {
                let cb_flows = step_checking_closure(coin, turn, id, market, factuals, pops, firms, institutions, nations);
                flows.add(cb_flows);
            }
        }
    }
    flows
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
    flows: &mut crate::game::ledger::FiduciaryFlows,
) -> f64 {
    let deposit_loss = 0.0;
    let cfg = &factuals.config.finance;
    let window = cfg.failed_bank_loan_sale_days.max(1);
    if let Some(bank) = firms.get_mut(&id).and_then(|f| f.bank_mut()) {
        if bank.closure_step_turn == turn {
            return deposit_loss;
        }
        bank.closure_step_turn = turn;
        bank.closing_days = bank.closing_days.saturating_add(1);
        bank.enabled = false;
    }
    let days = firms.get(&id).and_then(|f| f.bank()).map(|b| b.closing_days).unwrap_or(0);
    let deeper = days > window;
    let forgive = days > window.saturating_mul(2);

    // Sell loans, defaulted and arrears first.
    sell_loans(coin, id, deeper, market, factuals, firms, &mut flows.transferred_with_loans);

    if forgive {
        if let Some(bank) = firms.get_mut(&id).and_then(|f| f.bank_mut()) {
            if !bank.loans.is_empty() {
                bank.closure_note = "Unsold loans were forgiven.".into();
                bank.loans.clear();
            }
        }
    }

    let loans_left = firms.get(&id).and_then(|f| f.bank()).map(|b| !b.loans.is_empty()).unwrap_or(false);
    let fid = firms.get(&id).and_then(|f| f.bank()).map(|b| b.get_fiduciary_outstanding()).unwrap_or(0.0);
    if fid > 0.0 && !loans_left {
        // Retire acquired fiduciary credit before depositors, owners or the host are paid.
        let deposits = firms.get(&id).and_then(|f| f.bank()).map(|b| b.total_deposits()).unwrap_or(0.0);
        fiduciary::destroy_from_bank(coin, id, true, deposits, firms, &mut *flows);
        fiduciary::destroy_scattered(coin, turn, id, true, market, pops, firms, &mut *flows);
    }
    let fid_left = firms.get(&id).and_then(|f| f.bank()).map(|b| b.get_fiduciary_outstanding()).unwrap_or(0.0);
    if fid <= 0.0 || !loans_left {
        repay_deposits(coin, id, !loans_left || forgive, pops, firms, institutions, nations);
    }

    let done = fid_left <= 0.0 && firms.get(&id).and_then(|f| f.bank()).is_some_and(|b| {
        b.loans.is_empty() && b.total_deposits() < BANK_MIN_AMOUNT && b.total_pending_withdrawals() <= BANK_MIN_AMOUNT
    });
    if done {
        finalize_closure(coin, turn, id, market, factuals, firms);
    }
    deposit_loss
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

/// # Host Survives Checking Closure
///
/// Whether [firm] is alive and runs another active business besides its
/// checking bank, including an open savings bank. A share registry alone is
/// not a business.
fn host_survives_checking(firm: &Firm) -> bool {
    !firm.is_dead() && firm.econ_modules.iter().any(|m| match m {
        EconomicModule::CheckingBank(_) | EconomicModule::ShareRegistry(_) => false,
        EconomicModule::Bank(b) => !b.closing && m.is_active(),
        _ => m.is_active(),
    })
}

/// # Finalize Checking Closure
///
/// Finishes the closure of settled checking bank [id] on [turn]. A surviving
/// host releases the checking bank's reserve into its general cash. A firm
/// with no other business is marked dead so firm liquidation pays its owner
/// and shareholders pro rata.
fn finalize_checking_closure(coin: usize, turn: u64, id: usize, market: &Market, factuals: &Factuals, firms: &mut HashMap<usize, Firm>) {
    let Some(firm) = firms.get_mut(&id) else { return };
    if firm.checking_bank().is_some_and(|cb| cb.has_outstanding_fiduciary()) {
        return;
    }
    let survives = host_survives_checking(firm);
    let cash = firm.holding(coin);
    let shield = firm.checking_bank().map(|cb| cb.former_reserve_need(cash)).unwrap_or(0.0);
    let drop = survives && firm.checking_bank().is_some_and(|cb| cb.drop_requested && !cb.has_outstanding_fiduciary());
    if drop {
        firm.econ_modules.retain(|m| !matches!(m, EconomicModule::CheckingBank(_)));
    } else if let Some(cb) = firm.checking_bank_mut() {
        cb.closing = false;
        cb.enabled = false;
        cb.closed_on = Some(turn);
        cb.deposits.clear();
        cb.net_due.clear();
        cb.interbank_loans.clear();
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

/// # Finish Removed Checking Bank
///
/// Settles [firm] after its empty checking bank module was removed directly.
/// [shield] is the reserve that checking bank held before removal. A
/// surviving host gets the reserve back as general cash; a firm with no
/// other business is marked dead for liquidation to its owners.
pub fn finish_removed_checking_bank(firm: &mut Firm, coin: usize, shield: f64) {
    free_bank_reserve(firm, coin, shield);
    if !host_survives_checking(firm) {
        firm.dead = true;
    }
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
    if firm.bank().is_some_and(|b| b.get_fiduciary_outstanding() > 0.0) {
        return;
    }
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
    transferred: &mut f64,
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
        let Some(mut loan) = firms.get(&seller_id).and_then(|f| f.bank()).and_then(|b| b.loans.get(i)).cloned() else { continue };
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
        let carried = firms.get(&seller_id).and_then(|f| f.bank()).map(|b| {
            let total: f64 = b.loans.iter().enumerate()
                .filter(|(j, _)| !sold_positions.contains(j))
                .map(|(_, l)| l.principal.max(0.0)).sum();
            fiduciary::transfer_share(b.get_fiduciary_outstanding(), loan.principal.max(0.0), total)
        }).unwrap_or(0.0);
        if let Some(seller) = firms.get_mut(&seller_id).and_then(|f| f.bank_mut()) {
            seller.fiduciary_outstanding = (seller.fiduciary_outstanding - carried).max(0.0);
        }
        if carried > 0.0 || loan.transferred_fiduciary > 0.0 {
            loan.transferred_fiduciary = carried;
        }
        *transferred += carried;
        if let Some(buyer) = firms.get_mut(&buyer_id).and_then(|f| f.bank_mut()) {
            buyer.fiduciary_outstanding += carried;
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

/// # Transfer To Group Checking Bank
///
/// Moves a closing checking bank's books at par into the healthiest open
/// checking bank in its ownership group (parent, sibling, or child). Returns
/// whether a group transfer occurred.
fn transfer_to_group_checking_bank(
    coin: usize,
    id: usize,
    market: &Market,
    firms: &mut HashMap<usize, Firm>,
) -> bool {
    let members = group_members(id, market, firms);
    let mut best: Option<(usize, f64)> = None;
    for other in members {
        let Some(firm) = firms.get(&other) else { continue };
        let Some(cb) = firm.checking_bank() else { continue };
        if cb.closing || !cb.enabled {
            continue;
        }
        let score = cb.equity(firm.holding(coin)) - cb.arrears_share() * cb.total_loans();
        if best.is_none_or(|(_, s)| score > s) {
            best = Some((other, score));
        }
    }
    let Some((target, _)) = best else { return false };
    let cash = firms.get(&id).map(|f| f.holding(coin)).unwrap_or(0.0);
    let deposits = firms.get(&id).and_then(|f| f.checking_bank()).map(|cb| cb.total_deposits()).unwrap_or(0.0);
    let host_continues = firms.get(&id).is_some_and(|f| !f.is_dead() && (f.production_lines().next().is_some() || f.bank().is_some_and(|b| !b.is_closed())));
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
    let shield = from.checking_bank().map(|cb| cb.former_reserve_need(from.holding(coin))).unwrap_or(0.0);
    merge_checking_books(&mut from, &mut to);
    if host_continues {
        // What the continuing host kept is now its general cash.
        let previous = from.property.get(&coin).map(|r| r.reserve).unwrap_or(0.0);
        free_bank_reserve(&mut from, coin, shield);
        let remaining = from.holding(coin);
        let savings = from.bank().map(|b| b.reserve_need(remaining)).unwrap_or(0.0);
        if let Some(row) = from.property.get_mut(&coin) {
            row.reserve = row.reserve.max(previous.min(savings));
        }
    }
    firms.insert(id, from);
    firms.insert(target, to);
    true
}

/// # Step Checking Closure
///
/// Advances orderly closure of a checking bank by one day: settles interbank
/// obligations, sells loans, forgives unsold loans after two windows, repays
/// checking deposits pro rata from cash, then finalizes the closure.
fn step_checking_closure(
    coin: usize,
    turn: u64,
    id: usize,
    market: &Market,
    factuals: &Factuals,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
    institutions: &mut HashMap<usize, Institution>,
    nations: &mut HashMap<usize, Nation>,
) -> crate::game::ledger::FiduciaryFlows {
    let mut flows = crate::game::ledger::FiduciaryFlows::default();
    let cfg = &factuals.config.finance;
    let window = cfg.failed_bank_loan_sale_days.max(1);
    if let Some(cb) = firms.get_mut(&id).and_then(|f| f.checking_bank_mut()) {
        if cb.closure_step_turn == turn {
            return flows;
        }
        cb.closure_step_turn = turn;
        cb.closing_days = cb.closing_days.saturating_add(1);
        cb.enabled = false;
    }
    let days = firms.get(&id).and_then(|f| f.checking_bank()).map(|cb| cb.closing_days).unwrap_or(0);
    let deeper = days > window;
    let forgive = days > window.saturating_mul(2);

    // Clear any remaining net_due and interbank obligations from cash on hand.
    let net_targets: Vec<(usize, f64)> = firms
        .get_mut(&id)
        .and_then(|f| f.checking_bank_mut())
        .map(|cb| std::mem::take(&mut cb.net_due).into_iter().collect())
        .unwrap_or_default();
    for (creditor, amt) in net_targets {
        if amt < BANK_MIN_AMOUNT || creditor == id || !firms.contains_key(&creditor) {
            continue;
        }
        let have = firms.get(&id).map(|f| f.holding(coin)).unwrap_or(0.0);
        let pay = amt.min(have);
        if pay > BANK_MIN_AMOUNT {
            let moved = firms.get_mut(&id).map(|f| f.release_good(coin, pay)).unwrap_or(0.0);
            if moved > 0.0 {
                if let Some(c) = firms.get_mut(&creditor) {
                    c.receive_good(coin, moved);
                }
            }
        }
    }
    let ib_obs = firms
        .get_mut(&id)
        .and_then(|f| f.checking_bank_mut())
        .map(|cb| std::mem::take(&mut cb.interbank_loans))
        .unwrap_or_default();
    for ob in ib_obs {
        if ob.principal < BANK_MIN_AMOUNT || ob.creditor_bank == id || !firms.contains_key(&ob.creditor_bank) {
            continue;
        }
        let have = firms.get(&id).map(|f| f.holding(coin)).unwrap_or(0.0);
        let pay = ob.principal.min(have);
        if pay > BANK_MIN_AMOUNT {
            let moved = firms.get_mut(&id).map(|f| f.release_good(coin, pay)).unwrap_or(0.0);
            if moved > 0.0 {
                if let Some(c) = firms.get_mut(&ob.creditor_bank) {
                    c.receive_good(coin, moved);
                }
            }
        }
    }

    // Sell checking bank loans to open savings or checking banks with spare cash.
    let order: Vec<usize> = {
        let Some(cb) = firms.get(&id).and_then(|f| f.checking_bank()) else { return flows };
        let mut idx: Vec<usize> = (0..cb.loans.len()).collect();
        idx.sort_by(|&a, &b| cb.loans[b].arrears.cmp(&cb.loans[a].arrears).then(a.cmp(&b)));
        idx
    };
    let mut sold_positions = Vec::new();
    for i in order {
        let Some(mut loan) = firms.get(&id).and_then(|f| f.checking_bank()).and_then(|cb| cb.loans.get(i)).cloned() else { continue };
        if loan.principal <= BANK_MIN_AMOUNT {
            sold_positions.push(i);
            continue;
        }
        let mut ratio = if loan.arrears > 0 { cfg.defaulted_loan_sale_ratio } else { cfg.performing_loan_sale_ratio };
        if deeper {
            ratio *= cfg.closing_deeper_discount_ratio.clamp(0.0, 1.0);
        }
        let price = (loan.principal.max(0.0) * ratio.max(0.0)).max(0.0);
        let mut buyers: Vec<(usize, bool)> = firms.iter().filter_map(|(&bid, f)| {
            if bid == id || f.is_dead() {
                return None;
            }
            let cash = f.holding(coin);
            if let Some(cb) = f.checking_bank() {
                if cb.enabled && !cb.closing && cb.lendable_cash(cash) >= price {
                    return Some((bid, true));
                }
            }
            if let Some(sb) = f.bank() {
                if sb.enabled && !sb.closing && cash - sb.reserve_need(cash) >= price {
                    return Some((bid, false));
                }
            }
            None
        }).collect();
        buyers.sort_by_key(|(bid, _)| *bid);
        let Some((buyer_id, is_checking_buyer)) = buyers.first().copied() else { continue };
        let paid = if price > 0.0 {
            firms.get_mut(&buyer_id).map(|f| f.release_good(coin, price)).unwrap_or(0.0)
        } else {
            0.0
        };
        if let Some(seller) = firms.get_mut(&id) {
            seller.receive_good(coin, paid);
            if let Some(cb) = seller.checking_bank_mut() {
                cb.loans_sold += paid;
            }
        }
        // A sold loan carries its pro-rata share of the seller's created coin
        // to the buyer, even when the buyer does not create fiduciary coin.
        let carried = firms.get(&id).and_then(|f| f.checking_bank()).map(|cb| {
            let total: f64 = cb.loans.iter().enumerate()
                .filter(|(j, _)| !sold_positions.contains(j))
                .map(|(_, l)| l.principal.max(0.0)).sum();
            fiduciary::transfer_share(cb.get_fiduciary_outstanding(), loan.principal.max(0.0), total)
        }).unwrap_or(0.0);
        if let Some(cb) = firms.get_mut(&id).and_then(|f| f.checking_bank_mut()) {
            cb.fiduciary_outstanding = (cb.fiduciary_outstanding - carried).max(0.0);
        }
        loan.transferred_fiduciary = carried;
        if let Some(buyer) = firms.get_mut(&buyer_id) {
            if is_checking_buyer {
                if let Some(cb) = buyer.checking_bank_mut() {
                    cb.fiduciary_outstanding += carried;
                    cb.loans.push(loan);
                }
            } else if let Some(sb) = buyer.bank_mut() {
                sb.fiduciary_outstanding += carried;
                sb.loans.push(loan);
            }
        }
        flows.transferred_with_loans += carried;
        sold_positions.push(i);
    }
    sold_positions.sort_unstable();
    sold_positions.dedup();
    if let Some(cb) = firms.get_mut(&id).and_then(|f| f.checking_bank_mut()) {
        for i in sold_positions.into_iter().rev() {
            if i < cb.loans.len() {
                cb.loans.remove(i);
            }
        }
    }

    if forgive {
        if let Some(cb) = firms.get_mut(&id).and_then(|f| f.checking_bank_mut()) {
            if !cb.loans.is_empty() {
                cb.closure_note = "Unsold loans were forgiven.".into();
                cb.loans.clear();
            }
        }
    }

    let loans_left = firms.get(&id).and_then(|f| f.checking_bank()).map(|cb| !cb.loans.is_empty()).unwrap_or(false);
    if !loans_left || forgive {
        let deposits: Vec<(Actor, f64)> = firms
            .get(&id)
            .and_then(|f| f.checking_bank())
            .map(|cb| cb.deposits.iter().map(|(&a, &v)| (a, v.max(0.0))).collect())
            .unwrap_or_default();
        let total: f64 = deposits.iter().map(|(_, v)| *v).sum();
        // Destroy remaining created coin before paying depositors, owners or the host.
        fiduciary::destroy_from_bank(coin, id, false, total, firms, &mut flows);
        fiduciary::destroy_scattered(coin, turn, id, false, market, pops, firms, &mut flows);
        if total >= BANK_MIN_AMOUNT {
            let cash = firms.get(&id).map(|f| f.holding(coin).max(0.0)).unwrap_or(0.0);
            let ratio = (cash / total).clamp(0.0, 1.0);
            let mut repaid_total = 0.0;
            for (actor, bal) in deposits {
                let pay = bal * ratio;
                if pay <= BANK_MIN_AMOUNT {
                    continue;
                }
                let recipient_exists = match actor {
                    Actor::Pop(pid) => pops.contains_key(&pid),
                    Actor::Firm(fid) => firms.contains_key(&fid),
                    Actor::Institution(iid) => institutions.contains_key(&iid),
                    Actor::Nation(nid) => nations.contains_key(&nid),
                };
                if !recipient_exists {
                    continue;
                }
                let moved = firms.get_mut(&id).map(|f| f.release_good(coin, pay)).unwrap_or(0.0);
                if moved <= 0.0 {
                    continue;
                }
                match actor {
                    Actor::Pop(pid) => {
                        if let Some(p) = pops.get_mut(&pid) { p.receive_payment(coin, moved); }
                    }
                    Actor::Firm(fid) => {
                        if let Some(f) = firms.get_mut(&fid) { f.receive_good(coin, moved); }
                    }
                    Actor::Institution(iid) => {
                        if let Some(i) = institutions.get_mut(&iid) { i.receive(coin, moved); }
                    }
                    Actor::Nation(nid) => {
                        if let Some(n) = nations.get_mut(&nid) { n.receive(coin, moved); }
                    }
                }
                repaid_total += moved;
            }
            if let Some(cb) = firms.get_mut(&id).and_then(|f| f.checking_bank_mut()) {
                cb.deposits.clear();
                cb.deposits_repaid += repaid_total;
                let shortfall = (total - repaid_total).max(0.0);
                cb.haircut += shortfall;
                flows.checking_deposit_losses += shortfall;
                if cb.closure_note.is_empty() {
                    cb.closure_note = if shortfall < BANK_MIN_AMOUNT {
                        "Checking deposits repaid in full.".into()
                    } else {
                        format!("Checking deposits repaid with {:.2} haircut.", shortfall)
                    };
                }
            }
        }
    }

    let done = firms.get(&id).and_then(|f| f.checking_bank()).is_some_and(|cb| !cb.has_unsettled_obligations());
    if done {
        // Also covers a closing bank that had no deposits to pay out.
        fiduciary::destroy_from_bank(coin, id, false, 0.0, firms, &mut flows);
        fiduciary::destroy_scattered(coin, turn, id, false, market, pops, firms, &mut flows);
        // Only a bank whose created coin is fully destroyed may finalize.
        if firms.get(&id).is_some_and(|f| !f.checking_bank().is_some_and(|cb| cb.has_outstanding_fiduciary())) {
            finalize_checking_closure(coin, turn, id, market, factuals, firms);
        }
    }
    flows
}

/// # Merge Checking Books
///
/// Moves a checking bank's books from [from] into [to] at par with no discount.
/// If [to] has no checking bank, it inherits the module.
pub fn merge_checking_books(from: &mut Firm, to: &mut Firm) {
    let Some(mut src) = from.checking_bank().cloned() else { return };
    // A closed record must not absorb or block an operating checking bank.
    if !src.is_closed() && to.checking_bank().is_some_and(|cb| cb.is_closed()) {
        // Carry the replaced closed record's unretired fiduciary credit forward.
        src.fiduciary_outstanding += to.checking_bank().map(|cb| cb.get_fiduciary_outstanding()).unwrap_or(0.0);
        to.econ_modules.retain(|m| !matches!(m, EconomicModule::CheckingBank(cb) if cb.is_closed()));
    }
    if to.checking_bank().is_none() {
        from.econ_modules.retain(|m| !matches!(m, EconomicModule::CheckingBank(_)));
        to.econ_modules.push(EconomicModule::CheckingBank(src));
        return;
    }
    let to_id = to.id;
    if let Some(dst) = to.checking_bank_mut() {
        for (actor, amount) in src.deposits {
            *dst.deposits.entry(actor).or_insert(0.0) += amount;
        }
        for (other, amount) in src.net_due {
            if other != to_id {
                *dst.net_due.entry(other).or_insert(0.0) += amount;
            }
        }
        dst.interbank_loans.extend(src.interbank_loans.into_iter().filter(|o| o.creditor_bank != to_id));
        let src_fid = src.fiduciary_outstanding.max(0.0);
        dst.loans.extend(src.loans);
        dst.fiduciary_outstanding += src_fid;
    }
    from.econ_modules.retain(|m| !matches!(m, EconomicModule::CheckingBank(_)));
}

/// # Merge Bank Books
///
/// Moves savings and checking bank books from [from] into [to] with no discount.
/// If [to] has no bank of that kind, it inherits the module.
pub fn merge_bank_books(from: &mut Firm, to: &mut Firm) {
    if let Some(src) = from.bank().cloned() {
        // A closed record must not absorb or block an operating bank being bought.
        if !src.is_closed() && to.bank().is_some_and(|b| b.is_closed()) {
            to.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(b) if b.is_closed()));
        }
        if to.bank().is_none() {
            from.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(_)));
            to.econ_modules.push(EconomicModule::Bank(src));
        } else {
            if let Some(dst) = to.bank_mut() {
                for (actor, amount) in src.deposits {
                    *dst.deposits.entry(actor).or_insert(0.0) += amount;
                }
                for (actor, amount) in src.pending_withdrawals {
                    *dst.pending_withdrawals.entry(actor).or_insert(0.0) += amount;
                }
                dst.loans.extend(src.loans);
                dst.fiduciary_outstanding += src.fiduciary_outstanding.max(0.0);
                dst.fiduciary_unbooked += src.fiduciary_unbooked.max(0.0);
            }
            from.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(_)));
        }
    }
    merge_checking_books(from, to);
}

/// # Retained Closed Checking Bank
///
/// Closed checking bank record kept after its host firm was liquidated,
/// because created fiduciary coin of that bank had not been retired.
#[derive(Debug, Clone, PartialEq)]
pub struct RetainedClosedCheckingBank {
    /// Former host firm id.
    pub firm: usize,
    /// Former host firm name.
    pub host_name: String,
    /// The closed checking bank and its remaining fiduciary outstanding.
    pub bank: super::CheckingBank,
}

/// # Retain Liquidated Checking Bank
///
/// Returns the closed checking bank record to keep when [firm] is liquidated
/// on [turn], or None if its checking bank has no outstanding fiduciary credit.
/// This neither writes off nor destroys any fiduciary credit.
pub fn retain_liquidated_checking_bank(firm: &Firm, turn: u64) -> Option<RetainedClosedCheckingBank> {
    let mut bank = firm.checking_bank()?.clone();
    if !bank.has_outstanding_fiduciary() {
        return None;
    }
    bank.enabled = false;
    bank.closing = false;
    if bank.closed_on.is_none() || bank.closed_on == Some(u64::MAX) {
        bank.closed_on = Some(turn);
    }
    Some(RetainedClosedCheckingBank { firm: firm.id, host_name: firm.name.clone(), bank })
}

/// # Bank Closure Pending
///
/// Whether a dead firm still has a savings or checking bank with accounts,
/// so liquidation waits.
pub fn bank_closure_pending(firm: &Firm) -> bool {
    let sb = firm.bank().is_some_and(|b| {
        b.total_deposits() >= BANK_MIN_AMOUNT || !b.loans.is_empty() || b.total_pending_withdrawals() > BANK_MIN_AMOUNT
            || b.get_fiduciary_outstanding() > 0.0
    });
    let cb = firm.checking_bank().is_some_and(|cb| {
        cb.has_unsettled_obligations() || (cb.closing && cb.has_outstanding_fiduciary())
    });
    sb || cb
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
