//! # Finance Data
//!
//! Read-only Finance screen snapshot. Built only while the screen is open.
//! History is a bounded ring of daily totals and per-bank samples, recorded
//! every day and kept to [finance.history_days], at most 200 days.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use simpler_economy::game::econ_module::EconomicModuleKind;
use simpler_economy::playstate::PlayState;

/// One day of finance totals.
#[derive(Debug, Clone, PartialEq)]
pub struct FinanceDay {
    pub day: u64,
    pub total_coin: f64,
    pub savings_deposits: f64,
    pub total_loans: f64,
}

/// One savings bank row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FinanceBankRow {
    pub firm: usize,
    pub is_checking: bool,
    pub name: String,
    pub bank_type: String,
    pub fiduciary: String,
    pub fiduciary_outstanding: f64,
    pub target_ratio: f64,
    pub deposit_rate: f64,
    pub loan_rate: f64,
    pub reserve_ratio: f64,
    pub cash: f64,
    pub deposits: f64,
    pub loans: f64,
    pub arrears_share: f64,
    pub fulfillment: f64,
    pub status: String,
    pub host: String,
    pub condition: crate::finance_bank_data::BankStatus,
    pub reasons: Vec<String>,
    pub required_ratio: f64,
    pub age: u32,
    pub player_deposits: f64,
    pub player_loans: f64,
    /// Outstanding loans on this bank.
    pub loan_count: u32,
}

/// Player cash, savings deposits and loans.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FinanceAccounts {
    pub pop_cash: Option<f64>,
    pub pop_savings: f64,
    pub pop_checking: f64,
    pub pop_loans: f64,
    pub firm_cash: Option<f64>,
    pub firm_savings: f64,
    pub firm_checking: f64,
    pub firm_loans: f64,
}

/// Finance screen contents for one day.
#[derive(Debug, Clone, PartialEq)]
pub struct FinanceScreenSnapshot {
    pub day: u64,
    pub total_coin: f64,
    pub cash_on_hand: f64,
    pub savings_deposits: f64,
    pub checking_deposits: f64,
    pub fiduciary_created: f64,
    pub fiduciary_created_today: f64,
    pub fiduciary_destroyed_today: f64,
    pub total_loans: f64,
    pub avg_deposit_rate: Option<f64>,
    pub avg_loan_rate: Option<f64>,
    pub arrears_share: f64,
    pub loan_defaults: f64,
    pub banks: Vec<FinanceBankRow>,
    pub accounts: FinanceAccounts,
    pub history: Arc<Vec<FinanceDay>>,
    /// Whether the player uses manual savings banking.
    pub manual: bool,
    /// Savings bank the player chose, if any.
    pub preferred_bank: Option<usize>,
    /// Checking bank the player chose, if any.
    pub preferred_checking_bank: Option<usize>,
    /// Shared daily history of every bank, for the selected bank's charts.
    pub bank_history: crate::finance_bank_data::BankHistory,
    /// Loans originated in the history window, newest first.
    pub recent_loans: Vec<crate::finance_bank_data::LoanRecord>,
    /// Recent loans and deposits by bank, for the per-bank chart view.
    pub recent_accounts: BTreeMap<usize, crate::finance_bank_data::RecentBankAccounts>,
    /// Recent loans and deposits of each checking bank, by firm id.
    pub recent_checking_accounts: BTreeMap<usize, crate::finance_bank_data::RecentBankAccounts>,
}

/// Bounded daily finance history.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FinanceHistory {
    days: VecDeque<FinanceDay>,
    banks: crate::finance_bank_data::BankHistory,
}

impl FinanceHistory {
    /// # Record
    ///
    /// Appends today's totals when the day is new, and drops days beyond
    /// the configured history length. [state] is the play state. Returns
    /// nothing.
    pub fn record(&mut self, state: &PlayState) {
        let day = state.turn;
        if self.days.back().is_some_and(|last| last.day == day) {
            return;
        }
        let snap = totals(state);
        self.days.push_back(FinanceDay {
            day,
            total_coin: snap.0,
            savings_deposits: snap.1,
            total_loans: snap.2,
        });
        let keep = state.factuals.config.finance.history_days.clamp(1, 200) as usize;
        self.banks.record(state, keep);
        while self.days.len() > keep {
            self.days.pop_front();
        }
    }

    /// # Refresh Loans
    ///
    /// Updates today's originated-loan list after a later capture on the
    /// same day, without adding another daily sample.
    pub fn refresh_loans(&mut self, state: &PlayState) {
        let keep = state.factuals.config.finance.history_days.clamp(1, 200) as usize;
        self.banks.record_loans(state, keep);
    }

