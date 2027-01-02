//! # Finance Bank History
//!
//! Read-only daily samples for each savings bank. Each day is one shared
//! immutable record, so carrying a day forward copies only the day's new
//! samples and at most 200 record handles.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use simpler_economy::game::actor::Actor;
use simpler_economy::game::econ_module::{Bank, CheckingBank, EconomicModule, BANK_MIN_AMOUNT};
use simpler_economy::game::firm::Firm;
use simpler_economy::playstate::PlayState;

/// Condition of a bank as shown in the bank list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BankStatus {
    #[default]
    Healthy,
    Troubled,
    Closing,
    Closed,
}

impl BankStatus {
    /// # Label
    ///
    /// Returns the display name of this status.
    pub fn label(self) -> &'static str {
        match self {
            Self::Healthy => "Healthy",
            Self::Troubled => "Troubled",
            Self::Closing => "Closing",
            Self::Closed => "Closed",
        }
    }
}

/// One bank's books on one day.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BankDaySample {
    pub firm: usize,
    pub is_checking: bool,
    pub day: u64,
    pub deposits: f64,
    pub loans: f64,
    pub cash: f64,
    pub required_reserves: f64,
    pub fiduciary_outstanding: f64,
    pub reserve_floor: f64,
    pub target_reserve_ratio: f64,
    pub arrears: f64,
    pub deposit_rate: f64,
    pub loan_rate: f64,
    pub player_deposits: f64,
    pub player_loans: f64,
    /// Number of outstanding loans on the bank's books.
    pub loan_count: u32,
    /// Healthy banks represented by this sample. Used by market-wide charts.
    pub healthy_banks: u32,
    /// Troubled banks represented by this sample.
    pub troubled_banks: u32,
    /// Closed banks still in the history window on this day.
    pub closed_banks: u32,
}

/// All banks' samples for one day, sorted by firm id.
#[derive(Debug, Clone, Default, PartialEq)]
struct BankDay {
    day: u64,
    samples: Vec<BankDaySample>,
}

/// Last known identity of a bank, kept while it is in the history window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KnownBank {
    pub firm_name: String,
    pub hosted: bool,
    pub name: String,
    pub host: String,
    pub is_checking: bool,
    /// The day the bank was found closed, with its last recorded books and age.
    pub closed: Option<(u64, BankDaySample, u32)>,
}

/// One loan a bank originated, kept while its day is in the history window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoanRecord {
    /// Day the loan was originated.
    pub day: u64,
    /// Firm that hosts the lending bank.
    pub bank: usize,
    pub borrower: String,
    /// Principal lent.
    pub amount: f64,
    /// Daily interest rate.
    pub rate: f64,
    pub term_days: u32,
}

/// Loans originated on one day, shared between snapshots.
#[derive(Debug, Clone, Default, PartialEq)]
struct LoanDay {
    day: u64,
    loans: Vec<LoanRecord>,
}

/// Bounded history of every bank.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BankHistory {
    days: VecDeque<Arc<BankDay>>,
    known: Arc<BTreeMap<usize, KnownBank>>,
    /// Checking bank identities, independent of savings banks on the same firm.
    known_checking: Arc<BTreeMap<usize, KnownBank>>,
    loans: VecDeque<Arc<LoanDay>>,
    checking_loans: VecDeque<Arc<LoanDay>>,
    deposits: DepositTracking,
    checking_deposits: DepositTracking,
}

/// # Is Hosted
///
/// Whether [firm] runs business modules other than its bank. A share
/// registry alone does not make a dedicated bank a hosted one.
pub fn is_hosted(firm: &Firm) -> bool {
    firm.econ_modules.iter().any(|m| !matches!(m, EconomicModule::Bank(_) | EconomicModule::CheckingBank(_) | EconomicModule::ShareRegistry(_)))
}


/// # Checking Bank Names
///
/// Returns the display name and host firm label for a checking bank on [firm].
pub fn checking_bank_names(firm: &Firm) -> (String, String) {
    let host = format!("{} (#{})", firm.name, firm.id);
    let name = format!("{} Checking Bank", firm.name);
    (name, host)
}

