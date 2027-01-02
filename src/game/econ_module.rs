//! Economic modules: pluggable economic activities a host actor can carry.
//!
//! [`crate::game::module`] holds the modules of a government or an
//! institution. This is the same idea for the market's own business: a layer
//! between an actor and an activity such as trading, so the logic around a
//! merchant, a bank, a border trader or a production line is standardized and can be given to any
//! actor instead of being bolted onto `Firm` one `Option` at a time. A host is a [`crate::game::firm::Firm`] today and is meant to be a
//! nation or an institution too.
//!
//! # Shared host cash and holdings
//!
//! The host stays the single owner of its coin and goods, so the coin ledger,
//! taxes, bankruptcy and owner payouts need no sub-wallets. A module keeps
//! *books*: its target goods, reference prices, cost basis, held lots and
//! profit streaks. Any coin a module spends goes to a real counterparty through
//! the market, and goods and coin are never conjured.
//!
//! # Lifecycle
//!
//! Every module answers the same small set of questions, so the host, the day
//! loop and founding need no per-role special case:
//!
//! - **Founding:** a module scores itself as a candidate beside the processes
//!   and the border merchant, see [`DomesticMerchant::founding_terms`].
//! - **Liveness:** [`EconomicModule::is_active`] and
//!   [`EconomicModule::should_close`]. A host stays alive while any of its
//!   modules is active, and winds down when all are closed.
//! - **Liquidity:** [`EconomicModule::reserve_need`] is the working capital the
//!   host holds back before it pays its owners.
//! - **Day:** [`EconomicModule::open_day`], [`EconomicModule::sale_plans`] and
//!   [`EconomicModule::buy_orders`] and [`EconomicModule::storage_orders`] in the
//!   market phase, see
//!   [`run_market_phase`], and [`EconomicModule::close_day`] in the settlement
//!   after the shops, see [`settle_market_day`].
//! - **Telemetry:** [`EconomicModule::label`], [`EconomicModule::summary`] and
//!   [`EconomicModule::daily_net`].
//!
//! Beside the modules, a firm with a lot to manage pays managerial overhead in
//! managerial work, scored from its modules, see [`management`]'s
//! `complexity` and `run_management_phase`.
//!
//! Every business activity of a firm is an [`EconomicModule`] variant:
//! [`EconomicModule::DomesticMerchant`], [`EconomicModule::Bank`],
//! [`EconomicModule::BorderMerchant`] and [`EconomicModule::Production`]. The
//! border merchant, also exported as [`crate::game::trade::Merchant`], keeps its
//! books and its life here but trades in [`crate::game::trade::run_trade_phase`],
//! which needs the external market, so it takes no part in the domestic market
//! phase. The production line, also exported as
//! [`crate::game::firm::ProductionLine`], is likewise only books and a place in
//! the host's module list: the firm still plans, buys for and runs its lines
//! itself, see [`ProductionLine`]. A firm with three lines carries three
//! [`EconomicModule::Production`] modules, and can mix them with any other
//! module.

mod bank;
mod bank_phase;
mod bank_closure;
mod checking_bank;
mod checking_phase;
pub(crate) mod checking_pay;
mod module_rules;
mod border_merchant;
mod constants;
mod domestic_merchant;
mod investment;
mod management;
mod management_phase;
mod market_phase;
mod production;
mod share_registry;
mod finance_labor;
mod finance_adoption;
#[cfg(test)]
mod management_tests;
#[cfg(test)]
mod bank_closure_cash_tests;
#[cfg(test)]
mod bank_tests;
#[cfg(test)]
mod checking_tests;
#[cfg(test)]
mod checking_fiduciary_retention_tests;
#[cfg(test)]
mod checking_closure_cash_tests;
#[cfg(test)]
mod checking_pay_tests;
#[cfg(test)]
mod border_merchant_tests;
#[cfg(test)]
mod production_tests;
#[cfg(test)]
mod tests;

use crate::game::factuals::Factuals;
use crate::game::market::Market;