    /// # Bank Accounts
    ///
    /// Returns the recent loans and deposits of bank [firm] in [state].
    pub fn bank_accounts(&self, state: &PlayState, firm: usize) -> crate::finance_bank_data::RecentBankAccounts {
        self.banks.recent_accounts(state, firm)
    }

    /// # Checking Bank Accounts
    ///
    /// Returns the recent loans and deposits of firm [firm]'s checking bank.
    pub fn checking_bank_accounts(&self, state: &PlayState, firm: usize) -> crate::finance_bank_data::RecentBankAccounts {
        self.banks.recent_accounts_for(state, firm, true)
    }

    /// # Last Day
    ///
    /// Returns the latest day recorded, or None before the first record.
    pub fn last_day(&self) -> Option<u64> {
        self.days.back().map(|d| d.day)
    }

    /// # Screen
    ///
    /// Builds the Finance screen snapshot from [state] and this history.
    pub fn screen(&self, state: &PlayState) -> FinanceScreenSnapshot {
        let mut snap = build(state);
        snap.history = Arc::new(self.days.iter().cloned().collect());
        // Banks closed within the grace period remain visible as closed rows.
        let mut live: std::collections::BTreeSet<(usize, bool)> = snap.banks.iter().map(|b| (b.firm, b.is_checking)).collect();
        // Expired closed banks still attached must not reappear from history.
        for firm in state.actors.firms.values() {
            if firm.bank().is_some_and(|b| b.is_closed()) {
                live.insert((firm.id, false));
            }
            if firm.checking_bank().is_some_and(|cb| cb.is_closed()) {
                live.insert((firm.id, true));
            }
        }
        for (&id, k) in self.banks.known().iter().chain(self.banks.known_checking().iter()) {
            if live.contains(&(id, k.is_checking)) {
                continue;
            }
            let (closed_day, last, age) = k.closed.unwrap_or((state.turn, crate::finance_bank_data::BankDaySample { firm: id, is_checking: k.is_checking, day: state.turn, ..Default::default() }, 0));
            if !crate::finance_bank_data::closed_bank_visible(closed_day, state.turn) {
                continue;
            }
            let reason = match state.actors.firms.get(&id) {
                Some(f) if !f.is_dead() => "bank module removed",
                _ => "host firm closed",
            };
            let kind = if k.is_checking { EconomicModuleKind::CheckingBank } else { EconomicModuleKind::Bank };
            snap.banks.push(FinanceBankRow {
                firm: id,
                is_checking: k.is_checking,
                name: k.name.clone(),
                host: k.host.clone(),
                bank_type: kind.name().to_string(),
                fiduciary: "Off".into(),
                deposit_rate: last.deposit_rate,
                loan_rate: last.loan_rate,
                reserve_ratio: 0.0,
                cash: 0.0,
                deposits: 0.0,
                loans: 0.0,
                arrears_share: 0.0,
                status: format!("Closed: {reason}"),
                condition: crate::finance_bank_data::BankStatus::Closed,
                reasons: vec![format!("{reason} (day {closed_day})")],
                age,
                loan_count: 0,
                ..Default::default()
            });
        }
        snap.banks.sort_by_key(|b| (b.firm, b.is_checking));
        snap.recent_loans = self.banks.recent_loans();
        snap.recent_accounts = snap.banks.iter().filter(|b| !b.is_checking).map(|b| (b.firm, self.banks.recent_accounts(state, b.firm))).collect();
        snap.recent_checking_accounts = snap.banks.iter().filter(|b| b.is_checking).map(|b| (b.firm, self.banks.recent_accounts_for(state, b.firm, true))).collect();
        snap.bank_history = self.banks.clone();
        snap
    }
}

/// # Totals
///
/// Total coin, savings deposits and total loans in [state].
fn totals(state: &PlayState) -> (f64, f64, f64) {
    let coin = state.market.principal();
    let mut total_coin = 0.0;
    if let Some(coin) = coin {
        for pop in state.actors.pops.values() {
            total_coin += pop.holding(coin);
        }
        for firm in state.actors.firms.values() {
            if !firm.is_dead() {
                total_coin += firm.holding(coin);
            }
        }
        for nation in state.actors.nations.values() {
            total_coin += nation.property.get(&coin).copied().unwrap_or(0.0);
        }
        for inst in state.actors.institutions.values() {
            total_coin += inst.holding(coin);
        }
    }
    let mut deposits = 0.0;
    let mut loans = 0.0;
    for firm in state.actors.firms.values().filter(|f| !f.is_dead()) {
        if let Some(bank) = firm.bank() {
            deposits += bank.total_deposits();
            loans += bank.total_loans();
        }
        if let Some(cb) = firm.checking_bank() {
            loans += cb.total_loans();
        }
    }
    (total_coin, deposits, loans)
}