/// # Sample Checking Bank
///
/// Reads the books of checking bank [cb], hosted by [firm], into a day sample.
pub fn sample_checking_bank(state: &PlayState, firm: &Firm, cb: &CheckingBank) -> BankDaySample {
    let cash = state.market.principal().map(|c| firm.holding(c)).unwrap_or(0.0);
    let pop = state.player_pop.map(Actor::Pop);
    let player_firm = state.player_firm.map(Actor::Firm);
    let mut player_deposits = 0.0;
    for actor in [pop, player_firm].into_iter().flatten() {
        player_deposits += cb.balance_of(actor);
    }
    let mut loans = 0.0;
    let mut arrears = 0.0;
    let mut player_loans = 0.0;
    for loan in &cb.loans {
        let principal = loan.principal.max(0.0);
        loans += principal;
        if loan.arrears > 0 {
            arrears += principal;
        }
        if Some(loan.borrower) == pop || Some(loan.borrower) == player_firm {
            player_loans += principal;
        }
    }
    BankDaySample {
        firm: firm.id,
        is_checking: true,
        day: state.turn,
        deposits: cb.total_deposits(),
        loans,
        cash,
        required_reserves: cb.required_reserves(),
        fiduciary_outstanding: cb.get_fiduciary_outstanding(),
        reserve_floor: cb.get_reserve_floor(),
        target_reserve_ratio: cb.get_target_reserve_ratio(),
        arrears,
        deposit_rate: cb.deposit_rate,
        loan_rate: cb.loan_rate,
        player_deposits,
        player_loans,
        loan_count: cb.loans.len() as u32,
        healthy_banks: 0,
        troubled_banks: 0,
        closed_banks: 0,
    }
}

/// # Checking Trouble Reasons
///
/// Every reason automatic player banking treats checking bank [cb] as troubled.
pub fn checking_trouble_reasons(cb: &CheckingBank, cash: f64, arrears_ratio: f64, shortfall_tolerance: f64) -> Vec<String> {
    let mut reasons = Vec::new();
    if !cb.enabled || cb.closing {
        reasons.push("closed to new business".to_string());
    }
    if cb.is_reserve_short(cash, shortfall_tolerance) {
        reasons.push(if cb.fiduciary_enabled {
            "reserves below fiduciary floor".to_string()
        } else {
            "reserves below checking deposits".to_string()
        });
    }
    if cb.watched {
        reasons.push(format!("watched ({}d below floor)", cb.days_below_floor));
    }
    if cb.interbank_loans.iter().any(|o| o.overdue) {
        reasons.push("overdue interbank settlement".to_string());
    }
    if cb.arrears_share() + 1e-12 >= arrears_ratio.max(0.0) && cb.arrears_share() > 0.0 {
        reasons.push(format!("arrears {:.0}%", cb.arrears_share() * 100.0));
    }
    reasons
}

/// # Bank Names
///
/// Returns the bank name and the host firm label for [firm]. A firm that
/// runs other modules hosts the bank as an additional module.
pub fn bank_names(firm: &Firm) -> (String, String) {
    let host = format!("{} (#{})", firm.name, firm.id);
    let name = if is_hosted(firm) { format!("{} Savings Bank", firm.name) } else { host.clone() };
    (name, host)
}

/// # Sample Bank
///
/// Reads the books of [bank], hosted by [firm], into a day sample.
pub fn sample_bank(state: &PlayState, firm: &Firm, bank: &Bank) -> BankDaySample {
    let cash = state.market.principal().map(|c| firm.holding(c)).unwrap_or(0.0);
    let pop = state.player_pop.map(Actor::Pop);
    let player_firm = state.player_firm.map(Actor::Firm);
    let mut player_deposits = 0.0;
    for actor in [pop, player_firm].into_iter().flatten() {
        player_deposits += bank.deposits.get(&actor).copied().unwrap_or(0.0).max(0.0);
    }
    let mut loans = 0.0;
    let mut arrears = 0.0;
    let mut player_loans = 0.0;
    for loan in &bank.loans {
        let principal = loan.principal.max(0.0);
        loans += principal;
        if loan.arrears > 0 {
            arrears += principal;
        }
        if Some(loan.borrower) == pop || Some(loan.borrower) == player_firm {
            player_loans += principal;
        }
    }
    BankDaySample {
        firm: firm.id,
        is_checking: false,
        day: state.turn,
        deposits: bank.total_deposits(),
        loans,
        cash,
        required_reserves: bank.required_reserves(),
        fiduciary_outstanding: bank.get_fiduciary_outstanding(),
        reserve_floor: bank.reserve_ratio.clamp(0.0, 1.0),
        target_reserve_ratio: bank.reserve_ratio.clamp(0.0, 1.0),
        arrears,
        deposit_rate: bank.deposit_rate,
        loan_rate: bank.loan_rate,
        player_deposits,
        player_loans,
        loan_count: bank.loans.len() as u32,
        healthy_banks: 0,
        troubled_banks: 0,
        closed_banks: 0,
    }
}

