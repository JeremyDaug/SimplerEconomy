//! Nation-owned firms: keeping the owned set in step with the laws, the
//! bureaucracy firm's target, and covering firm losses.

use crate::game::actor::Actor;
use crate::game::market::Market;

use super::Nation;
use super::helpers::*;
use super::constants::{
    BUREAUCRACY_GOOD, BUREAUCRACY_PROCESS, CHANCELLERY_MIN_FLOAT, CHANCELLERY_RESERVE,
    CHANCELLERY_SEED_CAP, CHANCELLERY_SEED_SHARE, NATION_SHARE_FRACTION,
};

impl Nation {
    /// # Cover Firm Losses
    ///
    /// If the nation owns a firm for a PublicProvision (majority stake),
    /// any negative cash on that firm is instantly covered from treasury
    /// or printed when `allow_debt` is set. The firm itself never goes
    /// negative.
    /// # Ensure Owned Firms
    ///
    /// Creates any missing owned firm for `PublicProvision` modules configured
    /// with `owned_firm: Some(id)` (`Some(0)` allocates a fresh firm id;
    /// `owned_firm: None` is buy-and-resell only and does not spawn a firm).
    ///
    /// Looks up an actual process outputting the provision good, registers
    /// the firm in `market.firms` and `market.ownership`, and mints shares.
    pub fn ensure_owned_firms(
        &mut self,
        factuals: &mut crate::game::factuals::Factuals,
        market: &mut Market,
        firms: &mut std::collections::HashMap<usize, crate::game::firm::Firm>,
        next_id: &mut usize,
    ) {
        let need: Vec<(usize, usize, f64, usize)> = self
            .modules
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let (good, target_units, _, _, owned) = m.public_provision()?;
                let requested = owned?;
                if requested > 0 && firms.get(&requested).is_some_and(|f| !f.dead) {
                    return None;
                }
                Some((i, good, target_units, requested))
            })
            .collect();
        for (i, good, target_units, requested) in need {
            let Some(process_id) = pick_provision_process(factuals, good) else {
                continue;
            };
            let id = if requested == 0 {
                let allocated = *next_id;
                *next_id += 1;
                allocated
            } else {
                *next_id = (*next_id).max(requested + 1);
                requested
            };
            let mut firm = crate::game::firm::Firm::new(id, format!("public firm {}", id));
            let share = crate::game::share::share_id(id);
            crate::game::share::ensure_abstract(factuals);
            if !factuals.goods.contains_key(&share) {
                let mut s = crate::game::share::abstract_share();
                s.id = share;
                s.name = format!("share of firm {}", id);
                s.class = Some(crate::game::good::SHARE_BASE);
                factuals.goods.insert(share, s);
            }
            let whole = crate::game::good::SHARES_PER_FIRM.floor();
            let nation_shares = (whole * NATION_SHARE_FRACTION).floor().max(1.0);
            self.receive(share, nation_shares);
            firm.property.entry(share).or_default().quantity += (whole - nation_shares).max(0.0);
            firm.shares_outstanding = nation_shares;
            firm.strategy.lines.push(crate::game::firm::StrategyLine {
                process: process_id,
                target_runs: target_units,
                status: crate::game::firm::LineStatus::Active,
            });
            firm.production_line.push(crate::game::firm::ProductionLine {
                process: process_id,
                target: Some(target_units),
                inputs: factuals
                    .get_process(process_id)
                    .map(crate::game::firm::optional_goods)
                    .unwrap_or_default(),
                attempted: 0.0,
                completed: 0.0,
            });
            firms.insert(id, firm);
            market.firms.insert(id);
            let subject = crate::game::market::OwnershipSubject::Firm(id);
            if !market.ownership.iter().any(|row| row.subject == subject && row.holder == Actor::Nation(self.id)) {
                market.ownership.push(crate::game::market::OwnershipRight {
                    subject,
                    holder: Actor::Nation(self.id),
                    fraction: 1.0,
                });
            }
            if let crate::game::module::Module::PublicProvision { owned_firm, .. } = &mut self.modules[i] {
                *owned_firm = Some(id);
            }
        }

        // Ensure the nation's de facto internal bureaucracy firm exists whenever
        // a bureaucracy-producing process (good 111, preferring process 121) is
        // defined in the world factuals. Private firms do not spawn for it.
        let needs_bureaucracy_firm = match self.bureaucracy_firm {
            Some(fid) => firms.get(&fid).map_or(true, |f| f.dead),
            None => true,
        };
        if needs_bureaucracy_firm {
            let proc_id = factuals
                .processes
                .get(&BUREAUCRACY_PROCESS)
                .filter(|p| p.outputs.iter().any(|o| o.good == BUREAUCRACY_GOOD))
                .map(|p| p.id)
                .or_else(|| pick_provision_process(factuals, BUREAUCRACY_GOOD));
            if let Some(process_id) = proc_id {
                let id = *next_id;
                *next_id += 1;
                let mut firm = crate::game::firm::Firm::new(id, format!("{} chancellery", self.name));
                let share = crate::game::share::share_id(id);
                crate::game::share::ensure_abstract(factuals);
                if !factuals.goods.contains_key(&share) {
                    let mut s = crate::game::share::abstract_share();
                    s.id = share;
                    s.name = format!("share of firm {}", id);
                    s.class = Some(crate::game::good::SHARE_BASE);
                    factuals.goods.insert(share, s);
                }
                let whole = crate::game::good::SHARES_PER_FIRM.floor();
                let nation_shares = (whole * NATION_SHARE_FRACTION).floor().max(1.0);
                self.receive(share, nation_shares);
                firm.property.entry(share).or_default().quantity += (whole - nation_shares).max(0.0);
                firm.shares_outstanding = nation_shares;
                firm.strategy.lines.push(crate::game::firm::StrategyLine {
                    process: process_id,
                    target_runs: 1.0,
                    status: crate::game::firm::LineStatus::Active,
                });
                firm.production_line.push(crate::game::firm::ProductionLine {
                    process: process_id,
                    target: Some(1.0),
                    inputs: factuals
                        .get_process(process_id)
                        .map(crate::game::firm::optional_goods)
                        .unwrap_or_default(),
                    attempted: 0.0,
                    completed: 0.0,
                });
                // Modest coin-conserving operating seed from treasury if available.
                if let Some(coin) = market.principal() {
                    let seed = (self.holding(coin) * CHANCELLERY_SEED_SHARE).min(CHANCELLERY_SEED_CAP);
                    if seed > 0.0 {
                        let paid = self.pay_out(coin, seed);
                        if paid > 0.0 {
                            firm.receive_good(coin, paid);
                        }
                    }
                }
                firms.insert(id, firm);
                market.firms.insert(id);
                let subject = crate::game::market::OwnershipSubject::Firm(id);
                if !market.ownership.iter().any(|row| row.subject == subject && row.holder == Actor::Nation(self.id)) {
                    market.ownership.push(crate::game::market::OwnershipRight {
                        subject,
                        holder: Actor::Nation(self.id),
                        fraction: 1.0,
                    });
                }
                self.bureaucracy_firm = Some(id);
            }
        }
    }

    /// Syncs the internal bureaucracy firm's daily `target_runs` to the nation's
    /// current bureaucracy need (`bureaucracy_needs(households).0.max(1.0)`).
    pub fn sync_bureaucracy_firm_target(
        &self,
        firms: &mut std::collections::HashMap<usize, crate::game::firm::Firm>,
        factuals: &crate::game::factuals::Factuals,
        households: f64,
    ) {
        let Some(firm_id) = self.bureaucracy_firm else { return; };
        let Some(firm) = firms.get_mut(&firm_id) else { return; };
        if firm.dead {
            return;
        }
        let target = self.bureaucracy_needs(households).0.max(1.0);
        if let Some(line) = firm.strategy.lines.first_mut() {
            line.target_runs = target;
        }
        if let Some(pline) = firm.production_line.first_mut() {
            pline.target = Some(target);
        } else if let Some(sline) = firm.strategy.lines.first() {
            firm.production_line.push(crate::game::firm::ProductionLine {
                process: sline.process,
                target: Some(target),
                inputs: factuals
                    .get_process(sline.process)
                    .map(crate::game::firm::optional_goods)
                    .unwrap_or_default(),
                attempted: 0.0,
                completed: 0.0,
            });
        }
    }

    /// Covers daily operating losses (`input_cost + wage - sold_value`) on
    /// owned firms (including the internal bureaucracy firm) and returns the
    /// coin minted via debt.
    pub fn cover_firm_losses(
        &mut self,
        firms: &mut std::collections::HashMap<usize, crate::game::firm::Firm>,
        coin: usize,
    ) -> f64 {
        self.cover_firm_losses_financed(firms, coin).total()
    }

    /// Covers operating losses on state-owned firms (PublicProvision and internal
    /// bureaucracy firm), financing any treasury shortfall through the unified
    /// lender priority (cheaper of domestic bank bonds vs foreign debt, then
    /// the other, then last-resort printed debt).
    pub fn cover_firm_losses_financed(
        &mut self,
        firms: &mut std::collections::HashMap<usize, crate::game::firm::Firm>,
        coin: usize,
    ) -> super::BorrowOutcome {
        let mut borrowed = super::BorrowOutcome::default();
        self.ensure_module_stats();
        let covers: Vec<(usize, usize, bool)> = self.modules.iter().enumerate().filter_map(|(idx, m)| {
            m.public_provision().and_then(|(_, _, _, allow_debt, owned)| owned.map(|id| (idx, id, allow_debt)))
        }).collect();
        for (mod_idx, firm_id, allow_debt) in covers {
            let Some(loss) = firms.get(&firm_id).map(|firm| {
                let expenses = firm.budget.input_cost + firm.budget.wage;
                (expenses - firm.budget.sold_value).max(0.0)
            }) else {
                continue;
            };
            if loss <= 0.0 { continue; }
            let have = self.holding(coin);
            // During a budgetary crisis, cover losses only from treasury coin on hand.
            if loss > have && allow_debt && !self.in_budgetary_crisis() {
                borrowed.add(self.borrow_shortfall_capped_map(coin, loss - have, firms));
            }
            let paid = self.pay_out(coin, loss);
            if paid > 0.0 {
                if let Some(firm) = firms.get_mut(&firm_id) {
                    firm.receive_good(coin, paid);
                }
                self.last_day.losses_covered += paid;
                if let Some(stats) = self.module_stats.get_mut(mod_idx) {
                    stats.today_cost += paid;
                }
            }
        }
        // Also cover operating losses (and ensure a modest operating float so a Day-1
        // zero-treasury spawn can buy clerical_work and paper) on the internal bureaucracy firm.
        if let Some(firm_id) = self.bureaucracy_firm {
            let b_state = firms.get(&firm_id).filter(|f| !f.dead).map(|firm| {
                let expenses = firm.budget.input_cost + firm.budget.wage;
                let loss = (expenses - firm.budget.sold_value).max(0.0);
                let min_float = CHANCELLERY_MIN_FLOAT;
                let float_top_up = if !self.in_full_default() {
                    (min_float - (firm.holding(coin) + loss)).max(0.0)
                } else {
                    0.0
                };
                (loss + float_top_up, firm.holding(coin))
            });
            if let Some((need, firm_cash)) = b_state {
                if need > 0.0 {
                    // No new debt for the chancellery during a budgetary crisis;
                    // it is still funded from treasury coin on hand.
                    let allow_debt = !self.in_budgetary_crisis();
                    let have = self.holding(coin);
                    if need > have && allow_debt {
                        borrowed.add(self.borrow_shortfall_capped_map(coin, need - have, firms));
                    }
                    let paid = self.pay_out(coin, need);
                    if paid > 0.0 {
                        if let Some(firm) = firms.get_mut(&firm_id) {
                            firm.receive_good(coin, paid);
                        }
                        self.last_day.losses_covered += paid;
                    }
                } else {
                    // Remit surplus coin above a working-capital reserve back to the state treasury.
                    let reserve = CHANCELLERY_RESERVE;
                    let surplus = (firm_cash - reserve).max(0.0);
                    if surplus > 0.0 {
                        if let Some(firm) = firms.get_mut(&firm_id) {
                            let remitted = firm.release_good(coin, surplus);
                            if remitted > 0.0 {
                                self.receive(coin, remitted);
                            }
                        }
                    }
                }
            }
        }
        borrowed
    }
}