/// # Build
///
/// Builds the Finance screen snapshot for [state], without history.
fn build(state: &PlayState) -> FinanceScreenSnapshot {
    let coin = state.market.principal();
    let (total_coin, savings_deposits, total_loans) = totals(state);
    let mut banks = Vec::new();
    let mut deposit_weighted = 0.0;
    let mut loan_weighted = 0.0;
    let mut arrears_principal = 0.0;
    let mut loan_defaults = 0.0;
    let mut checking_deposits = 0.0;
    let mut cb_firms: Vec<_> = state.actors.firms.values().filter(|f| f.checking_bank().is_some() && (!f.is_dead() || f.checking_bank().is_some_and(|cb| cb.closing || !cb.closure_note.is_empty() || (cb.is_closed() && cb.has_outstanding_fiduciary())))).collect();
    cb_firms.sort_by_key(|f| f.id);
    for firm in cb_firms {
        let Some(cb) = firm.checking_bank() else { continue };
        if cb.is_closed() {
            let closed = cb.closed_on.unwrap_or(state.turn).min(state.turn);
            if cb.has_outstanding_fiduciary() || crate::finance_bank_data::closed_bank_visible(closed, state.turn) {
                let note = if cb.closure_note.is_empty() { "bank closed".to_string() } else { cb.closure_note.clone() };
                let (name, host) = crate::finance_bank_data::checking_bank_names(firm);
                banks.push(FinanceBankRow {
                    firm: firm.id,
                    is_checking: true,
                    name,
                    bank_type: EconomicModuleKind::CheckingBank.name().to_string(),
                    fiduciary: if cb.has_outstanding_fiduciary() { "Fid".into() } else { "Off".into() },
                    fiduciary_outstanding: cb.get_fiduciary_outstanding(),
                    deposit_rate: cb.get_deposit_rate(),
                    loan_rate: cb.loan_rate,
                    status: format!("Closed: {note}"),
                    host,
                    condition: crate::finance_bank_data::BankStatus::Closed,
                    reasons: vec![format!("{note} (day {closed})")],
                    required_ratio: 1.0,
                    age: cb.age_days,
                    ..Default::default()
                });
            }
            continue;
        }
        let cash = coin.map(|c| firm.holding(c)).unwrap_or(0.0);
        let deposits = cb.total_deposits();
        let loans = cb.total_loans();
        if !firm.is_dead() {
            checking_deposits += deposits;
        }
        loan_weighted += cb.loan_rate * loans;
        arrears_principal += cb.arrears_share() * loans;
        loan_defaults += cb.stats.defaults;
        let reserve_ratio = cb.actual_reserve_ratio(cash);
        let reasons = crate::finance_bank_data::checking_trouble_reasons(cb, cash, state.factuals.config.finance.troubled_arrears_ratio, state.factuals.get_finance_config().checking_trouble_shortfall_ratio);
        let (condition, status) = if cb.closing {
            (crate::finance_bank_data::BankStatus::Closing, format!("Closing (day {})", cb.closing_days))
        } else if !cb.enabled && !cb.has_unsettled_obligations() {
            (crate::finance_bank_data::BankStatus::Closed, if cb.closure_note.is_empty() { "Closed".into() } else { cb.closure_note.clone() })
        } else if !reasons.is_empty() {
            (crate::finance_bank_data::BankStatus::Troubled, format!("Troubled: {}", reasons.join(", ")))
        } else {
            (crate::finance_bank_data::BankStatus::Healthy, "Healthy".into())
        };
        let (name, host) = crate::finance_bank_data::checking_bank_names(firm);
        let sample = crate::finance_bank_data::sample_checking_bank(state, firm, cb);
        banks.push(FinanceBankRow {
            firm: firm.id,
            is_checking: true,
            name,
            bank_type: EconomicModuleKind::CheckingBank.name().to_string(),
            fiduciary: if cb.fiduciary_enabled { "Fid".into() } else { "Off".into() },
            fiduciary_outstanding: cb.get_fiduciary_outstanding(),
            target_ratio: if cb.fiduciary_enabled { cb.get_target_reserve_ratio() } else { 1.0 },
            deposit_rate: cb.deposit_rate,
            loan_rate: cb.loan_rate,
            reserve_ratio,
            cash,
            deposits,
            loans,
            arrears_share: cb.arrears_share(),
            fulfillment: cb.clerical_fulfillment,
            status,
            host,
            condition,
            reasons,
            required_ratio: if cb.fiduciary_enabled { cb.get_reserve_floor() } else { 1.0 },
            age: cb.age_days,
            player_deposits: sample.player_deposits,
            player_loans: sample.player_loans,
            loan_count: cb.loans.len() as u32,
        });
    }
    let mut firms: Vec<_> = state.actors.firms.values().filter(|f| f.bank().is_some() && (!f.is_dead() || f.bank().is_some_and(|b| b.closing || !b.closure_note.is_empty()))).collect();
    firms.sort_by_key(|f| f.id);
    for firm in firms {
        let Some(bank) = firm.bank() else { continue };
        if bank.is_closed() {
            let closed = bank.closed_on.unwrap_or(state.turn);
            let closed = closed.min(state.turn);
            if crate::finance_bank_data::closed_bank_visible(closed, state.turn) {
                let note = if bank.closure_note.is_empty() { "bank closed".to_string() } else { bank.closure_note.clone() };
                banks.push(FinanceBankRow {
                    firm: firm.id,
                    name: crate::finance_bank_data::bank_names(firm).0,
                    host: crate::finance_bank_data::bank_names(firm).1,
                    bank_type: EconomicModuleKind::Bank.name().to_string(),
                    fiduciary: "Off".into(),
                    deposit_rate: bank.deposit_rate,
                    loan_rate: bank.loan_rate,
                    status: format!("Closed: {note}"),
                    condition: crate::finance_bank_data::BankStatus::Closed,
                    reasons: vec![format!("{note} (day {closed})")],
                    required_ratio: bank.reserve_ratio.clamp(0.0, 1.0),
                    age: firm.age,
                    ..Default::default()
                });
            }
            continue;
        }
        let cash = coin.map(|c| firm.holding(c)).unwrap_or(0.0);
        let deposits = bank.total_deposits();
        let loans = bank.total_loans();
        deposit_weighted += bank.deposit_rate * deposits;
        loan_weighted += bank.loan_rate * loans;
        arrears_principal += bank.arrears_share() * loans;
        loan_defaults += bank.stats.loan_defaults;
        let reserve_ratio = if deposits > 0.0 { cash / deposits } else { 0.0 };
        let factuals_arrears = state.factuals.config.finance.troubled_arrears_ratio;
        let bank_sample = crate::finance_bank_data::sample_bank(state, firm, bank);
        let player_deposits = bank_sample.player_deposits;
        let player_loans = bank_sample.player_loans;
        banks.push(FinanceBankRow {
            firm: firm.id,
            is_checking: false,
            name: crate::finance_bank_data::bank_names(firm).0,
            bank_type: EconomicModuleKind::Bank.name().to_string(),
            fiduciary: "Off".into(),
            fiduciary_outstanding: bank.get_fiduciary_outstanding(),
            target_ratio: bank.reserve_ratio.clamp(0.0, 1.0),
            deposit_rate: bank.deposit_rate,
            loan_rate: bank.loan_rate,
            reserve_ratio,
            cash,
            deposits,
            loans,
            arrears_share: bank.arrears_share(),
            fulfillment: bank.fulfillment,
            status: {
                if !bank.closing && !bank.closure_note.is_empty() && bank.loans.is_empty() && bank.total_deposits() < 1e-6 {
                    format!("Closed: {}", bank.closure_note)
                } else if bank.closing {
                    format!(
                        "Closing: day {}, loans sold {:.0}, deposits repaid {:.0}, haircut {:.1}%{}",
                        bank.closing_days,
                        bank.loans_sold,
                        bank.deposits_repaid,
                        bank.haircut * 100.0,
                        if bank.closure_note.is_empty() { String::new() } else { format!(". {}", bank.closure_note) },
                    )
                } else {
                    let reasons = crate::finance_bank_data::trouble_reasons(bank, cash, factuals_arrears);
                    if reasons.is_empty() { "Healthy".into() } else { format!("Troubled: {}", reasons.join(", ")) }
                }
            },
            host: crate::finance_bank_data::bank_names(firm).1,
            condition: if !bank.closing && !bank.closure_note.is_empty() && bank.loans.is_empty() && bank.total_deposits() < 1e-6 {
                crate::finance_bank_data::BankStatus::Closed
            } else if bank.closing {
                crate::finance_bank_data::BankStatus::Closing
            } else if crate::finance_bank_data::trouble_reasons(bank, cash, factuals_arrears).is_empty() {
                crate::finance_bank_data::BankStatus::Healthy
            } else {
                crate::finance_bank_data::BankStatus::Troubled
            },
            reasons: crate::finance_bank_data::trouble_reasons(bank, cash, factuals_arrears),
            required_ratio: bank.reserve_ratio.clamp(0.0, 1.0),
            age: firm.age,
            player_deposits,
            player_loans,
            loan_count: bank.loans.len() as u32,
        });
    }
    for kept in state.market.get_retained_closed_checking_banks() {
        let cb = &kept.bank;
        if !cb.has_outstanding_fiduciary() {
            continue;
        }
        let closed = cb.closed_on.unwrap_or(state.turn).min(state.turn);
        let note = if cb.closure_note.is_empty() { "host firm closed".to_string() } else { cb.closure_note.clone() };
        banks.push(FinanceBankRow {
            firm: kept.firm,
            is_checking: true,
            name: format!("{} Checking Bank", kept.host_name),
            bank_type: EconomicModuleKind::CheckingBank.name().to_string(),
            fiduciary: "Fid".into(),
            fiduciary_outstanding: cb.get_fiduciary_outstanding(),
            deposit_rate: cb.get_deposit_rate(),
            loan_rate: cb.loan_rate,
            status: format!("Closed: {note}"),
            host: format!("{} (#{})", kept.host_name, kept.firm),
            condition: crate::finance_bank_data::BankStatus::Closed,
            reasons: vec![format!("{note} (day {closed})")],
            required_ratio: 1.0,
            age: cb.age_days,
            ..Default::default()
        });
    }
    let accounts = player_accounts(state, coin);
    FinanceScreenSnapshot {
        day: state.turn,
        total_coin,
        cash_on_hand: (total_coin - savings_deposits - checking_deposits).max(0.0),
        savings_deposits,
        checking_deposits,
        fiduciary_created: banks.iter().map(|b| b.fiduciary_outstanding).sum(),
        fiduciary_created_today: coin
            .and_then(|c| state.ledger.days.last().and_then(|d| d.coins.get(&c)))
            .map(|f| f.fiduciary_created)
            .unwrap_or(0.0),
        fiduciary_destroyed_today: coin
            .and_then(|c| state.ledger.days.last().and_then(|d| d.coins.get(&c)))
            .map(|f| f.fiduciary_retired_by_repayment + f.fiduciary_retired_by_bank + f.fiduciary_destroyed_on_failure + f.fiduciary_destroyed_by_deposit_haircut + f.fiduciary_destroyed_scattered)
            .unwrap_or(0.0),
        total_loans,
        avg_deposit_rate: (savings_deposits > 0.0).then_some(deposit_weighted / savings_deposits),
        avg_loan_rate: (total_loans > 0.0).then_some(loan_weighted / total_loans),
        arrears_share: if total_loans > 0.0 { arrears_principal / total_loans } else { 0.0 },
        loan_defaults,
        banks,
        accounts,
        history: Arc::new(Vec::new()),
        manual: state.market.player_banking.manual,
        bank_history: Default::default(),
        recent_loans: Vec::new(),
        recent_accounts: BTreeMap::new(),
        recent_checking_accounts: BTreeMap::new(),
        preferred_bank: state.market.player_banking.preferred_bank,
        preferred_checking_bank: state.market.player_banking.preferred_checking_bank,
    }
}