/// # Borrower Label
///
/// Display name of loan [borrower] in [state].
fn borrower_label(state: &PlayState, borrower: Actor) -> String {
    match borrower {
        Actor::Pop(id) if state.player_pop == Some(id) => format!("Your pop ({id})"),
        Actor::Pop(id) => format!("Pop {id}"),
        Actor::Firm(id) if state.player_firm == Some(id) => state
            .actors
            .firms
            .get(&id)
            .map(|f| format!("Your firm: {}", f.name))
            .unwrap_or_else(|| format!("Your firm ({id})")),
        Actor::Firm(id) => state
            .actors
            .firms
            .get(&id)
            .map(|f| format!("{} ({id})", f.name))
            .unwrap_or_else(|| format!("Firm {id}")),
        Actor::Nation(id) => state
            .actors
            .nations
            .get(&id)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| format!("Government {id}")),
        Actor::Institution(id) => format!("Institution {id}"),
    }
}

/// # Trouble Reasons
///
/// Every reason automatic player banking treats [bank] as troubled, using
/// the same tests as the player banking policy.
/// Returns an empty list for a healthy bank.
pub fn trouble_reasons(bank: &Bank, cash: f64, arrears_ratio: f64) -> Vec<String> {
    let mut reasons = Vec::new();
    if !bank.enabled {
        reasons.push("closed to new business".to_string());
    }
    if bank.total_pending_withdrawals() > BANK_MIN_AMOUNT {
        reasons.push("queued withdrawals".to_string());
    }
    if cash + BANK_MIN_AMOUNT < bank.required_reserves() {
        reasons.push("below required reserves".to_string());
    }
    let arrears = bank.arrears_share();
    if arrears + 1e-12 >= arrears_ratio.max(0.0) && arrears > 0.0 {
        reasons.push(format!("arrears at or above {:.1}%", arrears_ratio.max(0.0) * 100.0));
    }
    reasons
}

impl BankDay {
    /// # Get
    ///
    /// Returns the sample of bank [firm] on this day, if recorded.
    fn get(&self, firm: usize) -> Option<&BankDaySample> {
        self.samples.iter().find(|s| s.firm == firm && !s.is_checking).or_else(|| self.samples.iter().find(|s| s.firm == firm))
    }

    fn get_kind(&self, firm: usize, is_checking: bool) -> Option<&BankDaySample> {
        self.samples.iter().find(|s| s.firm == firm && s.is_checking == is_checking)
    }
}

/// # Identity Changed
///
/// Whether [known] differs from the current identity of [firm], or the
/// bank had closed and is open again.
fn identity_changed(known: Option<&KnownBank>, firm: &Firm) -> bool {
    match known {
        Some(k) => k.closed.is_some() || k.firm_name != firm.name || k.hosted != is_hosted(firm),
        None => true,
    }
}

