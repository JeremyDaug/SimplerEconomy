//! The nation: the government, its laws, budget and military.
//!
//! Split into submodules by domain; every public item is re-exported here, so
//! existing paths such as nation::Nation and nation::Military stay as they were.

use std::collections::{BTreeMap};
use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::module::Module;
use crate::game::personality::Personality;
use constants::{
    BASE_INTEREST_RATE, DEFAULT_AUTHORITY, DEFAULT_LEGITIMACY, DEFAULT_RULER_SHARE,
    FIRST_LAW_REVIEW_DAY,
};

mod admin;
mod constants;
mod debt;
mod firms;
mod helpers;
mod laws;
mod market_day;
mod military;
mod review;
mod state;
mod taxes;
mod trade_laws;
mod types;

#[cfg(test)]
mod subvention_should;
#[cfg(test)]
mod tariff_should;
#[cfg(test)]
mod tests;

pub use helpers::conflicts_with_trade_module;
pub use military::{
    Military, ARMOR_MULTIPLIER, ARMOR_RATING, BLADE_FORCE, BLADE_MULTIPLIER, MILITARY_RATING_RATE,
};
pub use types::{ActiveDecree, BondHolding, BorrowOutcome, DebtServiceOutcome, DecreeKind, LawAction, LawChange, ModuleStats, NationDay};

#[derive(Debug, Clone)]
pub struct Nation {
    pub id: usize,
    pub name: String,
    /// Coin and other goods held by the nation.
    pub property: BTreeMap<usize, f64>,
    /// Pluggable law and function modules (taxes, bans, etc.).
    pub modules: Vec<Module>,
    /// Pop id of the ruler (king + court). None until seeded.
    pub ruler: Option<usize>,
    /// Share of collected tax given to the ruler pop each day. `0..=1`.
    pub ruler_share: f64,
    /// Soft power. High improves tax compliance and lowers the cost of policy changes.
    /// Low raises dodge and unrest. `0..=1`.
    pub legitimacy: f64,
    /// Hard power. High suppresses unrest and improves collection/enforcement.
    /// `0..=1`.
    pub authority: f64,
    /// Outstanding printed fiat debt (last-resort coin printed and not repaid).
    pub debt: f64,
    /// Domestic government bonds held by domestic actors (typically bank firms).
    pub bonds: Vec<BondHolding>,
    /// Outstanding sovereign debt owed to foreign lenders ('the world').
    pub foreign_debt: f64,
    /// Whether foreign borrowing is open. Set from the feature check each day.
    pub foreign_borrow_open: bool,
    /// Dynamic daily interest rate charged by foreign lenders; moves like a price.
    pub foreign_rate: f64,
    /// Optional statutory minimum reserve ratio enforced on fiduciary checking
    /// banks (0..=1). None means no government reserve law is active.
    pub min_reserve_ratio: Option<f64>,
    /// Daily interest rate. 5% per 50 days ≈ 0.001 per day.
    pub interest_rate: f64,
    /// True when debt > GDP. Either crisis flag triggers Budgetary Crisis; both trigger Full Default.
    pub debt_crisis: bool,
    /// True when interest due > tax revenue. Either crisis flag triggers Budgetary Crisis; both trigger Full Default.
    pub interest_crisis: bool,
    /// Consecutive days spent in Full Default (`debt_crisis && interest_crisis`).
    /// Resets to `0` as soon as the nation exits Full Default.
    pub full_default_days: u64,
    /// Total number of completed total defaults (regime collapses) this nation has suffered.
    pub default_count: u64,
    /// Extra enforcement consumed this day by forced actions.
    /// Cleared after the authority update. Taxes and laws add their
    /// own cost through [`Self::authority_target`].
    pub enforcement_pressure: f64,
    /// Temporary legitimacy push (festivals, victories). Added to the
    /// mood target for one drift, then cleared.
    pub legitimacy_push: f64,
    /// Temporary authority push. Added to the enforcement target.
    pub authority_push: f64,
    /// Share of tax and ban that slips to a black market. 0 = none.
    /// Hook only; no sales path yet.
    pub black_market: f64,
    /// Institutions joined to this nation.
    pub institutions: Vec<usize>,
    /// Government personality (aggression, novelty, centralization, intervention).
    pub personality: Personality,
    /// Rolling 20-day exponential moving average of daily tax revenue.
    pub revenue_ema: f64,
    /// Spending throttle in `0.0..=1.0` (`1.0` = full spending, `0.0` = debt cap reached).
    pub debt_brake: f64,
    /// Military meter, manpower, and equipment.
    pub military: Military,
    /// Last day's budget.
    pub last_day: NationDay,
    /// The nation's own bid per good for its market buys (military gear,
    /// admin goods, buy-and-resell provision), as an absolute unit price.
    ///
    /// Seeded from the market price on first use, raised like any other
    /// buyer's bid on a day the buy went unmet or was priced out, and pulled
    /// back toward the market price by `deal.quote_pull_strength`.
    pub buy_bids: BTreeMap<usize, f64>,
    /// Per-module accounting and admin allocation state, aligned with [`Self::modules`].
    pub module_stats: Vec<ModuleStats>,
    /// Full unbounded history of law implementations, modifications, and repeals.
    pub law_history: Vec<LawChange>,
    /// Earliest turn on which [`Self::review_laws`] may act next.
    pub next_law_review_day: u64,
    /// De facto internal state bureaucracy firm running `make bureaucracy` (good 111).
    ///
    /// Kept internal so private firms do not spawn for non-industrial admin processes.
    /// TODO(future): Bureaucracy can later be promoted to its own `Institution`
    /// or privatized / offloaded to private firms via law.
    pub bureaucracy_firm: Option<usize>,
    /// Per-law soft lockout schedule: maps `Module::lockout_key()` to the earliest
    /// day that law may be re-enacted or repealed (except net-loss repeals in crisis).
    pub law_lockouts: BTreeMap<String, u64>,
    /// Currently active temporary decrees.
    pub active_decrees: Vec<ActiveDecree>,
    /// Per-decree anti-spam lockout schedule: maps `DecreeKind::lockout_key()`
    /// to the earliest day that decree may be issued again.
    pub decree_lockouts: BTreeMap<String, u64>,
    /// Transient per-actor tax assessment breakdown by module index, cleared in [`Self::collect_taxes`].
    pending_by_module: HashMap<Actor, Vec<(usize, f64)>>,
}