/// # Player Accounts
///
/// The player pop's and player firm's cash, savings deposits and loans.
fn player_accounts(state: &PlayState, coin: Option<usize>) -> FinanceAccounts {
    let mut accounts = FinanceAccounts::default();
    if let Some(id) = state.player_pop {
        if let Some(pop) = state.actors.pops.get(&id) {
            accounts.pop_cash = coin.map(|c| pop.holding(c));
            accounts.pop_savings = pop.bank_deposits();
        }
    }
    if let Some(id) = state.player_firm {
        if let Some(firm) = state.actors.firms.get(&id) {
            accounts.firm_cash = coin.map(|c| firm.holding(c));
        }
    }
    let pop = state.player_pop.map(simpler_economy::game::actor::Actor::Pop);
    let firm = state.player_firm.map(simpler_economy::game::actor::Actor::Firm);
    for bank_firm in state.actors.firms.values().filter(|f| !f.is_dead()) {
        let Some(bank) = bank_firm.bank() else { continue };
        if let Some(actor) = pop {
            accounts.pop_loans += bank.loans.iter().filter(|l| l.borrower == actor).map(|l| l.principal.max(0.0)).sum::<f64>();
        }
        if let Some(actor) = firm {
            accounts.firm_savings += bank.deposits.get(&actor).copied().unwrap_or(0.0).max(0.0);
            accounts.firm_loans += bank.loans.iter().filter(|l| l.borrower == actor).map(|l| l.principal.max(0.0)).sum::<f64>();
        }
    }
    accounts
}