/// # Update Known
///
/// Updates the identities and closures of one bank kind ([is_checking])
/// from [today]'s samples. [previous] holds the preceding day's samples.
/// The map is copied only when a bank opens, closes, or changes identity.
fn update_known(known: &mut Arc<BTreeMap<usize, KnownBank>>, previous: Option<&Arc<BankDay>>, today: &BankDay, state: &PlayState, is_checking: bool) {
    let day = today.day;
    let changed = today.samples.iter().filter(|s| s.is_checking == is_checking).any(|sample| {
        state.actors.firms.get(&sample.firm).is_some_and(|firm| identity_changed(known.get(&sample.firm), firm))
    });
    let gone: Vec<usize> = known.iter()
        .filter(|(id, k)| k.closed.is_none() && today.get_kind(**id, is_checking).is_none())
        .map(|(id, _)| *id)
        .collect();
    if !changed && gone.is_empty() {
        return;
    }
    let known = Arc::make_mut(known);
    if changed {
        for sample in today.samples.iter().filter(|s| s.is_checking == is_checking) {
            let Some(firm) = state.actors.firms.get(&sample.firm) else { continue };
            if identity_changed(known.get(&sample.firm), firm) {
                let (name, host) = if is_checking { checking_bank_names(firm) } else { bank_names(firm) };
                known.insert(sample.firm, KnownBank {
                    firm_name: firm.name.clone(),
                    hosted: is_hosted(firm),
                    name,
                    host,
                    is_checking,
                    closed: None,
                });
            }
        }
    }
    for id in gone {
        let last = previous
            .and_then(|d| d.get_kind(id, is_checking).copied())
            .unwrap_or(BankDaySample { firm: id, is_checking, day, ..Default::default() });
        let firm = state.actors.firms.get(&id);
        let age = firm.map(|f| f.age).unwrap_or(0);
        let actual = if is_checking {
            firm.and_then(|f| f.checking_bank()).filter(|cb| cb.is_closed()).and_then(|cb| cb.closed_on)
        } else {
            firm.and_then(|f| f.bank()).filter(|b| b.is_closed()).and_then(|b| b.closed_on)
        }.filter(|d| *d != u64::MAX);
        if let Some(k) = known.get_mut(&id) {
            k.closed = Some((actual.unwrap_or(day).min(day), last, age));
        }
    }
}

impl BankHistory {
    /// # Record
    ///
    /// Records one sample per live bank in [state] for today and drops days
    /// beyond [keep]. Scans firms once and each bank's loans once. Banks
    /// that have closed stay known until their closure leaves the window.
    pub fn record(&mut self, state: &PlayState, keep: usize) {
        let day = state.turn;
        let mut samples = Vec::with_capacity(self.known.len() + self.known_checking.len());
        for firm in state.actors.firms.values() {
            if firm.is_dead() {
                continue;
            }
            let ratio = state.factuals.config.finance.troubled_arrears_ratio;
            if let Some(bank) = firm.bank().filter(|b| !b.is_closed()) {
                let mut sample = sample_bank(state, firm, bank);
                let cash = sample.cash;
                if trouble_reasons(bank, cash, ratio).is_empty() {
                    sample.healthy_banks = 1;
                } else {
                    sample.troubled_banks = 1;
                }
                samples.push(sample);
            }
            if let Some(cb) = firm.checking_bank().filter(|cb| !cb.is_closed()) {
                let mut sample = sample_checking_bank(state, firm, cb);
                let cash = sample.cash;
                if checking_trouble_reasons(cb, cash, ratio, state.factuals.get_finance_config().checking_trouble_shortfall_ratio).is_empty() {
                    sample.healthy_banks = 1;
                } else {
                    sample.troubled_banks = 1;
                }
                samples.push(sample);
            }
        }
        samples.sort_unstable_by_key(|s| (s.firm, s.is_checking));
        let today = BankDay { day, samples };
        update_known(&mut self.known, self.days.back(), &today, state, false);
        update_known(&mut self.known_checking, self.days.back(), &today, state, true);
        self.days.push_back(Arc::new(today));
        self.record_loans(state, keep);
        while self.days.len() > keep.max(1) {
            self.days.pop_front();
        }
        let first = self.days.front().map(|d| d.day).unwrap_or(day);
        // Keep expired closures only while recorded market history still
        // counts them; the bank list hides them after the grace period.
        let retained = |k: &KnownBank| k.closed.is_none_or(|(d, _, _)| {
            closed_bank_visible(d, day)
                || (d <= day && first <= day && first < d.saturating_add(simpler_economy::game::econ_module::CLOSED_BANK_GRACE_DAYS))
        });
        if !self.known.values().all(retained) {
            Arc::make_mut(&mut self.known).retain(|_, k| retained(k));
        }
        if !self.known_checking.values().all(retained) {
            Arc::make_mut(&mut self.known_checking).retain(|_, k| retained(k));
        }
    }

