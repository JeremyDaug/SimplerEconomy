//! Destruction of created fiduciary coin when a bank closes.

use rand::{Rng, SeedableRng};

use crate::game::firm::Firm;
use crate::game::ledger::FiduciaryFlows;
use crate::game::market::Market;
use crate::game::pop::Pop;
use crate::game::util::HashMap;

use super::super::EconomicModule;

/// # Outstanding
///
/// Fiduciary coin still recorded by firm [firm]'s savings bank if [savings],
/// otherwise by its checking bank.
pub(super) fn outstanding(firm: &Firm, savings: bool) -> f64 {
    if savings {
        firm.bank().map(|b| b.get_fiduciary_outstanding()).unwrap_or(0.0)
    } else {
        firm.checking_bank().map(|cb| cb.get_fiduciary_outstanding()).unwrap_or(0.0)
    }
}

/// # Reduce
///
/// Records that [amount] of coin was destroyed for firm [id]'s bank.
fn reduce(firms: &mut HashMap<usize, Firm>, id: usize, savings: bool, amount: f64) {
    let Some(firm) = firms.get_mut(&id) else { return };
    for module in &mut firm.econ_modules {
        match module {
            EconomicModule::Bank(b) if savings => {
                b.fiduciary_outstanding = (b.fiduciary_outstanding - amount).max(0.0);
            }
            EconomicModule::CheckingBank(cb) if !savings => {
                cb.fiduciary_outstanding = (cb.fiduciary_outstanding - amount).max(0.0);
                cb.stats.fiduciary_retired += amount;
            }
            _ => {}
        }
    }
}

/// # Transfer Share
///
/// Pro-rata share of [outstanding] carried by a loan of [principal] among
/// remaining loan principal [total_principal]. Returns zero when there is no
/// principal or no outstanding credit.
pub(super) fn transfer_share(outstanding: f64, principal: f64, total_principal: f64) -> f64 {
    if outstanding <= 0.0 || principal <= 0.0 || total_principal <= 0.0 {
        return 0.0;
    }
    if principal >= total_principal {
        return outstanding;
    }
    (outstanding * (principal / total_principal)).clamp(0.0, outstanding)
}

/// # Destroy Before Depositor Payouts
///
/// Destroys fiduciary coin of closing bank [id] before any depositor, owner
/// or host payout. First uses the bank's own coin above its deposit claims
/// [deposits], then coin that would otherwise pay depositors pro rata.
pub(super) fn destroy_from_bank(
    coin: usize,
    id: usize,
    savings: bool,
    deposits: f64,
    firms: &mut HashMap<usize, Firm>,
    flows: &mut FiduciaryFlows,
) {
    let Some(firm) = firms.get_mut(&id) else { return };
    let fid = outstanding(firm, savings);
    if fid <= 0.0 {
        return;
    }
    let cash = firm.holding(coin).max(0.0);
    let own = (cash - deposits.max(0.0)).max(0.0);
    let first_want = fid.min(own);
    let first = if first_want > 0.0 { firm.release_good(coin, first_want) } else { 0.0 };
    reduce(firms, id, savings, first);
    flows.destroyed_on_failure += first;

    let Some(firm) = firms.get_mut(&id) else { return };
    let left = outstanding(firm, savings);
    let second_want = left.min(firm.holding(coin).max(0.0));
    let second = if second_want > 0.0 { firm.release_good(coin, second_want) } else { 0.0 };
    reduce(firms, id, savings, second);
    flows.destroyed_by_deposit_haircut += second;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    Pop(usize),
    Firm(usize),
}

/// # Holder Cash
///
/// Non-negative coin of [coin] held by [holder].
fn holder_cash(holder: Holder, coin: usize, pops: &HashMap<usize, Pop>, firms: &HashMap<usize, Firm>) -> f64 {
    let cash = match holder {
        Holder::Pop(id) => pops.get(&id).map(|p| p.holding(coin)).unwrap_or(0.0),
        Holder::Firm(id) => firms.get(&id).map(|f| f.holding(coin)).unwrap_or(0.0),
    };
    if cash.is_finite() { cash.max(0.0) } else { 0.0 }
}