impl Nation {
    /// # New
    ///
    /// A nation with this id and name, holding nothing.
    /// Starts at moderate legitimacy and lower authority.
    pub fn new(id: usize, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            property: BTreeMap::new(),
            modules: Vec::new(),
            ruler: None,
            ruler_share: DEFAULT_RULER_SHARE,
            legitimacy: DEFAULT_LEGITIMACY,
            authority: DEFAULT_AUTHORITY,
            debt: 0.0,
            bonds: Vec::new(),
            foreign_debt: 0.0,
            foreign_borrow_open: true,
            foreign_rate: BASE_INTEREST_RATE,
            min_reserve_ratio: None,
            interest_rate: BASE_INTEREST_RATE,
            debt_crisis: false,
            interest_crisis: false,
            full_default_days: 0,
            default_count: 0,
            enforcement_pressure: 0.0,
            legitimacy_push: 0.0,
            authority_push: 0.0,
            black_market: 0.0,
            institutions: Vec::new(),
            personality: Personality::default(),
            revenue_ema: 0.0,
            debt_brake: 1.0,
            military: Military::default(),
            last_day: NationDay::default(),
            buy_bids: BTreeMap::new(),
            module_stats: Vec::new(),
            law_history: Vec::new(),
            next_law_review_day: FIRST_LAW_REVIEW_DAY,
            bureaucracy_firm: None,
            law_lockouts: BTreeMap::new(),
            active_decrees: Vec::new(),
            decree_lockouts: BTreeMap::new(),
            pending_by_module: HashMap::default(),
        }
    }

    /// # Get Min Reserve Ratio
    ///
    /// Returns the government's statutory minimum reserve ratio for fiduciary
    /// checking banks, or None when no reserve law is set.
    pub fn get_min_reserve_ratio(&self) -> Option<f64> {
        self.min_reserve_ratio.filter(|r| r.is_finite()).map(|r| r.clamp(0.0, 1.0))
    }

    /// # Set Min Reserve Ratio
    ///
    /// Sets or clears the government's statutory minimum reserve ratio (0..=1).
    pub fn set_min_reserve_ratio(&mut self, ratio: Option<f64>) {
        self.min_reserve_ratio = ratio.filter(|r| r.is_finite()).map(|r| r.clamp(0.0, 1.0));
    }
}