pub use bank::{firm_min_deposit_rate, pop_min_deposit_rate, Bank, BankStats, Loan, LoanKind};
pub use investment::{
    grant_investment_loan, investment_debt, line_boost, note_boosted_line, investment_debt_cap, investment_offer, investment_pays, investment_safety_margin,
    InvestmentOffer,
};
pub use bank_phase::{early_paydown_share, run_bank_phase};
pub use bank_closure::{retain_liquidated_checking_bank, RetainedClosedCheckingBank, bank_closure_pending, finish_removed_bank, finish_removed_checking_bank, merge_bank_books, run_bank_closure, CLOSED_BANK_GRACE_DAYS};
pub use checking_bank::{
    CheckingBank, CheckingBankStats, InterbankObligation, CHECKING_BANK_FEATURE,
    CHECKING_ACCOUNT_CLERICAL, CHECKING_BASE_CLERICAL, CHECKING_INTERBANK_SINGLE_LIMIT,
    CHECKING_INTERBANK_SPREAD, CHECKING_INTERBANK_TERM_DAYS, CHECKING_INTERBANK_TOTAL_LIMIT,
    CHECKING_LOAN_CLERICAL, CHECKING_TRANSFER_CLERICAL,
    BANK_RESERVE_0_FEATURE, BANK_RESERVE_15_FEATURE, BANK_RESERVE_25_FEATURE,
    FIDUCIARY_MEDIA_FEATURE, MIN_RESERVE_LAW_FEATURE,
    effective_reserve_floor, is_fiduciary_unlocked, tech_reserve_floor_and_capital,
};
pub use checking_phase::{
    is_troubled_checking_bank_with_tolerance, refresh_checking_caches, run_checking_phase,
    run_checking_phase_with_nation, settle_checking_net_positions,
};
pub use module_rules::{can_add_module, try_add_module};
pub use finance_labor::allocate_finance_labor;
pub use finance_adoption::{adoption_chance, adoption_score, decision_roll, drop_chance, fiduciary_adoption_chance, finance_startup_capital, pick_candidate, run_finance_adoption, AdoptionFactors};
pub use border_merchant::{BorderMerchant, MAX_MERCHANTS};
pub use production::ProductionLine;
pub use share_registry::{
    RegistryStage, ShareRegistry, SHARE_REGISTRY_FEATURE, SHARE_REGISTRY_STAGE0_FEATURE,
    SHARE_REGISTRY_STAGE40_FEATURE,
};
pub use constants::*;
pub use domestic_merchant::{
    is_storable, Bucket, BuyOrder, DomesticMerchant, FoundingTerms, GoodStats, Lot, MerchantStats, SalePlan,
    AGE_BUCKET_TOPS,
};
pub use management::{
    complexity, daily_cost, is_exempt, is_support_process, managerial_work_good, marginal_cost, overhead_need,
    net_demand, oversight_complexity, owner_firms, run_owner_management_labor, Complexity, ManagementState, Relation,
};
pub(crate) use management_phase::run_management_phase;
pub(crate) use market_phase::{run_market_phase, settle_market_day};

/// # Economic Module Kind
///
/// The four pluggable economic module types a firm can host, with their
/// display names and tech feature keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EconomicModuleKind {
    Production,
    DomesticMerchant,
    BorderMerchant,
    Bank,
    CheckingBank,
    ShareRegistry,
}

impl EconomicModuleKind {
    /// Every module kind in UI display order.
    pub const ALL: [Self; 6] = [
        Self::Production,
        Self::DomesticMerchant,
        Self::BorderMerchant,
        Self::Bank,
        Self::CheckingBank,
        Self::ShareRegistry,
    ];

    /// # Name
    ///
    /// Display name for this module kind. Returns a static label.
    pub fn name(self) -> &'static str {
        match self {
            Self::Production => "Production",
            Self::DomesticMerchant => "Domestic Merchant",
            Self::BorderMerchant => "Border Merchant",
            Self::Bank => "Savings Bank",
            Self::CheckingBank => "Checking Bank",
            Self::ShareRegistry => "Share Registry",
        }
    }

    /// # Feature Key
    ///
    /// Stable tech feature key checked by [`crate::game::techtree::TechTree::is_feature_open`].
    pub fn feature_key(self) -> &'static str {
        match self {
            Self::Production => "econ_module:production",
            Self::DomesticMerchant => "econ_module:domestic_merchant",
            Self::BorderMerchant => "econ_module:border_merchant",
            Self::Bank => "econ_module:bank",
            Self::CheckingBank => CHECKING_BANK_FEATURE,
            Self::ShareRegistry => SHARE_REGISTRY_FEATURE,
        }
    }
}