/// # Destroy Scattered
///
/// Destroys any fiduciary coin still recorded by closing bank [id] from the
/// coin of pops and firms. Holders in [market] are chosen first, then every
/// other holder. Each draw picks a holder in proportion to its cash, using a
/// generator seeded from the market's day seed, [turn] and the bank id.
/// Returns nothing; logs if the economy has no coin left to destroy.
pub(super) fn destroy_scattered(
    coin: usize,
    turn: u64,
    id: usize,
    savings: bool,
    market: &Market,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
    flows: &mut FiduciaryFlows,
) {
    let start = firms.get(&id).map(|f| outstanding(f, savings)).unwrap_or(0.0);
    if start <= 0.0 {
        return;
    }
    let seed = market.day_seed
        ^ turn.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (id as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ if savings { 0x5341_5649_4E47_5335 } else { 0x4348_4543_4B49_4E35 };
    let mut rng = rand::rngs::StdRng::seed_from_u64(seed);

    let mut pop_ids: Vec<usize> = pops.keys().copied().collect();
    pop_ids.sort_unstable();
    let mut firm_ids: Vec<usize> = firms.keys().copied().filter(|f| *f != id).collect();
    firm_ids.sort_unstable();

    for local in [true, false] {
        let mut holders: Vec<(Holder, f64)> = Vec::new();
        for &pid in &pop_ids {
            if market.pops.contains(&pid) == local {
                let h = Holder::Pop(pid);
                let cash = holder_cash(h, coin, pops, firms);
                if cash > 0.0 {
                    holders.push((h, cash));
                }
            }
        }
        for &fid in &firm_ids {
            if market.firms.contains(&fid) == local {
                let h = Holder::Firm(fid);
                let cash = holder_cash(h, coin, pops, firms);
                if cash > 0.0 {
                    holders.push((h, cash));
                }
            }
        }

        // Spread over several holders, drawn without replacement. Keep
        // drawing within this tier until the credit or the tier's coin ends.
        let mut draws_left = holders.len().min(4);
        while !holders.is_empty() {
            let left = firms.get(&id).map(|f| outstanding(f, savings)).unwrap_or(0.0);
            if left <= 0.0 {
                break;
            }
            let total: f64 = holders.iter().map(|(_, c)| *c).sum();
            if total <= 0.0 {
                break;
            }
            let mut pick = rng.r#gen::<f64>() * total;
            let mut index = holders.iter().rposition(|(_, c)| *c > 0.0).unwrap_or(0);
            for (i, (_, cash)) in holders.iter().enumerate() {
                if *cash <= 0.0 {
                    continue;
                }
                if pick < *cash {
                    index = i;
                    break;
                }
                pick -= *cash;
            }
            let (holder, cash) = holders.remove(index);
            let later = (total - cash).max(0.0);
            let spread = left / draws_left.max(1) as f64;
            let want = spread.max(left - later).min(left).min(cash);
            draws_left = draws_left.saturating_sub(1);
            let taken = match holder {
                Holder::Pop(pid) => {
                    let Some(p) = pops.get_mut(&pid) else { continue };
                    let before = p.holding(coin);
                    let amount = want.min(before.max(0.0));
                    if amount > 0.0 {
                        p.pay_out(coin, amount);
                    }
                    (before - p.holding(coin)).max(0.0)
                }
                Holder::Firm(fid) => match firms.get_mut(&fid) {
                    Some(f) => f.release_good(coin, want),
                    None => 0.0,
                },
            };
            reduce(firms, id, savings, taken);
            flows.destroyed_scattered += taken;
        }

        if firms.get(&id).map(|f| outstanding(f, savings)).unwrap_or(0.0) <= 0.0 {
            return;
        }
    }

    let left = firms.get(&id).map(|f| outstanding(f, savings)).unwrap_or(0.0);
    if left > 0.0 {
        eprintln!(
            "Day {turn}: closing {} bank of firm {id} still has {left:.6} fiduciary coin outstanding; no holder coin is left to destroy it. Closure is not finalized.",
            if savings { "savings" } else { "checking" }
        );
        if let Some(firm) = firms.get_mut(&id) {
            let note = format!("Cannot finalize closure: {left:.6} fiduciary coin remains and no holder coin is left.");
            if savings {
                if let Some(b) = firm.bank_mut() { b.closure_note = note; }
            } else if let Some(cb) = firm.checking_bank_mut() {
                cb.closure_note = note;
            }
        }
    }
}