    /// # Record Loans
    ///
    /// Records loans originated today: outstanding loans whose age is 0.
    /// Loans are aged before new loans are made, so age 0 means originated
    /// today. Keeps only days still in the window.
    pub fn record_loans(&mut self, state: &PlayState, keep: usize) {
        let day = state.turn;
        let mut loans = Vec::new();
        for firm in state.actors.firms.values() {
            if firm.is_dead() {
                continue;
            }
            let Some(bank) = firm.bank() else { continue };
            for loan in &bank.loans {
                if loan.age != 0 || loan.principal <= 0.0 {
                    continue;
                }
                loans.push(LoanRecord {
                    day,
                    bank: firm.id,
                    borrower: borrower_label(state, loan.borrower),
                    amount: loan.principal,
                    rate: loan.rate,
                    term_days: loan.term_days,
                });
            }
        }
        if self.loans.back().is_some_and(|d| d.day == day) {
            // A later capture on the same day can include loans the player
            // originated while paused. Replace today's list.
            self.loans.pop_back();
        }
        self.loans.push_back(Arc::new(LoanDay { day, loans }));
        while self.loans.len() > keep.max(1) {
            self.loans.pop_front();
        }
        self.deposits.record(state);
        self.checking_deposits.is_checking = true;
        self.checking_deposits.record(state);
        let mut checking = Vec::new();
        for firm in state.actors.firms.values() {
            if firm.is_dead() {
                continue;
            }
            let Some(cb) = firm.checking_bank() else { continue };
            for loan in &cb.loans {
                if loan.age != 0 || loan.principal <= 0.0 {
                    continue;
                }
                checking.push(LoanRecord {
                    day,
                    bank: firm.id,
                    borrower: borrower_label(state, loan.borrower),
                    amount: loan.principal,
                    rate: loan.rate,
                    term_days: loan.term_days,
                });
            }
        }
        if self.checking_loans.back().is_some_and(|d| d.day == day) {
            self.checking_loans.pop_back();
        }
        self.checking_loans.push_back(Arc::new(LoanDay { day, loans: checking }));
        while self.checking_loans.len() > keep.max(1) {
            self.checking_loans.pop_front();
        }
    }

    /// # Recent Loans
    ///
    /// Loans originated in the history window, newest day first.
    pub fn recent_loans(&self) -> Vec<LoanRecord> {
        let mut out = Vec::new();
        for day in self.loans.iter().rev() {
            out.extend(day.loans.iter().cloned());
        }
        out
    }

    /// # Series
    ///
    /// Returns the recorded samples of bank [firm], oldest first, at most
    /// the history window long.
    pub fn series(&self, firm: usize) -> Vec<BankDaySample> {
        self.days.iter().filter_map(|d| d.get(firm).copied()).collect()
    }

    /// # Series For
    ///
    /// Returns the recorded samples for bank [firm] of kind [is_checking].
    pub fn series_for(&self, firm: usize, is_checking: bool) -> Vec<BankDaySample> {
        self.days.iter().filter_map(|d| d.get_kind(firm, is_checking).copied()).collect()
    }


    /// # Market Series
    ///
    /// One aggregate sample per recorded day, oldest first. Totals sum the
    /// banks recorded that day. Average rates are weighted by deposits and
    /// loans. Closed banks are counted from their closure day onward while
    /// they remain in the history window.
    pub fn market_series(&self) -> Vec<BankDaySample> {
        let mut out = Vec::with_capacity(self.days.len());
        for day in &self.days {
            let mut agg = BankDaySample { day: day.day, ..Default::default() };
            let mut deposit_weight = 0.0;
            let mut loan_weight = 0.0;
            let mut deposit_rates = 0.0;
            let mut loan_rates = 0.0;
            for s in &day.samples {
                agg.deposits += s.deposits;
                agg.loans += s.loans;
                agg.cash += s.cash;
                agg.required_reserves += s.required_reserves;
                agg.fiduciary_outstanding += s.fiduciary_outstanding;
                agg.arrears += s.arrears;
                agg.loan_count = agg.loan_count.saturating_add(s.loan_count);
                agg.healthy_banks = agg.healthy_banks.saturating_add(s.healthy_banks);
                agg.troubled_banks = agg.troubled_banks.saturating_add(s.troubled_banks);
                deposit_weight += s.deposits.max(0.0);
                loan_weight += s.loans.max(0.0);
                deposit_rates += s.deposit_rate * s.deposits.max(0.0);
                loan_rates += s.loan_rate * s.loans.max(0.0);
            }
            agg.deposit_rate = if deposit_weight > 0.0 { deposit_rates / deposit_weight } else { 0.0 };
            agg.loan_rate = if loan_weight > 0.0 { loan_rates / loan_weight } else { 0.0 };
            agg.closed_banks = self.known.values().chain(self.known_checking.values()).filter(|k| k.closed.is_some_and(|(closed, _, _)| closed <= day.day && closed_bank_visible(closed, day.day))).count() as u32;
            out.push(agg);
        }
        out
    }