/// # Economic Module
///
/// One pluggable economic activity of a host actor. See the module docs.
#[derive(Debug, Clone)]
pub enum EconomicModule {
    /// Early-mover arbitrage, storage and logistics on the home market.
    DomesticMerchant(DomesticMerchant),
    /// Deposit-taking and fractional-reserve lending on the home market.
    Bank(Bank),
    /// On-demand checking accounts, instant transfers, and daily net settlement.
    CheckingBank(CheckingBank),
    /// Trade across the border: imports and exports through the external
    /// market, run by the trade phase.
    BorderMerchant(BorderMerchant),
    /// One process the host runs every day. The host plans, buys for and runs
    /// its lines itself, so a line takes no part in the market phase.
    Production(ProductionLine),
    /// Keeps the firm's share register, public stage, float, and clerical upkeep.
    ShareRegistry(ShareRegistry),
}

impl EconomicModule {
    /// # New Domestic Merchant
    ///
    /// A domestic merchant module with no history.
    pub fn new_domestic_merchant() -> Self {
        Self::DomesticMerchant(DomesticMerchant::new())
    }

    /// # New Bank
    ///
    /// A bank module with default rates and reserve ratio.
    pub fn new_bank() -> Self {
        Self::Bank(Bank::new())
    }

    /// # New Checking Bank
    ///
    /// A checking bank module with default rates, zero fees, and fiduciary off.
    pub fn new_checking_bank() -> Self {
        Self::CheckingBank(CheckingBank::new())
    }

    /// # New Border Merchant
    ///
    /// A local border merchant module with no history that winds up after
    /// `idle_limit` idle days, 0 for never.
    pub fn new_border_merchant(idle_limit: u32) -> Self {
        Self::BorderMerchant(BorderMerchant::new(idle_limit))
    }

    /// # New Foreign Trader
    ///
    /// The border merchant module of the transient foreign trader.
    pub fn new_foreign_trader() -> Self {
        Self::BorderMerchant(BorderMerchant::new_foreign())
    }

    /// # New Production
    ///
    /// A production module around `line`.
    pub fn new_production(line: ProductionLine) -> Self {
        Self::Production(line)
    }

    /// # New Share Registry
    ///
    /// A share registry module around `registry`.
    pub fn new_share_registry(registry: ShareRegistry) -> Self {
        Self::ShareRegistry(registry)
    }

    /// # Kind
    ///
    /// The [`EconomicModuleKind`] of this module. Returns that kind.
    pub fn kind(&self) -> EconomicModuleKind {
        match self {
            Self::Production(_) => EconomicModuleKind::Production,
            Self::DomesticMerchant(_) => EconomicModuleKind::DomesticMerchant,
            Self::BorderMerchant(_) => EconomicModuleKind::BorderMerchant,
            Self::Bank(_) => EconomicModuleKind::Bank,
            Self::CheckingBank(_) => EconomicModuleKind::CheckingBank,
            Self::ShareRegistry(_) => EconomicModuleKind::ShareRegistry,
        }
    }

