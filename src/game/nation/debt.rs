//! Debt, domestic bonds, dynamic foreign debt, interest, budget limits,
//! the ruler's dividend, crises and defaults.

use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::firm::Firm;
use crate::game::trade::FOREIGN_TRADER_ID;

use super::{BondHolding, BorrowOutcome, DebtServiceOutcome, LawAction, LawChange, Nation};
use super::constants::{
    BASE_INTEREST_RATE, BUDGETARY_AUTHORITY_HIT, BUDGETARY_LEGITIMACY_HIT,
    BUDGETARY_RATE_CAP_MULT, CRISIS_RATE_RELAX, CRISIS_RATE_STEP_UP, DEBT_BRAKE_FREE_RATIO,
    DEBT_BRAKE_SLOPE, EPS_LOOSE, EXCESS_BUFFER_SPEND_SHARE, FOREIGN_DEFAULT_SPIKE_MULT,
    FOREIGN_DRAW_PRESSURE, FOREIGN_LENDING_CAP_SHARE, FOREIGN_RATE_MAX, FOREIGN_RATE_MIN,
    FOREIGN_RELAX_RATE, FOREIGN_UTIL_STEP, FOREIGN_UTIL_THRESHOLD, FULL_DEFAULT_AUTHORITY_HIT,
    FULL_DEFAULT_LEGITIMACY_HIT, FULL_DEFAULT_RATE_CAP_MULT, GRACE_MULT_BASE, MIN_CASH_BUFFER,
    POST_COLLAPSE_AUTHORITY, POST_COLLAPSE_LEGITIMACY, REGIME_FLIP_DEADZONE,
    REGIME_FLIP_FALLBACK, REVENUE_EMA_DAYS, REVENUE_EMA_IDLE_DECAY,
    RULER_DIVIDEND_DECENTRALIZED_BONUS, RULER_DIVIDEND_MAX_SHARE, RULER_DIVIDEND_MIN_SHARE,
};

impl Nation {
    /// Total principal of all outstanding domestic government bonds.
    pub fn bonds_principal(&self) -> f64 {
        self.bonds.iter().map(|b| b.principal.max(0.0)).sum()
    }

    /// Total sovereign debt across printed fiat debt, domestic bonds, and foreign debt.
    pub fn total_debt(&self) -> f64 {
        self.debt.max(0.0) + self.bonds_principal() + self.foreign_debt.max(0.0)
    }

    /// Total daily interest due across printed debt, domestic bonds, and foreign debt.
    pub fn daily_interest_due(&self) -> f64 {
        let printed = self.debt.max(0.0) * self.interest_rate.max(0.0);
        let foreign = self.foreign_debt.max(0.0) * self.foreign_rate.max(0.0);
        let bonds: f64 = self
            .bonds
            .iter()
            .map(|b| b.principal.max(0.0) * b.rate.max(0.0))
            .sum();
        printed + foreign + bonds
    }

    /// Risk-premium multiplier on the foreign base rate.
    ///
    /// Structured as a clean hook so future sovereign creditworthiness and
    /// reputation systems can plug directly into foreign borrowing pricing.
    /// Feature key `gov:foreign_borrow` (open on the root tech).
    pub fn foreign_risk_multiplier(&self) -> f64 {
        1.0 + 0.15 * (self.default_count.min(4) as f64)
    }

    /// Risk-premium multiplier adjusted by the nation's public `foreign_reputation`.
    ///
    /// Positive foreign reputation lowers sovereign foreign borrowing spread;
    /// negative reputation raises it, bounded safely in `[0.65, 2.5]`.
    pub fn foreign_risk_multiplier_with_reputation(&self, foreign_rep: f64, scale: f64) -> f64 {
        let rep = if foreign_rep.is_finite() { foreign_rep.clamp(-1.0, 1.0) } else { 0.0 };
        let k = if scale.is_finite() { scale.clamp(0.0, 0.5) } else { 0.0 };
        (self.foreign_risk_multiplier() * (1.0 - rep * k)).clamp(0.65, 2.5)
    }