    /// # Known
    ///
    /// Returns every bank still in the history window, by firm id.
    pub fn known(&self) -> &BTreeMap<usize, KnownBank> {
        &self.known
    }

    /// # Known Checking
    ///
    /// Returns every checking bank still in the history window, by firm id.
    pub fn known_checking(&self) -> &BTreeMap<usize, KnownBank> {
        &self.known_checking
    }
}

/// # Closed Bank Visible
///
/// Whether a bank whose closure finalized on [closed] is still within its
/// grace period on [today].
pub fn closed_bank_visible(closed: u64, today: u64) -> bool {
    today.saturating_sub(closed) < simpler_economy::game::econ_module::CLOSED_BANK_GRACE_DAYS
}

/// Number of days, including today, shown in a bank's recent account tables.
pub const RECENT_DAYS: u64 = 30;
/// Most entries shown in one recent account table.
pub const RECENT_LIMIT: usize = 50;

/// # Is Recent
///
/// Whether [day] falls within the [RECENT_DAYS] days ending today, [today].
pub fn is_recent(day: u64, today: u64) -> bool {
    day <= today && today - day < RECENT_DAYS
}

/// One recent loan or deposit increase at a single bank.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecentAccount {
    pub day: u64,
    /// Borrower or depositor name.
    pub actor: String,
    /// Outstanding principal of a loan, or the day's net deposit increase.
    pub amount: f64,
    pub rate: f64,
    /// Loan term in days; zero for deposits.
    pub term_days: u32,
    /// Deposit balance after the increase; zero for loans.
    pub balance: f64,
}

/// Recent loans and deposits of one bank.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecentBankAccounts {
    pub loans: Vec<RecentAccount>,
    pub deposits: Vec<RecentAccount>,
}

/// Deposit claims by bank and depositor.
type Balances = BTreeMap<usize, BTreeMap<Actor, f64>>;
/// Recent deposit increases by bank, newest first.
type DepositRecords = BTreeMap<usize, Vec<RecentAccount>>;

/// Client-side record of deposit balance increases.
#[derive(Debug, Clone, Default, PartialEq)]
struct DepositTracking {
    is_checking: bool,
    day: Option<u64>,
    base_balances: Arc<Balances>,
    base_records: Arc<DepositRecords>,
    balances: Arc<Balances>,
    records: Arc<DepositRecords>,
}

impl DepositTracking {
    /// # Deposits Of
    ///
    /// Returns the positive deposit balances and the deposit rate of the
    /// bank kind this tracker follows on [firm], if that bank exists.
    fn deposits_of(&self, firm: &Firm) -> Option<(BTreeMap<Actor, f64>, f64)> {
        if self.is_checking {
            let cb = firm.checking_bank()?;
            Some((cb.get_deposits().iter().filter(|(_, v)| **v > 0.0).map(|(&a, &v)| (a, v)).collect(), cb.get_deposit_rate()))
        } else {
            let bank = firm.bank()?;
            Some((bank.deposits.iter().filter(|(_, v)| **v > 0.0).map(|(&a, &v)| (a, v)).collect(), bank.deposit_rate))
        }
    }