    /// # Label
    ///
    /// A short fixed name for this kind of module, for logs and the visualizer.
    pub fn label(&self) -> &'static str {
        match self {
            Self::DomesticMerchant(_) => "domestic merchant",
            Self::Bank(_) => "bank",
            Self::CheckingBank(_) => "checking bank",
            Self::BorderMerchant(m) if m.foreign => "foreign trader",
            Self::BorderMerchant(_) => "border merchant",
            Self::Production(_) => "production line",
            Self::ShareRegistry(_) => "share registry",
        }
    }

    /// # Summary
    ///
    /// One line on the module's state, for logs and the visualizer: for a
    /// domestic merchant its stock, last day's net, smoothed profit and streaks.
    pub fn summary(&self) -> String {
        match self {
            Self::DomesticMerchant(m) => format!(
                "stock {:.0} units in {} lots (cost {:.2}), net {:+.3}/day (avg {:+.3}), bought {:.0}, sold {:.0}, storage spent {:.2}, idle {}d, losing {}d, thin {}d",
                m.stock_units(),
                m.lots.values().filter(|lot| lot.held_qty >= MIN_LOT).count(),
                m.stock_cost(),
                m.day_net,
                m.ema_profit,
                m.bought_units,
                m.sold_units,
                m.stats.storage_spend,
                m.idle_days,
                m.loss_days,
                m.low_capital_days,
            ),
            Self::Bank(b) => format!(
                "deposits {:.1} ({}), loans {:.1} ({}), rates dep {:.3}% / loan {:.3}% / bond {:.3}%, net {:+.3}/day (avg {:+.3}), queued {:.1}, idle {}d, losing {}d",
                b.total_deposits(),
                b.deposits.len(),
                b.total_loans(),
                b.loans.len(),
                b.deposit_rate * 100.0,
                b.loan_rate * 100.0,
                b.bond_rate() * 100.0,
                b.day_net,
                b.ema_profit,
                b.total_pending_withdrawals(),
                b.idle_days,
                b.loss_days,
            ),
            Self::CheckingBank(cb) => cb.summary(),
            Self::BorderMerchant(m) => m.summary(),
            Self::Production(line) => line.summary(),
            Self::ShareRegistry(reg) => reg.summary(),
        }
    }

    /// # Daily Net
    ///
    /// The module's realized profit on the last settled day, in coin. A border
    /// merchant or a production line keeps no profit books of its own, its
    /// trades settle through the host's budget and the coin ledger, so it
    /// reports 0.
    pub fn daily_net(&self) -> f64 {
        match self {
            Self::DomesticMerchant(m) => m.day_net,
            Self::Bank(b) => b.day_net,
            Self::CheckingBank(cb) => cb.day_net,
            Self::BorderMerchant(_) | Self::Production(_) => 0.0,
            Self::ShareRegistry(reg) => -reg.last_upkeep_coin,
        }
    }

    /// # Is Active
    ///
    /// Whether the module still has business: it has not run out of reason to
    /// stay open, see [`Self::should_close`]. A host stays alive while any of
    /// its modules is active.
    pub fn is_active(&self) -> bool {
        if let Self::Bank(bank) = self && bank.is_closed() {
            return false;
        }
        if let Self::CheckingBank(cb) = self && cb.is_closed() {
            return false;
        }
        !self.should_close()
    }

    /// Whether the module holds unsettled counterparty claims (e.g. bank
    /// deposits or loans) that must be settled before firm liquidation.
    pub fn has_unsettled_obligations(&self) -> bool {
        match self {
            Self::DomesticMerchant(_) => false,
            Self::Bank(b) => b.has_unsettled_obligations(),
            Self::CheckingBank(cb) => cb.has_unsettled_obligations(),
            Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => false,
        }
    }

    /// # Should Close
    ///
    /// Whether the module should be shut down: idle or losing money past its
    /// grace window with nothing left to run down, or under its viable
    /// trading equity for too long. See
    /// [`DomesticMerchant::should_close`]. A border merchant closes when idle
    /// for its whole limit, see [`BorderMerchant::should_close`]. A production
    /// line never closes here, the firm drops it, see [`ProductionLine::should_close`].
    pub fn should_close(&self) -> bool {
        match self {
            Self::DomesticMerchant(m) => m.should_close(),
            Self::Bank(b) => b.should_close(),
            Self::CheckingBank(cb) => cb.should_close(),
            Self::BorderMerchant(m) => m.should_close(),
            Self::Production(line) => line.should_close(),
            Self::ShareRegistry(reg) => reg.should_close(),
        }
    }

    /// # Reserve Need
    ///
    /// Working capital the host holds back from its owners for this module.
    ///
    /// `cash` is the host's coin, `market` prices the stock and `factuals`
    /// knows the goods. Never more than `cash`. See
    /// [`DomesticMerchant::reserve_need`]. A production line asks for none, the
    /// firm's `reserve_target` already covers its lines, see
    /// [`ProductionLine::reserve_need`].
    pub fn reserve_need(&self, cash: f64, market: &Market, factuals: &Factuals) -> f64 {
        match self {
            Self::DomesticMerchant(m) => m.reserve_need(cash, market, factuals),
            Self::Bank(b) => b.reserve_need(cash),
            Self::CheckingBank(cb) => cb.reserve_need(cash),
            Self::BorderMerchant(m) => m.reserve_need().min(cash),
            Self::Production(line) => line.reserve_need().min(cash),
            Self::ShareRegistry(reg) => reg.reserve_need(cash, market, factuals),
        }
    }

    /// # Trades On The Market
    ///
    /// Whether this module posts asks and buys off the offers in the market
    /// phase, see [`run_market_phase`]. A border merchant trades in the border
    /// trade phase instead, and a production line is run by the firm.
    pub fn trades_on_market(&self) -> bool {
        match self {
            Self::DomesticMerchant(_) => true,
            Self::Bank(_) | Self::CheckingBank(_) | Self::ShareRegistry(_) => true,
            Self::BorderMerchant(_) | Self::Production(_) => false,
        }
    }

    /// # Open Day
    ///
    /// Starts the market day for the module: seeds and reconciles its books
    /// against the host's real holdings, `held`. See
    /// [`DomesticMerchant::open_day`].
    pub fn open_day(&mut self, market: &Market, factuals: &Factuals, held: &dyn Fn(usize) -> f64) {
        match self {
            Self::DomesticMerchant(m) => m.open_day(market, factuals, held),
            Self::Bank(_) | Self::CheckingBank(_) | Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => {},
        }
    }

    /// # Sale Plans
    ///
    /// What the module offers for sale today. See [`DomesticMerchant::sale_plans`].
    pub fn sale_plans(&self, market: &Market, factuals: &Factuals) -> Vec<SalePlan> {
        match self {
            Self::DomesticMerchant(m) => m.sale_plans(market, factuals),
            Self::Bank(_) | Self::CheckingBank(_) | Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => Vec::new(),
        }
    }

    /// # Buy Orders
    ///
    /// What the module buys today, given the host's `cash` and the posted
    /// `supply` of a good. See [`DomesticMerchant::buy_orders`].
    pub fn buy_orders(
        &self,
        cash: f64,
        market: &Market,
        factuals: &Factuals,
        supply: &dyn Fn(usize) -> f64,
    ) -> Vec<BuyOrder> {
        match self {
            Self::DomesticMerchant(m) => m.buy_orders(cash, market, factuals, supply),
            Self::Bank(_) | Self::CheckingBank(_) | Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => Vec::new(),
        }
    }

    /// # Same Day Plans
    ///
    /// What the module re-offers today out of the units it bought this
    /// morning, `bought` by good. See [`DomesticMerchant::same_day_plans`].
    pub fn same_day_plans(
        &self,
        bought: &std::collections::BTreeMap<usize, f64>,
        market: &Market,
        factuals: &Factuals,
    ) -> Vec<SalePlan> {
        match self {
            Self::DomesticMerchant(m) => m.same_day_plans(bought, market, factuals),
            Self::Bank(_) | Self::CheckingBank(_) | Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => Vec::new(),
        }
    }

    /// # Storage Orders
    ///
    /// What storage service the module buys today, after its buys and
    /// re-offers, given the host's `cash` and its `held` units of a good. See [`DomesticMerchant::storage_orders`].
    pub fn storage_orders(
        &mut self, cash: f64, market: &Market, factuals: &Factuals, held: &dyn Fn(usize) -> f64,
    ) -> Vec<BuyOrder> {
        match self {
            Self::DomesticMerchant(m) => m.storage_orders(cash, market, factuals, held),
            Self::Bank(_) | Self::CheckingBank(_) | Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => Vec::new(),
        }
    }

    /// # Record Storage
    ///
    /// Books storage service the host bought for the module. See
    /// [`DomesticMerchant::record_storage`].
    pub fn record_storage(&mut self, service: usize, units: f64, paid: f64) {
        match self {
            Self::DomesticMerchant(m) => m.record_storage(service, units, paid),
            Self::Bank(_) | Self::CheckingBank(_) | Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => {},
        }
    }

    /// # Track Capital
    ///
    /// Counts the days the module's trading equity, the host's `cash` plus its
    /// stock, stays under the viable floor. See [`DomesticMerchant::track_capital`].
    pub fn track_capital(&mut self, cash: f64, market: &Market, factuals: &Factuals) {
        match self {
            Self::DomesticMerchant(m) => m.track_capital(cash, market, factuals),
            Self::Bank(_) | Self::CheckingBank(_) | Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => {},
        }
    }

    /// # Record Buy
    ///
    /// Books a purchase the host made for the module. See
    /// [`DomesticMerchant::record_buy`].
    pub fn record_buy(&mut self, good: usize, units: f64, paid: f64) {
        match self {
            Self::DomesticMerchant(m) => m.record_buy(good, units, paid),
            Self::Bank(b) => b.record_overhead_buy(paid),
            Self::CheckingBank(cb) => { cb.stats.clerical_spend += paid; cb.day_net -= paid; }
            Self::ShareRegistry(reg) => reg.record_overhead_buy(paid),
            Self::BorderMerchant(_) | Self::Production(_) => {},
        }
    }

    /// # Close Day
    ///
    /// Settles the market day after the shops, given what the host `sold` of
    /// each good. Returns the cost basis of the goods sold, which the host
    /// books as the cost of its sales. See [`DomesticMerchant::close_day`].
    pub fn close_day(&mut self, sold: &dyn Fn(usize) -> (f64, f64), market: &Market, factuals: &Factuals) -> f64 {
        match self {
            Self::DomesticMerchant(m) => m.close_day(sold, market, factuals),
            Self::Bank(_) | Self::CheckingBank(_) | Self::BorderMerchant(_) | Self::Production(_) | Self::ShareRegistry(_) => 0.0,
        }
    }
}