    /// # Print Debt
    ///
    /// Adds `amount` coin to the treasury and records it as printed debt.
    /// Used as last-resort fiat financing when domestic banks and foreign
    /// lenders cannot cover a shortfall. Feature key `gov:print` (open on
    /// the root tech). Returns the coin minted.
    pub fn print_debt(&mut self, coin: usize, amount: f64) -> f64 {
        if amount > 0.0 && amount.is_finite() {
            self.receive(coin, amount);
            self.debt += amount;
            amount
        } else {
            0.0
        }
    }

    /// Updates the 20-day rolling revenue EMA from today's collected tax.
    pub fn update_revenue_ema(&mut self, collected: f64) {
        let c = collected.max(0.0);
        if c > 0.0 {
            if self.revenue_ema <= 0.0 {
                self.revenue_ema = c;
            } else {
                self.revenue_ema += (c - self.revenue_ema) / REVENUE_EMA_DAYS;
            }
        } else if self.revenue_ema > 0.0 {
            self.revenue_ema *= REVENUE_EMA_IDLE_DECAY;
        }
    }

    /// Maximum sustainable debt from rolling revenue and personality.
    pub fn debt_cap(&self) -> f64 {
        self.revenue_ema.max(1.0) * self.personality.gov_debt_cap_days()
    }

    /// Recomputes `debt_brake` in `0.0..=1.0` from `total_debt / debt_cap`.
    /// Full spending (`1.0`) up to 50% of cap, smoothly throttling to `0.0` at 100%.
    pub fn update_debt_brake(&mut self) {
        let cap = self.debt_cap();
        let ratio = if cap > 0.0 { (self.total_debt() / cap).max(0.0) } else { 0.0 };
        self.debt_brake = if ratio <= DEBT_BRAKE_FREE_RATIO {
            1.0
        } else {
            (1.0 - (ratio - DEBT_BRAKE_FREE_RATIO) * DEBT_BRAKE_SLOPE).clamp(0.0, 1.0)
        };
    }

    /// Prints debt up to `amount`, strictly bounded so `self.total_debt() <= self.debt_cap()`.
    pub fn print_debt_capped(&mut self, coin: usize, amount: f64) -> f64 {
        if amount <= 0.0 || !amount.is_finite() {
            return 0.0;
        }
        let room = (self.debt_cap() - self.total_debt()).max(0.0);
        let take = amount.min(room);
        if take > 0.0 {
            self.print_debt(coin, take)
        } else {
            0.0
        }
    }

    /// Nudges `foreign_rate` upward like a price when the nation draws foreign funds.
    pub fn on_foreign_draw(&mut self, amount: f64) {
        if amount <= 0.0 || !amount.is_finite() {
            return;
        }
        let cap = self.debt_cap().max(1.0);
        let pressure = (amount / cap).clamp(0.0, 2.0) * FOREIGN_DRAW_PRESSURE;
        self.foreign_rate = (self.foreign_rate * (1.0 + pressure))
            .clamp(FOREIGN_RATE_MIN, FOREIGN_RATE_MAX);
    }

    /// Daily price-like update of `foreign_rate`: rises under high debt utilization,
    /// relaxes back toward `BASE_INTEREST_RATE * foreign_risk_multiplier()` on
    /// repayment or low utilization.
    pub fn update_foreign_rate(&mut self, repaid_foreign: f64) {
        self.update_foreign_rate_with_reputation(repaid_foreign, 0.0, 0.0);
    }