    /// # Record Deposits
    ///
    /// Compares deposit balances in [state] with those before today and
    /// records each net increase. A later capture on the same day replaces
    /// today's entries. Keeps the newest entries of the recent window.
    fn record(&mut self, state: &PlayState) {
        let day = state.turn;
        let mut current = Balances::new();
        for firm in state.actors.firms.values() {
            if let Some((deposits, _)) = self.deposits_of(firm) {
                current.insert(firm.id, deposits);
            }
        }
        if self.day == Some(day) {
            if *self.balances == current {
                return;
            }
        } else {
            self.base_balances = self.balances.clone();
            self.base_records = self.records.clone();
            self.day = Some(day);
        }

        let mut records: DepositRecords = (*self.base_records).clone();
        // Read balances in bank order, a deterministic order for labels too.
        for (&id, deposits) in &current {
            let Some((_, deposit_rate)) = state.actors.firms.get(&id).and_then(|f| self.deposits_of(f)) else { continue };
            let before = self.base_balances.get(&id);
            let mut today = Vec::new();
            for (&actor, &balance) in deposits {
                let previous = before.and_then(|b| b.get(&actor)).copied().unwrap_or(0.0);
                let increase = balance - previous;
                if increase > 1e-6 {
                    today.push(RecentAccount {
                        day,
                        actor: borrower_label(state, actor),
                        amount: increase,
                        rate: deposit_rate,
                        term_days: 0,
                        balance,
                    });
                }
            }
            if !today.is_empty() {
                today.sort_by(|a, b| b.amount.total_cmp(&a.amount));
                let entry = records.entry(id).or_default();
                today.append(entry);
                *entry = today;
            }
        }
        for list in records.values_mut() {
            list.retain(|r| is_recent(r.day, day));
            list.truncate(RECENT_LIMIT);
        }
        records.retain(|_, list| !list.is_empty());
        self.balances = Arc::new(current);
        self.records = Arc::new(records);
    }
}

impl BankHistory {
    /// # Recent Deposits
    ///
    /// Returns bank [firm]'s recorded deposit increases within the recent
    /// window ending [today], newest first.
    pub fn recent_deposits(&self, firm: usize, today: u64) -> Vec<RecentAccount> {
        self.deposits.records.get(&firm)
            .map(|list| list.iter().filter(|r| is_recent(r.day, today)).take(RECENT_LIMIT).cloned().collect())
            .unwrap_or_default()
    }

    /// # Recent Accounts
    ///
    /// Returns bank [firm]'s outstanding loans originated within the recent
    /// window and its recorded deposit increases in that window, newest
    /// first, with at most [RECENT_LIMIT] of each. A bank whose module is
    /// gone lists the loans kept in this history.
    pub fn recent_accounts(&self, state: &PlayState, firm: usize) -> RecentBankAccounts {
        self.recent_accounts_for(state, firm, false)
    }

    /// # Recent Accounts For
    ///
    /// Returns the recent loans and deposits of firm [firm]'s bank of kind
    /// [is_checking]. See [Self::recent_accounts] for the window and limits.
    pub fn recent_accounts_for(&self, state: &PlayState, firm: usize, is_checking: bool) -> RecentBankAccounts {
        let today = state.turn;
        let host = state.actors.firms.get(&firm);
        let live = if is_checking {
            host.and_then(|f| f.checking_bank()).map(|cb| &cb.loans)
        } else {
            host.and_then(|f| f.bank()).map(|b| &b.loans)
        };
        let mut loans: Vec<RecentAccount> = if let Some(bank_loans) = live {
            bank_loans.iter()
                .filter(|l| l.principal > 0.0 && u64::from(l.age) < RECENT_DAYS)
                .map(|l| RecentAccount {
                    day: today.saturating_sub(u64::from(l.age)),
                    actor: borrower_label(state, l.borrower),
                    amount: l.principal,
                    rate: l.rate,
                    term_days: l.term_days,
                    balance: 0.0,
                })
                .collect()
        } else {
            let mut out = Vec::new();
            let history = if is_checking { &self.checking_loans } else { &self.loans };
            for day in history.iter().rev() {
                if is_recent(day.day, today) {
                    out.extend(day.loans.iter().filter(|l| l.bank == firm).map(|l| RecentAccount {
                        day: l.day,
                        actor: l.borrower.clone(),
                        amount: l.amount,
                        rate: l.rate,
                        term_days: l.term_days,
                        balance: 0.0,
                    }));
                }
            }
            out
        };
        loans.sort_by(|a, b| b.day.cmp(&a.day).then_with(|| b.amount.total_cmp(&a.amount)));
        loans.truncate(RECENT_LIMIT);
        let deposits = if is_checking {
            self.checking_deposits.records.get(&firm)
                .map(|list| list.iter().filter(|r| is_recent(r.day, today)).take(RECENT_LIMIT).cloned().collect())
                .unwrap_or_default()
        } else {
            self.recent_deposits(firm, today)
        };
        RecentBankAccounts { loans, deposits }
    }
}