    /// Daily price-like update of `foreign_rate` incorporating sovereign `foreign_reputation`.
    pub fn update_foreign_rate_with_reputation(&mut self, repaid_foreign: f64, foreign_rep: f64, scale: f64) {
        let cap = self.debt_cap().max(1.0);
        let util = (self.total_debt() / cap).max(0.0);
        let target = (BASE_INTEREST_RATE * self.foreign_risk_multiplier_with_reputation(foreign_rep, scale))
            .clamp(FOREIGN_RATE_MIN, FOREIGN_RATE_MAX);
        if util > FOREIGN_UTIL_THRESHOLD {
            let step = (util - FOREIGN_UTIL_THRESHOLD) * FOREIGN_UTIL_STEP;
            self.foreign_rate = (self.foreign_rate * (1.0 + step))
                .clamp(FOREIGN_RATE_MIN, FOREIGN_RATE_MAX);
        } else {
            let relax = if repaid_foreign > EPS_LOOSE {
                FOREIGN_RELAX_RATE * FOREIGN_RELAX_RATE
            } else {
                FOREIGN_RELAX_RATE
            };
            self.foreign_rate = (target + (self.foreign_rate - target) * relax)
                .clamp(FOREIGN_RATE_MIN, FOREIGN_RATE_MAX);
        }
    }

    /// Records a domestic bond holding (merging with an existing holding from
    /// the same holder at the same rate if one exists).
    fn record_bond(&mut self, holder: Actor, principal: f64, rate: f64) {
        if principal <= EPS_LOOSE || !principal.is_finite() {
            return;
        }
        if let Some(existing) = self
            .bonds
            .iter_mut()
            .find(|b| b.holder == holder && (b.rate - rate).abs() < 1e-9)
        {
            existing.principal += principal;
        } else {
            self.bonds.push(BondHolding { holder, principal, rate });
        }
    }

    /// Borrows up to `need` from foreign lenders ('the world'), bounded by
    /// `FOREIGN_LENDING_CAP_SHARE * debt_cap()` and remaining total debt cap.
    fn borrow_from_foreign(&mut self, coin: usize, need: f64) -> f64 {
        if !self.foreign_borrow_open || need <= EPS_LOOSE || !need.is_finite() {
            return 0.0;
        }
        let foreign_cap = self.debt_cap() * FOREIGN_LENDING_CAP_SHARE;
        let foreign_room = (foreign_cap - self.foreign_debt).max(0.0);
        let total_room = (self.debt_cap() - self.total_debt()).max(0.0);
        let take = need.min(foreign_room).min(total_room);
        if take <= EPS_LOOSE {
            return 0.0;
        }
        self.receive(coin, take);
        self.foreign_debt += take;
        self.on_foreign_draw(take);
        take
    }

    /// Unified shortfall borrowing when firms are held in a slice (e.g. inside `Market::market_day`).
    ///
    /// Priority:
    /// 1. Compare best available domestic bank `bond_rate()` against `self.foreign_rate`.
    /// 2. Borrow from the cheaper source first, then the other source.
    /// 3. Fall back to last-resort printed debt (`Nation.debt`) if a shortfall remains.
    pub fn borrow_shortfall_capped_slice(
        &mut self,
        coin: usize,
        amount: f64,
        firms: &mut [Firm],
    ) -> BorrowOutcome {
        let mut out = BorrowOutcome::default();
        if amount <= EPS_LOOSE || !amount.is_finite() {
            return out;
        }
        let room = (self.debt_cap() - self.total_debt()).max(0.0);
        let mut need = amount.min(room);
        if need <= EPS_LOOSE {
            return out;
        }

        // Rank live domestic banks with lendable cash by cheapest bond rate.
        let mut banks: Vec<(usize, f64)> = firms
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.is_dead() && f.id != FOREIGN_TRADER_ID && f.is_bank())
            .filter_map(|(idx, f)| {
                let bank = f.bank()?;
                let lendable = bank.lendable_cash(f.holding(coin));
                (lendable > EPS_LOOSE).then_some((idx, bank.bond_rate()))
            })
            .collect();
        banks.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| firms[a.0].id.cmp(&firms[b.0].id)));

        let best_bank_rate = banks.first().map(|(_, r)| *r);
        let banks_cheaper = best_bank_rate.is_some_and(|r| r <= self.foreign_rate);

        let borrow_banks = |nation: &mut Nation, firms: &mut [Firm], need: &mut f64, out: &mut BorrowOutcome| {
            for &(idx, rate) in &banks {
                if *need <= EPS_LOOSE {
                    break;
                }
                let cash = firms[idx].holding(coin);
                let Some(lendable) = firms[idx].bank().map(|b| b.lendable_cash(cash)) else {
                    continue;
                };
                let take = need.min(lendable);
                if take <= EPS_LOOSE {
                    continue;
                }
                let actual = firms[idx].release_good(coin, take);
                if actual > EPS_LOOSE {
                    let fid = firms[idx].id;
                    nation.receive(coin, actual);
                    nation.record_bond(Actor::Firm(fid), actual, rate);
                    out.from_banks += actual;
                    *need = (*need - actual).max(0.0);
                }
            }
        };

        if banks_cheaper {
            borrow_banks(self, firms, &mut need, &mut out);
            if need > EPS_LOOSE {
                let got = self.borrow_from_foreign(coin, need);
                out.from_foreign += got;
                need = (need - got).max(0.0);
            }
        } else {
            let got = self.borrow_from_foreign(coin, need);
            out.from_foreign += got;
            need = (need - got).max(0.0);
            if need > EPS_LOOSE {
                borrow_banks(self, firms, &mut need, &mut out);
            }
        }

        // Last-resort fallback: printed fiat debt.
        if need > EPS_LOOSE {
            let minted = self.print_debt_capped(coin, need);
            out.minted += minted;
        }
        out
    }

    /// Unified shortfall borrowing when firms are held in a map (e.g. inside `government_day`).
    pub fn borrow_shortfall_capped_map(
        &mut self,
        coin: usize,
        amount: f64,
        firms: &mut HashMap<usize, Firm>,
    ) -> BorrowOutcome {
        let mut out = BorrowOutcome::default();
        if amount <= EPS_LOOSE || !amount.is_finite() {
            return out;
        }
        let room = (self.debt_cap() - self.total_debt()).max(0.0);
        let mut need = amount.min(room);
        if need <= EPS_LOOSE {
            return out;
        }

        let mut banks: Vec<(usize, f64)> = firms
            .iter()
            .filter(|(_, f)| !f.is_dead() && f.id != FOREIGN_TRADER_ID && f.is_bank())
            .filter_map(|(&id, f)| {
                let bank = f.bank()?;
                let lendable = bank.lendable_cash(f.holding(coin));
                (lendable > EPS_LOOSE).then_some((id, bank.bond_rate()))
            })
            .collect();
        banks.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

        let best_bank_rate = banks.first().map(|(_, r)| *r);
        let banks_cheaper = best_bank_rate.is_some_and(|r| r <= self.foreign_rate);

        let borrow_banks = |nation: &mut Nation, firms: &mut HashMap<usize, Firm>, need: &mut f64, out: &mut BorrowOutcome| {
            for &(fid, rate) in &banks {
                if *need <= EPS_LOOSE {
                    break;
                }
                let Some(firm) = firms.get_mut(&fid) else {
                    continue;
                };
                let cash = firm.holding(coin);
                let Some(lendable) = firm.bank().map(|b| b.lendable_cash(cash)) else {
                    continue;
                };
                let take = need.min(lendable);
                if take <= EPS_LOOSE {
                    continue;
                }
                let actual = firm.release_good(coin, take);
                if actual > EPS_LOOSE {
                    nation.receive(coin, actual);
                    nation.record_bond(Actor::Firm(fid), actual, rate);
                    out.from_banks += actual;
                    *need = (*need - actual).max(0.0);
                }
            }
        };

        if banks_cheaper {
            borrow_banks(self, firms, &mut need, &mut out);
            if need > EPS_LOOSE {
                let got = self.borrow_from_foreign(coin, need);
                out.from_foreign += got;
                need = (need - got).max(0.0);
            }
        } else {
            let got = self.borrow_from_foreign(coin, need);
            out.from_foreign += got;
            need = (need - got).max(0.0);
            if need > EPS_LOOSE {
                borrow_banks(self, firms, &mut need, &mut out);
            }
        }

        // Last-resort fallback: printed fiat debt.
        if need > EPS_LOOSE {
            let minted = self.print_debt_capped(coin, need);
            out.minted += minted;
        }
        out
    }

    /// Pays down outstanding printed debt using treasury coin above `reserve_floor`.
    ///
    /// Returns the coin removed from circulation (caller must book it as a
    /// ledger sink on `day.coins[coin].destroyed`).
    pub fn service_debt(&mut self, coin: usize, reserve_floor: f64) -> f64 {
        if self.debt <= 0.0 {
            return 0.0;
        }
        let have = self.holding(coin);
        let avail = (have - reserve_floor.max(0.0)).max(0.0);
        let repay = self.debt.min(avail);
        if repay <= 0.0 {
            return 0.0;
        }
        let paid = self.pay_out(coin, repay);
        if paid > 0.0 {
            self.debt = (self.debt - paid).max(0.0);
            self.last_day.debt_paid += paid;
        }
        paid
    }

    /// Services all sovereign debt (domestic bonds, foreign debt, and printed debt)
    /// using treasury coin above `reserve_floor`.
    ///
    /// - Domestic bond coupons & principal are transferred to bondholder firms (no coin destroyed).
    /// - Foreign debt payments leave the economy (caller books `border_out`).
    /// - Printed debt repayments are retired (caller books `destroyed`).
    /// - Updates `foreign_rate` based on utilization and foreign repayment.
    pub fn service_debt_with_firms(
        &mut self,
        coin: usize,
        reserve_floor: f64,
        firms: &mut HashMap<usize, Firm>,
    ) -> DebtServiceOutcome {
        let mut out = DebtServiceOutcome::default();
        let mut avail = (self.holding(coin) - reserve_floor.max(0.0)).max(0.0);

        // 1. Domestic bonds: pay coupon interest first, then principal.
        let mut bonds = std::mem::take(&mut self.bonds);
        let mut remaining_bonds = Vec::with_capacity(bonds.len());
        for mut bond in bonds.drain(..) {
            if bond.principal <= EPS_LOOSE {
                continue;
            }
            let coupon = bond.principal * bond.rate.max(0.0);
            let pay_coupon = avail.min(coupon);
            let unpaid_coupon = (coupon - pay_coupon).max(0.0);
            bond.principal += unpaid_coupon;
            let avail_after_coupon = (avail - pay_coupon).max(0.0);
            let pay_prin = avail_after_coupon.min(bond.principal);
            let total_pay = pay_coupon + pay_prin;
            if total_pay > EPS_LOOSE {
                if let Actor::Firm(fid) = bond.holder {
                    if let Some(firm) = firms.get_mut(&fid) {
                        if !firm.is_dead() {
                            let actual = self.pay_out(coin, total_pay);
                            if actual > EPS_LOOSE {
                                firm.receive_good(coin, actual);
                                let int_paid = actual.min(pay_coupon);
                                let prin_paid = (actual - int_paid).max(0.0).min(bond.principal);
                                bond.principal = (bond.principal - prin_paid).max(0.0);
                                if let Some(bank) = firm.bank_mut() {
                                    bank.record_bond_interest(int_paid);
                                }
                                out.bonds_paid += actual;
                                avail = (avail - actual).max(0.0);
                            }
                        }
                    }
                }
            }
            if bond.principal > EPS_LOOSE {
                remaining_bonds.push(bond);
            }
        }
        self.bonds = remaining_bonds;

        // 2. Foreign debt: coin leaves over the border (`border_out`).
        if self.foreign_debt > EPS_LOOSE && avail > EPS_LOOSE {
            let repay = self.foreign_debt.min(avail);
            let paid = self.pay_out(coin, repay);
            if paid > EPS_LOOSE {
                self.foreign_debt = (self.foreign_debt - paid).max(0.0);
                out.foreign_paid += paid;
                avail = (avail - paid).max(0.0);
            }
        }

        // 3. Printed fiat debt: coin retired (`destroyed`).
        if self.debt > EPS_LOOSE && avail > EPS_LOOSE {
            let repay = self.debt.min(avail);
            let paid = self.pay_out(coin, repay);
            if paid > EPS_LOOSE {
                self.debt = (self.debt - paid).max(0.0);
                out.printed_destroyed += paid;
            }
        }

        self.last_day.debt_paid += out.total();
        self.update_foreign_rate(out.foreign_paid);
        out
    }

    /// Daily spending envelope `(total_budget, military_budget, subsidy_budget)`
    /// derived from rolling revenue, excess treasury above the target cash
    /// buffer, personality shares, and `debt_brake`.
    ///
    /// During Full Default (`debt_crisis && interest_crisis`), all secondary
    /// expenses (military, subsidies, ruler dividends, and future institutional
    /// transfers) collapse to `0.0` while the government attempts to salvage
    /// solvency.
    pub fn budget_envelope(&self, coin: usize) -> (f64, f64, f64) {
        if self.in_full_default() {
            // TODO(future): when institutional transfers/stipends are funded
            // from the national budget, collapse those here as well.
            return (0.0, 0.0, 0.0);
        }
        let buffer_target = self.revenue_ema * self.personality.gov_buffer_days();
        let excess = (self.holding(coin) - buffer_target).max(0.0);
        let base = self.revenue_ema + excess * EXCESS_BUFFER_SPEND_SHARE;
        let total = (base * self.debt_brake).max(0.0);
        let military = total * self.personality.gov_military_share();
        let subsidy = total * self.personality.gov_subsidy_share();
        (total, military, subsidy)
    }

    /// Multiple of the cash buffer the treasury keeps reserved before the
    /// ruler dividend skims surplus. Kept at or above the GoodwillDisbursement
    /// thresholds (1.15x / 1.6x buffer) so daily dividends do not starve it.
    pub const RULER_DIVIDEND_RESERVE_MULT: f64 = 1.6;

    /// Pays a remainder dividend to the ruler pop out of treasury surplus
    /// above RULER_DIVIDEND_RESERVE_MULT times the target cash buffer once
    /// debt is cleared.
    pub fn pay_ruler_dividend(
        &mut self,
        coin: usize,
        pops: &mut HashMap<usize, crate::game::pop::Pop>,
    ) -> f64 {
        if self.total_debt() > EPS_LOOSE || self.in_full_default() {
            return 0.0;
        }
        let Some(ruler_id) = self.ruler else { return 0.0; };
        let Some(pop) = pops.get_mut(&ruler_id) else { return 0.0; };
        // Reserve the disbursement headroom: only skim surplus above
        // RULER_DIVIDEND_RESERVE_MULT * buffer_target, so the treasury can
        // stay above the GoodwillDisbursement threshold between law reviews.
        let buffer_target = (self.revenue_ema * self.personality.gov_buffer_days()).max(MIN_CASH_BUFFER);
        let surplus = (self.holding(coin) - buffer_target * Self::RULER_DIVIDEND_RESERVE_MULT).max(0.0);
        if surplus <= EPS_LOOSE {
            return 0.0;
        }
        let decen = (1.0 - self.personality.centralization.clamp(-1.0, 1.0)) * 0.5;
        let share = (self.ruler_share.clamp(0.0, 1.0) + RULER_DIVIDEND_DECENTRALIZED_BONUS * decen).clamp(RULER_DIVIDEND_MIN_SHARE, RULER_DIVIDEND_MAX_SHARE);
        let paid = self.pay_out(coin, surplus * share);
        if paid > 0.0 {
            pop.receive_payment(coin, paid);
            self.last_day.ruler_dividend += paid;
        }
        paid
    }

    /// # Accrue Interest
    ///
    /// Adds one day's interest to printed debt and foreign debt.
    /// Domestic bond coupons are settled (or capitalized) in [`Self::service_debt_with_firms`].
    pub fn accrue_interest(&mut self) {
        if self.debt > 0.0 {
            self.debt += self.debt * self.interest_rate;
        }
        if self.foreign_debt > 0.0 {
            self.foreign_debt += self.foreign_debt * self.foreign_rate;
        }
    }

    /// Base number of consecutive days a nation has in Full Default to salvage
    /// its finances before completing total default and regime collapse.
    pub const DEFAULT_GRACE_BASE_DAYS: f64 = 30.0;

    /// True when either crisis flag (`debt_crisis` or `interest_crisis`) is active.
    pub fn in_budgetary_crisis(&self) -> bool {
        self.debt_crisis || self.interest_crisis
    }

    /// True when both crisis flags (`debt_crisis` and `interest_crisis`) are active
    /// (Full Default / last-chance solvency window).
    pub fn in_full_default(&self) -> bool {
        self.debt_crisis && self.interest_crisis
    }

    /// # Check Crises
    ///
    /// Sets the two crisis flags.
    ///
    /// `gdp` is a rough daily product measure (sum of traded value or
    /// similar). `tax_revenue` is coin collected today.
    /// Total debt > GDP -> `debt_crisis`. Interest due > tax_revenue -> `interest_crisis`.
    /// Either flag triggers a Budgetary Crisis; both true triggers Full Default.
    pub fn check_crises(&mut self, gdp: f64, tax_revenue: f64) {
        let interest_due = self.daily_interest_due();
        self.debt_crisis = self.total_debt() > gdp.max(0.0);
        self.interest_crisis = interest_due > tax_revenue.max(0.0);
    }

    /// # Apply Crises
    ///
    /// Applies daily fiscal and political pressure from [`Self::check_crises`].
    pub fn apply_crises(&mut self) {
        let base = BASE_INTEREST_RATE;
        if self.in_full_default() {
            self.interest_rate = (self.interest_rate * CRISIS_RATE_STEP_UP).min(base * FULL_DEFAULT_RATE_CAP_MULT);
            self.legitimacy_push -= FULL_DEFAULT_LEGITIMACY_HIT;
            self.authority_push -= FULL_DEFAULT_AUTHORITY_HIT;
        } else if self.in_budgetary_crisis() {
            self.interest_rate = (self.interest_rate * CRISIS_RATE_STEP_UP).min(base * BUDGETARY_RATE_CAP_MULT);
            self.legitimacy_push -= BUDGETARY_LEGITIMACY_HIT;
            self.authority_push -= BUDGETARY_AUTHORITY_HIT;
        } else {
            self.interest_rate = (self.interest_rate * CRISIS_RATE_RELAX).max(base);
        }
    }

    /// Days the nation gets in Full Default to salvage its position before
    /// completing total default.
    pub fn default_grace_days(&self, avg_mood: f64) -> u64 {
        let leg = self.legitimacy.clamp(0.0, 1.0);
        let auth = self.authority.clamp(0.0, 1.0);
        let mood = avg_mood.clamp(0.0, 1.0);
        let composite = (leg + auth + mood) / 3.0;
        let mult = GRACE_MULT_BASE + composite;
        (Self::DEFAULT_GRACE_BASE_DAYS * mult).round().max(1.0) as u64
    }

    /// Advances the Full Default countdown by one day (without bank write-off notifications).
    pub fn step_default_countdown(&mut self, day: u64, avg_mood: f64) -> bool {
        if !self.in_full_default() {
            self.full_default_days = 0;
            return false;
        }
        self.full_default_days = self.full_default_days.saturating_add(1);
        if self.full_default_days >= self.default_grace_days(avg_mood) {
            self.complete_default(day);
            return true;
        }
        false
    }

    /// Advances the Full Default countdown by one day, notifying bank bondholders
    /// of bond write-offs if total default completes.
    pub fn step_default_countdown_with_firms(
        &mut self,
        day: u64,
        avg_mood: f64,
        firms: &mut HashMap<usize, Firm>,
    ) -> bool {
        if !self.in_full_default() {
            self.full_default_days = 0;
            return false;
        }
        self.full_default_days = self.full_default_days.saturating_add(1);
        if self.full_default_days >= self.default_grace_days(avg_mood) {
            self.complete_default_with_firms(day, firms);
            return true;
        }
        false
    }

    /// Completes a total sovereign default and books bond write-off losses on
    /// every domestic bank that held this nation's bonds.
    pub fn complete_default_with_firms(&mut self, day: u64, firms: &mut HashMap<usize, Firm>) {
        for bond in &self.bonds {
            if let Actor::Firm(fid) = bond.holder {
                if let Some(firm) = firms.get_mut(&fid) {
                    if let Some(bank) = firm.bank_mut() {
                        bank.record_bond_default(bond.principal);
                    }
                }
            }
        }
        self.complete_default(day);
    }

    /// Completes a total sovereign default:
    /// 1. Closes all non-revenue / expense laws, clears active decrees, zeros military target.
    /// 2. Cancels all printed debt, domestic bonds, and foreign debt, and spikes `foreign_rate`.
    /// 3. Records the default in [`Self::law_history`].
    /// 4. Triggers radical government upheaval via [`Self::on_regime_collapse`].
    pub fn complete_default(&mut self, day: u64) {
        self.ensure_module_stats();
        let mut closed_spending = 0usize;
        for idx in (0..self.modules.len()).rev() {
            if !Self::is_revenue_tax(&self.modules[idx]) {
                self.remove_module(idx);
                closed_spending += 1;
            }
        }
        self.active_decrees.clear();
        self.military.target_size = 0.0;
        self.enforcement_pressure = 0.0;

        let cancelled_debt = self.total_debt();
        self.debt = 0.0;
        self.bonds.clear();
        self.foreign_debt = 0.0;
        self.interest_rate = BASE_INTEREST_RATE;
        self.foreign_rate = (self.foreign_rate * FOREIGN_DEFAULT_SPIKE_MULT)
            .clamp(FOREIGN_RATE_MIN, FOREIGN_RATE_MAX);
        self.debt_crisis = false;
        self.interest_crisis = false;
        self.debt_brake = 1.0;
        self.full_default_days = 0;
        self.default_count = self.default_count.saturating_add(1);

        self.law_history.push(LawChange {
            day,
            action: LawAction::Defaulted,
            summary: format!(
                "Total default #{}: cancelled {:.1} debt, closed {} spending law(s)",
                self.default_count, cancelled_debt, closed_spending
            ),
            authority_cost: 0.0,
            reason: "full default grace period expired; regime collapse".to_string(),
        });

        self.on_regime_collapse(day);
    }

    /// Radical government upheaval hook triggered by [`Self::complete_default`].
    fn on_regime_collapse(&mut self, _day: u64) {
        let flip = |v: f64| -> f64 {
            if v.abs() < REGIME_FLIP_DEADZONE {
                if v >= 0.0 { -REGIME_FLIP_FALLBACK } else { REGIME_FLIP_FALLBACK }
            } else {
                (-v).clamp(-1.0, 1.0)
            }
        };
        self.personality.aggression = flip(self.personality.aggression);
        self.personality.novelty = flip(self.personality.novelty);
        self.personality.centralization = flip(self.personality.centralization);
        self.personality.intervention = flip(self.personality.intervention);

        self.legitimacy = POST_COLLAPSE_LEGITIMACY;
        self.authority = POST_COLLAPSE_AUTHORITY;
        self.legitimacy_push = 0.0;
        self.authority_push = 0.0;
    }
}
