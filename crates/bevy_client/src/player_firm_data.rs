//! # Player Firm Data
//!
//! Read-only snapshot types and narrow [`PlayerAction`] command executor for
//! the Bevy Player Firm screen. Everything is indexed by `firm_id` so
//! controlled sub-firms can reuse the same snapshots and commands later.

use std::collections::{BTreeMap, BTreeSet};

use simpler_economy::game::actor::Actor;
use simpler_economy::game::econ_module::{CheckingBank, 
    is_storable, Bank, BorderMerchant, DomesticMerchant, EconomicModule, EconomicModuleKind, RegistryStage,
    ProductionLine, BANK_DEFAULT_RESERVE_RATIO, BANK_INITIAL_DEPOSIT_RATE, BANK_INITIAL_LOAN_RATE,
    BANK_MIN_SPREAD,
};
use simpler_economy::game::firm::{GoodPriceModes, PriceMode};
use simpler_economy::game::good::{SHARES_PER_FIRM, TIME};

use simpler_economy::game::share::{blended, share_id, value_share};
use simpler_economy::game::trade::is_tradeable;
use simpler_economy::playstate::PlayState;

/// Maximum days of firm cash-flow history kept for the Budget screen.
pub const FIRM_HISTORY_DAYS: usize = 90;

/// Days of market warmup run on New Game before seeding the starter player firm.
pub const NEW_GAME_WARMUP_DAYS: u32 = 100;

/// Days of running cost + owner basic needs used to size starter coin.
pub const STARTER_COIN_DAYS: f64 = 15.0;

/// # Warmup Progress
///
/// Progress of a New Game market warmup before the player firm is seeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WarmupProgress {
    pub done: u32,
    pub total: u32,
}

/// # Player Action
///
/// Narrow command surface for player-controlled firms and the owner pop.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerAction {
    /// Add a new economic module of `kind` to `firm_id`.
    AddModule { firm_id: usize, kind: EconomicModuleKind, process: Option<usize> },
    /// Remove the module at `module_index` from `firm_id`.
    RemoveModule { firm_id: usize, module_index: usize },
    /// Configure a Production module's process, daily target, and optional inputs.
    SetProduction {
        firm_id: usize,
        module_index: usize,
        process: usize,
        target: Option<f64>,
        optional_inputs: Vec<usize>,
    },
    /// Configure a Domestic Merchant module's enabled flag, capital budget, and allowed goods.
    SetDomesticMerchant {
        firm_id: usize,
        module_index: usize,
        enabled: bool,
        capital_budget: Option<f64>,
        allowed_goods: Vec<usize>,
    },
    /// Configure a Border Merchant module's enabled flag, capital budget, and allowed goods.
    SetBorderMerchant {
        firm_id: usize,
        module_index: usize,
        enabled: bool,
        capital_budget: Option<f64>,
        allowed_goods: Vec<usize>,
    },
    /// Configure a Bank module's enabled flag, deposit rate, loan rate, and reserve ratio.
    SetBank {
        firm_id: usize,
        module_index: usize,
        enabled: bool,
        deposit_rate: f64,
        loan_rate: f64,
        reserve_ratio: f64,
    },
    /// Turn automatic deposit and loan rate setting on or off for a player bank.
    SetBankRatesAuto {
        firm_id: usize,
        module_index: usize,
        auto: bool,
    },
    /// Set or clear the firm-wide bid/ask price mode for `good`.
    SetGoodPrice { firm_id: usize, good: usize, bid: Option<PriceMode>, ask: Option<PriceMode> },
    /// Set owner pay multiple, profit payout share, excess payout share, and reserve days.
    SetBudgetPolicy {
        firm_id: usize,
        owner_pay_multiple: f64,
        profit_payout_share: f64,
        excess_payout_share: f64,
        reserve_days: f64,
    },
    /// Transfer principal coin from the owner pop to `firm_id`.
    TransferOwnerToFirm { firm_id: usize, amount: f64 },
    /// Issue whole shares from treasury to the owner pop.
    IssueShares { firm_id: usize, count: f64 },
    /// Buy back whole shares from the owner pop into treasury.
    BuybackShares { firm_id: usize, count: f64 },
    /// Build a Share Registry module on `firm_id` at `stage` (80% or 60%).
    BuildShareRegistry { firm_id: usize, stage: RegistryStage },
    /// Move `firm_id`'s Share Registry by one adjacent stage.
    SetShareRegistryStage { firm_id: usize, stage: RegistryStage },
    /// Drop `firm_id`'s Share Registry module (delist via buyout gate).
    DropShareRegistry { firm_id: usize },
    /// Assign owner pop labor at `slot` to `process` with time `share` (0..=1).
    SetOwnerLabor { slot: usize, process: usize, share: f64 },
    /// Switch the player between automatic and manual savings banking.
    SetPlayerBankingMode { manual: bool },
    /// Choose the savings bank automatic deposits prefer.
    ChooseSavingsBank { bank_id: usize },
    ChooseCheckingBank { bank_id: usize },
    SetCheckingBank { firm_id: usize, module_index: usize, enabled: bool, loan_rate: f64, transfer_fee: f64, account_fee: f64 },
    SetCheckingBankRatesAuto { firm_id: usize, module_index: usize, auto: bool },
    SetCheckingBankFiduciary { firm_id: usize, module_index: usize, enabled: bool },
    SetCheckingBankReserveTarget { firm_id: usize, module_index: usize, target: f64 },
    SetCheckingBankReserveAuto { firm_id: usize, module_index: usize, auto: bool },
    PlayerCheckingDeposit { firm_actor: bool, bank_id: usize, share: f64 },
    PlayerCheckingWithdraw { firm_actor: bool, bank_id: usize, share: f64 },
    PlayerCheckingBorrow { firm_actor: bool, bank_id: usize, share: f64 },
    PlayerCheckingRepay { firm_actor: bool, bank_id: usize, share: f64 },
    /// Deposit share of the player actor's coin at a savings bank.
    PlayerDeposit { firm_actor: bool, bank_id: usize, share: f64 },
    /// Withdraw share of the player actor's deposit at a savings bank.
    PlayerWithdraw { firm_actor: bool, bank_id: usize, share: f64 },
    /// Borrow share of a savings bank's lendable cash.
    PlayerBorrow { firm_actor: bool, bank_id: usize, share: f64 },
    /// Repay share of the player actor's loan principal at a savings bank.
    PlayerRepay { firm_actor: bool, bank_id: usize, share: f64 },
}

/// # Firm Cash Flow Day
///
/// One day's money inflows and outflows for a firm.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FirmCashFlowDay {
    pub day: u64,
    pub sales: f64,
    pub dividend_income: f64,
    pub inputs: f64,
    pub labor: f64,
    pub taxes: f64,
    pub owner_wage: f64,
    pub dividends: f64,
    pub research: f64,
    pub rot_and_dep: f64,
    pub merchant_net: f64,
    pub bank_net: f64,
    pub net: f64,
}


/// One required input's availability for a production line on one day.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputAvailSample {
    pub name: String,
    pub held: f64,
    pub need: f64,
}

/// One module's daily visual sample.
#[derive(Clone, Debug, PartialEq)]
pub enum ModuleDaySample {
    Production {
        index: usize,
        completed: f64,
        target: f64,
        output_stock: f64,
        inputs: Vec<InputAvailSample>,
    },
    DomesticMerchant {
        index: usize,
        holdings: f64,
        profit: f64,
    },
    BorderMerchant {
        index: usize,
        imported: f64,
        exported: f64,
    },
    Bank {
        index: usize,
        deposits: f64,
        loans: f64,
    },
    CheckingBank {
        index: usize,
        deposits: f64,
        loans: f64,
    },
    ShareRegistry {
        index: usize,
        float_shares: f64,
        upkeep: f64,
    },
}

impl ModuleDaySample {
    pub fn index(&self) -> usize {
        match self {
            Self::Production { index, .. }
            | Self::DomesticMerchant { index, .. }
            | Self::BorderMerchant { index, .. }
            | Self::Bank { index, .. }
            | Self::CheckingBank { index, .. }
            | Self::ShareRegistry { index, .. } => *index,
        }
    }

    /// Utilization for a home-page bar. Production is completed/target.
    /// A bank is loans over deposits. Merchants report stock or trade volume.
    pub fn utilization(&self) -> f64 {
        match self {
            Self::Production { completed, target, .. } => {
                if *target > 1e-9 {
                    (completed / target).clamp(0.0, 1.0)
                } else if *completed > 0.0 {
                    1.0
                } else {
                    0.0
                }
            }
            Self::DomesticMerchant { holdings, .. } => holdings.max(0.0),
            Self::BorderMerchant { imported, exported, .. } => (imported + exported).max(0.0),
            Self::Bank { loans, deposits, .. } | Self::CheckingBank { loans, deposits, .. } => {
                if *deposits > 1e-9 { (loans / deposits).clamp(0.0, 1.0) } else { 0.0 }
            }
            Self::ShareRegistry { float_shares, .. } => float_shares.max(0.0),
        }
    }
}

/// One day's visual history for charts on the player firm pages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FirmVisualDay {
    pub day: u64,
    pub cash: f64,
    pub sales: f64,
    pub costs: f64,
    pub owner_sol: f64,
    pub owner_happiness: f64,
    pub prestige: f64,
    pub modules: Vec<ModuleDaySample>,
    pub goods: Vec<(usize, f64, f64)>,
}

/// # Firm Budget History
///
/// Rolling daily cash-flow history per firm id, carried across snapshots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FirmBudgetHistory {
    pub by_firm: BTreeMap<usize, Vec<FirmCashFlowDay>>,
    pub visual: BTreeMap<usize, Vec<FirmVisualDay>>,
}

impl FirmBudgetHistory {
    /// # Record
    ///
    /// Appends today's cash-flow breakdown for the player firm (and any
    /// controlled firm) if not already recorded for `state.turn`.
    pub fn record(&mut self, state: &PlayState) {
        if state.turn == 0 {
            return;
        }
        for firm in state.actors.firms.values() {
            if !firm.controlled && Some(firm.id) != state.player_firm {
                continue;
            }
            let entry = self.by_firm.entry(firm.id).or_default();
            if entry.last().is_some_and(|d| d.day == state.turn) {
                continue;
            }
            let sample = capture_cash_flow_day(state, firm.id);
            entry.push(sample);
            if entry.len() > FIRM_HISTORY_DAYS {
                let extra = entry.len() - FIRM_HISTORY_DAYS;
                entry.drain(0..extra);
            }
            let vis = self.visual.entry(firm.id).or_default();
            if vis.last().is_none_or(|d| d.day != state.turn) {
                vis.push(capture_visual_day(state, firm.id));
                if vis.len() > FIRM_HISTORY_DAYS {
                    let extra = vis.len() - FIRM_HISTORY_DAYS;
                    vis.drain(0..extra);
                }
            }
        }
    }
}

fn capture_visual_day(state: &PlayState, firm_id: usize) -> FirmVisualDay {
    let Some(firm) = state.actors.firms.get(&firm_id) else {
        return FirmVisualDay { day: state.turn, ..Default::default() };
    };
    let flow = capture_cash_flow_day(state, firm_id);
    let costs = flow.inputs + flow.labor + flow.taxes + flow.owner_wage + flow.dividends;
    let coin = state.market.principal();
    let cash = coin.map(|c| firm.holding(c)).unwrap_or(0.0);
    let owner = state.player_pop.and_then(|pid| state.actors.pops.get(&pid));
    let owner_sol = owner.map(|p| p.recorded_living().unwrap_or(0.0)).unwrap_or(0.0);
    let owner_happiness = owner.map(|p| p.sentiment.happiness()).unwrap_or(0.0);
    let mut modules = Vec::new();
    for (index, m) in firm.econ_modules.iter().enumerate() {
        match m {
            EconomicModule::Production(line) => {
                let proc = state.factuals.get_process(line.process);
                let output_stock = proc
                    .and_then(|p| p.outputs.first())
                    .map(|o| firm.holding(o.good))
                    .unwrap_or(0.0);
                let runs = line.target.unwrap_or(line.attempted).max(0.0);
                let mut inputs = Vec::new();
                if let Some(proc) = proc {
                    for input in &proc.inputs {
                        if input.is_optional() || input.good == TIME {
                            continue;
                        }
                        let members: Vec<usize> = if input.is_bucket() { input.bucket.clone() } else { vec![input.good] };
                        let held: f64 = members.iter().map(|&g| firm.holding(g)).sum();
                        let name = members.first().map(|&g| good_name(state, g)).unwrap_or_else(|| "input".into());
                        inputs.push(InputAvailSample { name, held, need: input.amount * runs.max(1.0) });
                    }
                }
                modules.push(ModuleDaySample::Production {
                    index,
                    completed: line.completed,
                    target: line.target.unwrap_or(line.attempted),
                    output_stock,
                    inputs,
                });
            }
            EconomicModule::DomesticMerchant(dm) => modules.push(ModuleDaySample::DomesticMerchant {
                index,
                holdings: dm.stock_cost(),
                profit: dm.day_net,
            }),
            EconomicModule::BorderMerchant(bm) => modules.push(ModuleDaySample::BorderMerchant {
                index,
                imported: bm.day_imported,
                exported: bm.day_exported,
            }),
            EconomicModule::Bank(bk) => modules.push(ModuleDaySample::Bank {
                index,
                deposits: bk.total_deposits(),
                loans: bk.total_loans(),
            }),
            EconomicModule::CheckingBank(cb) => modules.push(ModuleDaySample::CheckingBank {
                index,
                deposits: cb.total_deposits(),
                loans: cb.total_loans(),
            }),
            EconomicModule::ShareRegistry(reg) => modules.push(ModuleDaySample::ShareRegistry {
                index,
                float_shares: reg.float_shares,
                upkeep: reg.last_upkeep_coin,
            }),
        }
    }
    let mut goods = Vec::new();
    for (&good, row) in &firm.property {
        if coin == Some(good) || good >= simpler_economy::game::good::SHARE_BASE {
            continue;
        }
        if row.quantity > 1e-9 || firm.day_bought.contains_key(&good) {
            goods.push((good, row.quantity, state.market.price(good)));
        }
    }
    goods.sort_by_key(|g| g.0);
    FirmVisualDay {
        day: state.turn,
        cash,
        sales: flow.sales,
        costs,
        owner_sol,
        owner_happiness,
        prestige: firm.prestige,
        modules,
        goods,
    }
}


/// # Is Labor Good
///
/// Whether `good` is a labor/work/craftsmanship good in `state.factuals`.
fn is_labor_good(state: &PlayState, good: usize) -> bool {
    state.factuals.get_good(good).is_some_and(|g| {
        g.name.contains("labor") || g.name.contains("work") || g.name == "craftsmanship"
    })
}

/// # Capture Cash Flow Day
///
/// Summarizes `firm_id`'s settled cash inflows and outflows for the current day.
pub fn capture_cash_flow_day(state: &PlayState, firm_id: usize) -> FirmCashFlowDay {
    let Some(firm) = state.actors.firms.get(&firm_id) else {
        return FirmCashFlowDay { day: state.turn, ..Default::default() };
    };
    // Combine today's settled budget with the previous morning's wage/dividend
    // if the current budget has not accumulated sales yet.
    let b = firm.budget;
    let mut labor = 0.0;
    for (&good, &bought) in &firm.day_bought {
        if bought > 0.0 && is_labor_good(state, good) {
            labor += bought * state.market.price(good).max(0.0);
        }
    }
    let inputs = (b.input_cost - labor).max(0.0);
    let mut merchant_net = 0.0;
    let mut bank_net = 0.0;
    for m in &firm.econ_modules {
        match m {
            EconomicModule::DomesticMerchant(dm) => merchant_net += dm.day_net,
            EconomicModule::Bank(bk) => bank_net += bk.day_net,
            _ => {}
        }
    }
    let inflow = b.sold_value + b.dividend_income + merchant_net.max(0.0) + bank_net.max(0.0);
    let outflow = inputs
        + labor
        + b.tax_paid
        + b.wage
        + b.dividend
        + b.research
        + (-merchant_net).max(0.0)
        + (-bank_net).max(0.0);
    FirmCashFlowDay {
        day: state.turn,
        sales: b.sold_value,
        dividend_income: b.dividend_income,
        inputs,
        labor,
        taxes: b.tax_paid,
        owner_wage: b.wage,
        dividends: b.dividend,
        research: b.research,
        rot_and_dep: b.rot_cost + b.depreciation,
        merchant_net,
        bank_net,
        net: inflow - outflow,
    }
}

/// # Module Catalog Entry
///
/// One module kind available (or tech-locked) to add to a firm.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleCatalogEntry {
    pub kind: EconomicModuleKind,
    pub name: String,
    pub open: bool,
    pub unlock_tech: Option<String>,
}

/// # Process Option
///
/// One unlocked production process the player can assign to a Production module.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessOption {
    pub id: usize,
    pub name: String,
    pub industry: String,
    pub output_summary: String,
    pub est_cost: f64,
    pub est_revenue: f64,
    pub est_margin: f64,
}

/// # Production Module Snapshot
#[derive(Clone, Debug, PartialEq)]
pub struct ProdModuleSnapshot {
    pub process_id: usize,
    pub process_name: String,
    pub target: Option<f64>,
    pub attempted: f64,
    pub completed: f64,
    pub actual_output_units: f64,
    pub output_good_name: String,
    pub output_summary: String,
    pub est_cost: f64,
    pub est_revenue: f64,
    pub est_margin: f64,
    pub optional_inputs: Vec<(usize, String, bool)>,
    pub available_processes: Vec<ProcessOption>,
    pub industries: Vec<String>,
}

/// # Domestic Merchant Snapshot
#[derive(Clone, Debug, PartialEq)]
pub struct DomMerchantSnapshot {
    pub enabled: bool,
    pub capital_budget: Option<f64>,
    pub allowed_goods: Vec<usize>,
    pub stock_units: f64,
    pub stock_cost: f64,
    pub lots_count: usize,
    pub day_net: f64,
    pub ema_profit: f64,
    pub lifetime_net: f64,
    pub bought_units: f64,
    pub sold_units: f64,
    pub storage_spend: f64,
    pub storable_goods: Vec<(usize, String, bool)>,
}

/// # Border Merchant Snapshot
#[derive(Clone, Debug, PartialEq)]
pub struct BorderMerchantSnapshot {
    pub enabled: bool,
    pub capital_budget: Option<f64>,
    pub allowed_goods: Vec<usize>,
    pub day_imported: f64,
    pub day_exported: f64,
    pub lifetime_imported: f64,
    pub lifetime_exported: f64,
    pub trade_open: bool,
    pub tradeable_goods: Vec<(usize, String, bool)>,
}

/// # Bank Module Snapshot
/// # Checking Bank Module Snapshot
///
/// Read-only snapshot of a firm's checking bank module for the Player Firm card.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckingBankModuleSnapshot {
    pub deposit_rate: f64,
    pub enabled: bool,
    pub loan_rate: f64,
    pub transfer_fee: f64,
    pub account_fee: f64,
    pub fiduciary_enabled: bool,
    pub fiduciary_unlocked: bool,
    pub fiduciary_outstanding: f64,
    pub reserve_floor: f64,
    pub target_reserve_ratio: f64,
    pub actual_reserve_ratio: f64,
    pub auto_reserve_target: bool,
    pub days_below_floor: u32,
    pub watched: bool,
    pub total_deposits: f64,
    pub depositor_count: usize,
    pub total_loans: f64,
    pub loan_count: usize,
    pub net_due: f64,
    pub interbank_due: f64,
    pub transfers_today: u32,
    pub arrears_share: f64,
    pub day_net: f64,
    pub ema_profit: f64,
    pub fulfillment: f64,
    pub rates_auto: bool,
    pub cash: f64,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BankModuleSnapshot {
    pub enabled: bool,
    pub deposit_rate: f64,
    pub loan_rate: f64,
    pub reserve_ratio: f64,
    pub bond_rate: f64,
    pub total_deposits: f64,
    pub depositor_count: usize,
    pub total_loans: f64,
    pub loan_count: usize,
    pub arrears_share: f64,
    pub pending_withdrawals: f64,
    pub day_net: f64,
    pub ema_profit: f64,
    pub fulfillment: f64,
    /// Whether this bank sets its rates with the AI rate logic.
    pub rates_auto: bool,
    /// Coin the host firm holds.
    pub cash: f64,
    /// Cash divided by deposits, or 0 when there are no deposits.
    pub reserve_held: f64,
    /// Reasons this bank is troubled, empty when healthy.
    pub reasons: Vec<String>,
}

/// # Share Registry Snapshot
#[derive(Clone, Debug, PartialEq)]
pub struct ShareRegistrySnapshot {
    pub stage: RegistryStage,
    pub retained_percent: f64,
    pub float_shares: f64,
    pub holder_count: usize,
    pub daily_clerical_need: f64,
    pub last_upkeep_coin: f64,
    /// Share of clerical work met, which scales payouts to holders.
    pub fulfillment: f64,
    pub cooldown_until: u64,
    pub delist_cooldown_until: u64,
    pub current_turn: u64,
    pub step_up: Option<(RegistryStage, bool)>,
    pub step_down: Option<(RegistryStage, bool)>,
}

/// # Module Detail Snapshot
#[derive(Clone, Debug, PartialEq)]
pub enum ModuleDetailSnapshot {
    Production(ProdModuleSnapshot),
    DomesticMerchant(DomMerchantSnapshot),
    BorderMerchant(BorderMerchantSnapshot),
    Bank(BankModuleSnapshot),
    CheckingBank(CheckingBankModuleSnapshot),
    ShareRegistry(ShareRegistrySnapshot),
}

/// # Module Row Snapshot
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleRowSnapshot {
    pub module_index: usize,
    pub kind: EconomicModuleKind,
    pub title: String,
    pub summary: String,
    pub detail: ModuleDetailSnapshot,
}

/// # Firm Good Row
///
/// One row on the Shared Goods & Pricing screen.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmGoodRow {
    pub good_id: usize,
    pub name: String,
    pub inventory: f64,
    pub market_price: f64,
    pub day_bought: f64,
    pub day_sold: f64,
    pub day_offered: f64,
    pub day_sought: f64,
    pub day_made: f64,
    pub bid_mode: Option<PriceMode>,
    pub ask_mode: Option<PriceMode>,
    pub effective_bid: Option<f64>,
    pub effective_ask: Option<f64>,
}

/// # Sub-firm Line
///
/// One summarized line for a subsidiary firm owned by this firm.
#[derive(Clone, Debug, PartialEq)]
pub struct SubfirmLine {
    pub firm_id: usize,
    pub name: String,
    pub ownership_pct: f64,
    pub cash: f64,
    pub daily_net: f64,
}

/// # Owner Labor Slot
#[derive(Clone, Debug, PartialEq)]
pub struct OwnerLaborSlot {
    pub slot: usize,
    pub process_id: usize,
    pub process_name: String,
    pub share: f64,
}

/// # Owner Snapshot
///
/// Wellbeing, coin, and labor assignment of the player owner pop.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnerSnapshot {
    pub pop_id: usize,
    pub coin: f64,
    pub basic_needs_cost: f64,
    pub owner_pay_multiple: f64,
    pub today_pay: f64,
    pub sol: f64,
    pub mood: f64,
    pub days_below_basic: u32,
    pub labor_slots: Vec<OwnerLaborSlot>,
    pub available_labor: Vec<(usize, String)>,
}

/// # Firm Budget Snapshot
#[derive(Clone, Debug, PartialEq)]
pub struct FirmBudgetSnapshot {
    pub owner_pay_multiple: f64,
    pub profit_payout_share: f64,
    pub excess_payout_share: f64,
    pub reserve_days: f64,
    pub reserve_target_coin: f64,
    pub owner_basic_needs: f64,
    pub total_shares: f64,
    pub outstanding_shares: f64,
    pub treasury_shares: f64,
    pub share_value: f64,
    pub holders: Vec<(String, f64, f64)>,
    pub subfirms: Vec<SubfirmLine>,
    pub today: FirmCashFlowDay,
    pub avg_10d: FirmCashFlowDay,
    pub history: Vec<FirmCashFlowDay>,
}

/// # Firm Screen Snapshot
///
/// Complete read-only view for one controlled firm.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmScreenSnapshot {
    pub firm_id: usize,
    pub name: String,
    pub day: u64,
    pub coin: f64,
    pub day_running_cost: f64,
    pub currency_name: String,
    pub prestige: f64,
    pub dead: bool,
    pub owner: Option<OwnerSnapshot>,
    pub catalog: Vec<ModuleCatalogEntry>,
    pub modules: Vec<ModuleRowSnapshot>,
    pub goods: Vec<FirmGoodRow>,
    pub budget: FirmBudgetSnapshot,
    pub visual: Vec<FirmVisualDay>,
    /// Whether the player uses manual savings banking as a depositor and borrower.
    pub banking_manual: bool,
    /// Whether the player controls this firm.
    pub player_controlled: bool,
    /// Recent loans and deposits of this firm's bank.
    pub recent_bank_accounts: crate::finance_bank_data::RecentBankAccounts,
    /// Recent loans and deposits of this firm's checking bank.
    pub recent_checking_accounts: crate::finance_bank_data::RecentBankAccounts,
}

fn good_name(state: &PlayState, good: usize) -> String {
    state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good #{good}"))
}

fn actor_label(state: &PlayState, actor: Actor) -> String {
    match actor {
        Actor::Pop(id) => {
            if Some(id) == state.player_pop {
                format!("Owner (Pop {id})")
            } else {
                format!("Pop {id}")
            }
        }
        Actor::Firm(id) => state
            .actors
            .firms
            .get(&id)
            .map(|f| if f.name.is_empty() { format!("Firm {id}") } else { f.name.clone() })
            .unwrap_or_else(|| format!("Firm {id}")),
        Actor::Nation(id) => state
            .actors
            .nations
            .get(&id)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| format!("Gov {id}")),
        Actor::Institution(id) => state
            .factuals
            .institutions
            .get(&id)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| format!("Inst {id}")),
    }
}

fn estimate_process(state: &PlayState, pid: usize, runs: f64) -> (String, f64, f64, f64) {
    let Some(proc) = state.factuals.get_process(pid) else {
        return (String::new(), 0.0, 0.0, 0.0);
    };
    let r = runs.max(0.0);
    let cost: f64 = proc
        .inputs
        .iter()
        .filter(|i| i.good != TIME && !i.is_optional())
        .map(|i| i.amount * r * state.market.price(i.good).max(0.0))
        .sum();
    let rev: f64 = proc
        .outputs
        .iter()
        .map(|o| o.amount * r * state.market.price(o.good).max(0.0))
        .sum();
    let out_summary = proc
        .outputs
        .iter()
        .map(|o| format!("{:.1} {}", o.amount * r.max(1.0), good_name(state, o.good)))
        .collect::<Vec<_>>()
        .join(", ");
    (out_summary, cost, rev, rev - cost)
}

/// # Capture Firm Screen
///
/// Builds a [`FirmScreenSnapshot`] for `firm_id` from `state` and `history`.
/// Returns `None` if `firm_id` is not present in `state.actors.firms`.
pub fn capture_firm_screen(
    state: &PlayState,
    firm_id: usize,
    history: &FirmBudgetHistory,
) -> Option<FirmScreenSnapshot> {
    let firm = state.actors.firms.get(&firm_id)?;
    let coin_id = state.market.principal();
    let currency_name = coin_id
        .and_then(|c| state.factuals.get_good(c))
        .map(|g| g.name.clone())
        .unwrap_or_else(|| "coin".into());
    let coin = coin_id.map(|c| firm.holding(c)).unwrap_or(0.0);
    let holders = [&state.market.tech, &firm.tech];

    // Module catalog with tech feature lock checks.
    let catalog: Vec<ModuleCatalogEntry> = EconomicModuleKind::ALL
        .iter()
        .map(|&kind| {
            let key = kind.feature_key();
            let open = state.factuals.tech_tree.is_feature_open(key, &holders);
            let unlock_tech = (!open)
                .then(|| state.factuals.tech_tree.feature_unlock_tech(key).map(|t| t.name.clone()))
                .flatten();
            ModuleCatalogEntry { kind, name: kind.name().into(), open, unlock_tech }
        })
        .collect();

    // Unlocked production processes for the Production editor.
    let mut proc_ids: Vec<usize> = state.factuals.processes.keys().copied().filter(|&id| id != 0).collect();
    proc_ids.sort_unstable();
    let mut available_processes: Vec<ProcessOption> = Vec::new();
    for pid in proc_ids {
        let Some(proc) = state.factuals.get_process(pid) else { continue };
        if !state.factuals.tech_tree.is_process_open(proc, &holders) {
            continue;
        }
        if !state.is_player_commercial_process(proc) {
            continue;
        }
        let industry = proc
            .categories
            .first()
            .cloned()
            .unwrap_or_else(|| "general".into());
        let (output_summary, est_cost, est_revenue, est_margin) = estimate_process(state, pid, 1.0);
        available_processes.push(ProcessOption {
            id: pid,
            name: proc.name.clone(),
            industry,
            output_summary,
            est_cost,
            est_revenue,
            est_margin,
        });
    }
    available_processes.sort_by(|a, b| a.name.cmp(&b.name));
    let mut industry_set: BTreeSet<String> = BTreeSet::new();
    for p in &available_processes {
        industry_set.insert(p.industry.clone());
    }
    let industries: Vec<String> = industry_set.into_iter().collect();

    // Storable and tradeable goods lists for merchant editors.
    let mut all_goods: Vec<usize> = state.factuals.goods.keys().copied().collect();
    all_goods.sort_unstable();
    let storable_ids: Vec<(usize, String)> = all_goods
        .iter()
        .copied()
        .filter(|&g| is_storable(&state.factuals, &state.market, g))
        .map(|g| (g, good_name(state, g)))
        .collect();
    let tradeable_ids: Vec<(usize, String)> = all_goods
        .iter()
        .copied()
        .filter(|&g| is_tradeable(&state.factuals, &state.market, g))
        .map(|g| (g, good_name(state, g)))
        .collect();

    // Active modules.
    let mut modules = Vec::new();
    for (idx, m) in firm.econ_modules.iter().enumerate() {
        match m {
            EconomicModule::Production(line) => {
                let proc = state.factuals.get_process(line.process);
                let proc_name = proc.map(|p| p.name.clone()).unwrap_or_else(|| format!("Process #{}", line.process));
                let runs = line.target.unwrap_or(1.0);
                let (output_summary, est_cost, est_revenue, est_margin) = estimate_process(state, line.process, runs);
                let optional_inputs = proc
                    .map(|p| {
                        p.inputs
                            .iter()
                            .filter(|i| i.good != TIME && i.is_optional())
                            .map(|i| (i.good, good_name(state, i.good), line.inputs.contains(&i.good)))
                            .collect()
                    })
                    .unwrap_or_default();
                let target_str = line.target.map(|t| format!("{t:.1}/d")).unwrap_or_else(|| "open".into());
                let summary = format!(
                    "target {}  |  ran {:.1}/{:.1}  |  est margin {:+.2}",
                    target_str, line.completed, line.attempted, est_margin
                );
                let (output_good_name, actual_output_units) = state
                    .factuals
                    .get_process(line.process)
                    .and_then(|p| p.outputs.first())
                    .map(|o| {
                        let units = firm.property.get(&o.good).map(|r| r.made).unwrap_or(0.0);
                        (good_name(state, o.good), units)
                    })
                    .unwrap_or_else(|| ("-".into(), 0.0));
                modules.push(ModuleRowSnapshot {
                    module_index: idx,
                    kind: EconomicModuleKind::Production,
                    title: format!("Production: {proc_name}"),
                    summary,
                    detail: ModuleDetailSnapshot::Production(ProdModuleSnapshot {
                        process_id: line.process,
                        process_name: proc_name,
                        target: line.target,
                        attempted: line.attempted,
                        completed: line.completed,
                        actual_output_units,
                        output_good_name,
                        output_summary,
                        est_cost,
                        est_revenue,
                        est_margin,
                        optional_inputs,
                        available_processes: available_processes.clone(),
                        industries: industries.clone(),
                    }),
                });
            }
            EconomicModule::DomesticMerchant(dm) => {
                let status = if dm.enabled { "Active" } else { "Paused" };
                let budget_str = dm.capital_budget.map(|c| format!("cap {c:.0}")).unwrap_or_else(|| "full cash".into());
                let summary = format!(
                    "{status} ({budget_str})  |  stock {:.0} ({:.1} {currency_name})  |  net {:+.2}/d",
                    dm.stock_units(),
                    dm.stock_cost(),
                    dm.day_net
                );
                let storable_goods = storable_ids
                    .iter()
                    .map(|(g, n)| (*g, n.clone(), dm.allowed_goods.contains(g)))
                    .collect();
                modules.push(ModuleRowSnapshot {
                    module_index: idx,
                    kind: EconomicModuleKind::DomesticMerchant,
                    title: "Domestic Merchant".into(),
                    summary,
                    detail: ModuleDetailSnapshot::DomesticMerchant(DomMerchantSnapshot {
                        enabled: dm.enabled,
                        capital_budget: dm.capital_budget,
                        allowed_goods: dm.allowed_goods.clone(),
                        stock_units: dm.stock_units(),
                        stock_cost: dm.stock_cost(),
                        lots_count: dm.lots.values().filter(|l| l.held_qty >= 1.0).count(),
                        day_net: dm.day_net,
                        ema_profit: dm.ema_profit,
                        lifetime_net: dm.lifetime_net,
                        bought_units: dm.bought_units,
                        sold_units: dm.sold_units,
                        storage_spend: dm.stats.storage_spend,
                        storable_goods,
                    }),
                });
            }
            EconomicModule::BorderMerchant(bm) => {
                let status = if bm.enabled { "Active" } else { "Paused" };
                let budget_str = bm.capital_budget.map(|c| format!("cap {c:.0}")).unwrap_or_else(|| "full cash".into());
                let summary = format!(
                    "{status} ({budget_str})  |  today in {:.0} / out {:.0}  |  life {:.0}",
                    bm.day_imported,
                    bm.day_exported,
                    bm.traded()
                );
                let tradeable_goods = tradeable_ids
                    .iter()
                    .map(|(g, n)| (*g, n.clone(), bm.allowed_goods.contains(g)))
                    .collect();
                modules.push(ModuleRowSnapshot {
                    module_index: idx,
                    kind: EconomicModuleKind::BorderMerchant,
                    title: "Border Merchant".into(),
                    summary,
                    detail: ModuleDetailSnapshot::BorderMerchant(BorderMerchantSnapshot {
                        enabled: bm.enabled,
                        capital_budget: bm.capital_budget,
                        allowed_goods: bm.allowed_goods.clone(),
                        day_imported: bm.day_imported,
                        day_exported: bm.day_exported,
                        lifetime_imported: bm.imported,
                        lifetime_exported: bm.exported,
                        trade_open: state.market.external.is_some(),
                        tradeable_goods,
                    }),
                });
            }
            EconomicModule::Bank(bk) => {
                let status = if bk.enabled { "Open" } else { "Paused" };
                let summary = format!(
                    "{status}  |  dep {:.1} ({:.2}%)  |  loans {:.1} ({:.2}%)  |  res {:.0}%  |  net {:+.2}/d",
                    bk.total_deposits(),
                    bk.deposit_rate * 100.0,
                    bk.total_loans(),
                    bk.loan_rate * 100.0,
                    bk.reserve_ratio * 100.0,
                    bk.day_net
                );
                modules.push(ModuleRowSnapshot {
                    module_index: idx,
                    kind: EconomicModuleKind::Bank,
                    title: "Savings Bank".into(),
                    summary,
                    detail: ModuleDetailSnapshot::Bank(BankModuleSnapshot {
                        enabled: bk.enabled,
                        deposit_rate: bk.deposit_rate,
                        loan_rate: bk.loan_rate,
                        reserve_ratio: bk.reserve_ratio,
                        bond_rate: bk.bond_rate(),
                        total_deposits: bk.total_deposits(),
                        depositor_count: bk.deposits.len(),
                        total_loans: bk.total_loans(),
                        loan_count: bk.loans.len(),
                        arrears_share: bk.arrears_share(),
                        pending_withdrawals: bk.total_pending_withdrawals(),
                        day_net: bk.day_net,
                        ema_profit: bk.ema_profit,
                        fulfillment: bk.fulfillment,
                        rates_auto: bk.rates_auto,
                        cash: state.market.principal().map(|c| firm.holding(c)).unwrap_or(0.0),
                        reserve_held: {
                            let deposits = bk.total_deposits();
                            let cash = state.market.principal().map(|c| firm.holding(c)).unwrap_or(0.0);
                            if deposits > 0.0 { cash / deposits } else { 0.0 }
                        },
                        reasons: crate::finance_bank_data::trouble_reasons(
                            bk,
                            state.market.principal().map(|c| firm.holding(c)).unwrap_or(0.0),
                            state.factuals.config.finance.troubled_arrears_ratio,
                        ),
                    }),
                });
            }
            EconomicModule::CheckingBank(cb) => {
                let cash = state.market.principal().map(|c| firm.holding(c)).unwrap_or(0.0);
                let summary = format!(
                    "checking dep {:.0} ({})  |  loans {:.0} ({})  |  net due {:.0}  |  loan {:.2}%/d",
                    cb.total_deposits(),
                    cb.deposits.len(),
                    cb.total_loans(),
                    cb.loans.len(),
                    cb.total_net_due() + cb.total_interbank_due(),
                    cb.loan_rate * 100.0,
                );
                modules.push(ModuleRowSnapshot {
                    module_index: idx,
                    kind: EconomicModuleKind::CheckingBank,
                    title: "Checking Bank".into(),
                    summary,
                    detail: ModuleDetailSnapshot::CheckingBank(CheckingBankModuleSnapshot {
                        deposit_rate: cb.get_deposit_rate(),
                        enabled: cb.enabled,
                        loan_rate: cb.loan_rate,
                        transfer_fee: cb.transfer_fee,
                        account_fee: cb.account_fee,
                        fiduciary_enabled: cb.fiduciary_enabled,
                    fiduciary_unlocked: simpler_economy::game::econ_module::is_fiduciary_unlocked(&state.factuals, &state.market, firm),
                    fiduciary_outstanding: cb.get_fiduciary_outstanding(),
                    reserve_floor: cb.get_reserve_floor(),
                    target_reserve_ratio: cb.get_target_reserve_ratio(),
                    actual_reserve_ratio: cb.actual_reserve_ratio(cash),
                    auto_reserve_target: cb.get_auto_reserve_target(),
                    days_below_floor: cb.days_below_floor,
                    watched: cb.watched,
                        total_deposits: cb.total_deposits(),
                        depositor_count: cb.deposits.len(),
                        total_loans: cb.total_loans(),
                        loan_count: cb.loans.len(),
                        net_due: cb.total_net_due(),
                        interbank_due: cb.total_interbank_due(),
                        transfers_today: cb.transfers_today,
                        arrears_share: cb.arrears_share(),
                        day_net: cb.day_net,
                        ema_profit: cb.ema_profit,
                        fulfillment: cb.clerical_fulfillment,
                        rates_auto: cb.auto_rates,
                        cash,
                        reasons: crate::finance_bank_data::checking_trouble_reasons(
                            cb,
                            cash,
                            state.factuals.config.finance.troubled_arrears_ratio,
                            state.factuals.get_finance_config().checking_trouble_shortfall_ratio,
                        ),
                    }),
                });
            }
            EconomicModule::ShareRegistry(reg) => {
                let summary = format!(
                    "stage {}  |  float {:.0}  |  holders {}  |  upkeep {:.2}/d  |  next d{}",
                    reg.stage.label(),
                    reg.float_shares,
                    reg.holder_count,
                    reg.last_upkeep_coin,
                    reg.cooldown_until,
                );
                let step_up = reg.stage.step_up().map(|st| {
                    (st, simpler_economy::game::listing::is_stage_open(state, firm, st))
                });
                let step_down = reg.stage.step_down().map(|st| {
                    (st, simpler_economy::game::listing::is_stage_open(state, firm, st))
                });
                modules.push(ModuleRowSnapshot {
                    module_index: idx,
                    kind: EconomicModuleKind::ShareRegistry,
                    title: format!("Share Registry ({})", reg.stage.label()),
                    summary,
                    detail: ModuleDetailSnapshot::ShareRegistry(ShareRegistrySnapshot {
                        stage: reg.stage,
                        retained_percent: reg.stage.retained_percent(),
                        float_shares: reg.float_shares,
                        holder_count: reg.holder_count,
                        daily_clerical_need: reg.daily_clerical_need(),
                        last_upkeep_coin: reg.last_upkeep_coin,
                        fulfillment: reg.payout_scale(),
                        cooldown_until: reg.cooldown_until,
                        delist_cooldown_until: firm.listing_cooldown_until,
                        current_turn: state.turn,
                        step_up,
                        step_down,
                    }),
                });
            }
        }
    }

    // Shared goods handled by this firm.
    let mut handled: BTreeSet<usize> = BTreeSet::new();
    for (&g, row) in &firm.property {
        if row.quantity > 1e-9 || row.made > 1e-9 || row.sold > 1e-9 {
            handled.insert(g);
        }
    }
    for &g in firm.price_modes.keys() {
        handled.insert(g);
    }
    for line in firm.production_lines() {
        if let Some(proc) = state.factuals.get_process(line.process) {
            for i in &proc.inputs {
                if i.good != TIME && (!i.is_optional() || line.inputs.contains(&i.good)) {
                    handled.insert(i.good);
                }
            }
            for o in &proc.outputs {
                handled.insert(o.good);
            }
        }
    }
    for m in &firm.econ_modules {
        if let EconomicModule::DomesticMerchant(dm) = m {
            for (&g, lot) in &dm.lots {
                if lot.held_qty > 1e-9 {
                    handled.insert(g);
                }
            }
        }
    }
    // Exclude currencies, time, and share goods from the shared goods pricing table.
    let mut goods: Vec<FirmGoodRow> = handled
        .into_iter()
        .filter(|&g| {
            g != TIME
                && !state.market.currencies.contains(&g)
                && !state.factuals.is_auctioned(g)
                && !state.factuals.is_untradeable(g)
        })
        .map(|g| {
            let row = firm.property.get(&g);
            let modes = firm.price_modes.get(&g).copied().unwrap_or_default();
            FirmGoodRow {
                good_id: g,
                name: good_name(state, g),
                inventory: row.map(|r| r.quantity).unwrap_or(0.0),
                market_price: state.market.price(g),
                day_bought: firm.day_bought.get(&g).copied().unwrap_or(0.0),
                day_sold: row.map(|r| r.sold).unwrap_or(0.0),
                day_offered: firm.day_offered.get(&g).copied().unwrap_or(0.0),
                day_sought: firm.day_sought.get(&g).copied().unwrap_or(0.0),
                day_made: row.map(|r| r.made).unwrap_or(0.0),
                bid_mode: modes.bid,
                ask_mode: modes.ask,
                effective_bid: firm.deal.bid_abs.get(&g).copied(),
                effective_ask: firm.deal.ask_abs.get(&g).copied(),
            }
        })
        .collect();
    goods.sort_by(|a, b| a.name.cmp(&b.name));

    // Owner snapshot.
    let owner = state.player_pop.and_then(|pid| state.actors.pops.get(&pid)).map(|pop| {
        let basic_needs_cost = pop.day_savings(&state.market);
        let owner_coin = coin_id.map(|c| pop.holding(c)).unwrap_or(0.0);
        // Labor processes that make labor goods relevant to the firm (plus managerial work).
        let mut labor_procs: Vec<(usize, String)> = Vec::new();
        let mut seen = BTreeSet::new();
        for (&pid, proc) in &state.factuals.processes {
            if pid == 0 || proc.outputs.is_empty() {
                continue;
            }
            if proc.outputs.iter().any(|o| is_labor_good(state, o.good))
                && state.factuals.tech_tree.is_process_open(proc, &holders)
                && seen.insert(pid)
            {
                labor_procs.push((pid, proc.name.clone()));
            }
        }
        labor_procs.sort_by(|a, b| a.1.cmp(&b.1));
        let mut labor_slots = Vec::new();
        for slot in 0..2 {
            let line = pop.job.lines.get(slot);
            let pid = line.map(|l| l.process).unwrap_or(0);
            let share = line.and_then(|l| l.target).unwrap_or(0.0);
            let pname = if pid == 0 {
                "None".into()
            } else {
                state.factuals.get_process(pid).map(|p| p.name.clone()).unwrap_or_else(|| format!("Process #{pid}"))
            };
            labor_slots.push(OwnerLaborSlot { slot, process_id: pid, process_name: pname, share });
        }
        OwnerSnapshot {
            pop_id: pop.id,
            coin: owner_coin,
            basic_needs_cost,
            owner_pay_multiple: firm.owner_pay_multiple.unwrap_or(state.factuals.config.firm.owner_wage_basic_days),
            today_pay: firm.budget.wage,
            sol: pop.sol_samples.back().copied().unwrap_or(0.0),
            mood: pop.sentiment.happiness(),
            days_below_basic: pop.days_below_basic.max(0) as u32,
            labor_slots,
            available_labor: labor_procs,
        }
    });

    // Shares & ownership table.
    let s_good = share_id(firm.id);
    let treasury_shares = firm.holding(s_good);
    let sv = value_share(firm, &state.market, s_good);
    let share_value = blended(&sv);
    let mut raw_holders: Vec<(String, f64)> = Vec::new();
    for pop in state.actors.pops.values() {
        let held = pop.holding(s_good);
        if held > 1e-9 {
            raw_holders.push((actor_label(state, Actor::Pop(pop.id)), held));
        }
    }
    for other in state.actors.firms.values() {
        if other.id != firm.id && !other.is_dead() {
            let held = other.holding(s_good);
            if held > 1e-9 {
                raw_holders.push((actor_label(state, Actor::Firm(other.id)), held));
            }
        }
    }
    let total_held: f64 = raw_holders.iter().map(|(_, n)| *n).sum();
    let holders_list = raw_holders
        .into_iter()
        .map(|(name, n)| (name, n, if total_held > 1e-9 { n / total_held * 100.0 } else { 0.0 }))
        .collect();

    // Owned sub-firms (each shown as one summarized line in Budget).
    let mut subfirms = Vec::new();
    for other in state.actors.firms.values() {
        if other.id == firm.id || other.is_dead() {
            continue;
        }
        let sg = share_id(other.id);
        let held = firm.holding(sg);
        if held > 1e-9 {
            let denom = other.shares_outstanding.max(held).max(1.0);
            let other_cash = coin_id.map(|c| other.holding(c)).unwrap_or(0.0);
            let other_day = capture_cash_flow_day(state, other.id);
            subfirms.push(SubfirmLine {
                firm_id: other.id,
                name: if other.name.is_empty() { format!("Firm {}", other.id) } else { other.name.clone() },
                ownership_pct: (held / denom * 100.0).min(100.0),
                cash: other_cash,
                daily_net: other_day.net,
            });
        }
    }
    subfirms.sort_by_key(|s| s.firm_id);

    // Budget history & 10-day average.
    let hist = history.by_firm.get(&firm.id).cloned().unwrap_or_default();
    let today = capture_cash_flow_day(state, firm.id);
    let tail: Vec<&FirmCashFlowDay> = hist.iter().rev().take(10).collect();
    let avg_10d = if tail.is_empty() {
        today
    } else {
        let n = tail.len() as f64;
        FirmCashFlowDay {
            day: state.turn,
            sales: tail.iter().map(|d| d.sales).sum::<f64>() / n,
            dividend_income: tail.iter().map(|d| d.dividend_income).sum::<f64>() / n,
            inputs: tail.iter().map(|d| d.inputs).sum::<f64>() / n,
            labor: tail.iter().map(|d| d.labor).sum::<f64>() / n,
            taxes: tail.iter().map(|d| d.taxes).sum::<f64>() / n,
            owner_wage: tail.iter().map(|d| d.owner_wage).sum::<f64>() / n,
            dividends: tail.iter().map(|d| d.dividends).sum::<f64>() / n,
            research: tail.iter().map(|d| d.research).sum::<f64>() / n,
            rot_and_dep: tail.iter().map(|d| d.rot_and_dep).sum::<f64>() / n,
            merchant_net: tail.iter().map(|d| d.merchant_net).sum::<f64>() / n,
            bank_net: tail.iter().map(|d| d.bank_net).sum::<f64>() / n,
            net: tail.iter().map(|d| d.net).sum::<f64>() / n,
        }
    };

    let budget = FirmBudgetSnapshot {
        owner_pay_multiple: firm.owner_pay_multiple.unwrap_or(state.factuals.config.firm.owner_wage_basic_days),
        profit_payout_share: firm.profit_payout_share.unwrap_or(state.factuals.config.firm.owner_profit_share),
        excess_payout_share: firm.excess_payout_share.unwrap_or(0.0),
        reserve_days: firm.reserve_days.unwrap_or(state.factuals.config.firm.dividend_buffer_days),
        reserve_target_coin: firm.reserve_target,
        owner_basic_needs: owner.as_ref().map(|o| o.basic_needs_cost).unwrap_or(0.0),
        total_shares: SHARES_PER_FIRM,
        outstanding_shares: firm.shares_outstanding,
        treasury_shares,
        share_value,
        holders: holders_list,
        subfirms,
        today,
        avg_10d,
        history: hist,
    };

    Some(FirmScreenSnapshot {
        firm_id: firm.id,
        name: if firm.name.is_empty() { format!("Firm {}", firm.id) } else { firm.name.clone() },
        day: state.turn,
        coin,
        day_running_cost: firm.day_cost().unwrap_or(0.0).max(1.0),
        currency_name,
        prestige: firm.prestige,
        dead: firm.dead,
        owner,
        catalog,
        modules,
        goods,
        budget,
        visual: history.visual.get(&firm.id).cloned().unwrap_or_default(),
        banking_manual: state.market.player_banking.manual,
        player_controlled: firm.is_controlled() || state.player_firm == Some(firm.id),
        recent_bank_accounts: Default::default(),
        recent_checking_accounts: Default::default(),
    })
}

/// # Apply Player Action
///
/// Applies one [`PlayerAction`] to `state`, respecting tech feature locks
/// and valid parameter bounds. Returns `true` if the state changed.
pub fn apply_player_action(state: &mut PlayState, action: &PlayerAction) -> bool {
    match action {
        PlayerAction::AddModule { firm_id, kind, process } => {
            let Some(firm) = state.actors.firms.get(firm_id) else { return false };
            let holders = [&state.market.tech, &firm.tech];
            if !state.factuals.tech_tree.is_feature_open(kind.feature_key(), &holders) {
                return false;
            }
            let new_mod = match kind {
                EconomicModuleKind::Production => {
                    let pid = process
                        .or_else(|| state.pick_starter_process().map(|(p, _)| p))
                        .unwrap_or(1);
                    let Some(proc) = state.factuals.get_process(pid) else { return false };
                    if !state.factuals.tech_tree.is_process_open(proc, &holders) {
                        return false;
                    }
                    EconomicModule::new_production(ProductionLine {
                        process: pid,
                        target: Some(1.0),
                        inputs: Vec::new(),
                        attempted: 0.0,
                        completed: 0.0,
                    })
                }
                EconomicModuleKind::DomesticMerchant => EconomicModule::DomesticMerchant(DomesticMerchant::new()),
                EconomicModuleKind::BorderMerchant => EconomicModule::BorderMerchant(BorderMerchant::new(0)),
                EconomicModuleKind::Bank => {
                    let mut bk = Bank::new();
                    bk.deposit_rate = BANK_INITIAL_DEPOSIT_RATE;
                    bk.loan_rate = BANK_INITIAL_LOAN_RATE;
                    bk.reserve_ratio = BANK_DEFAULT_RESERVE_RATIO;
                    EconomicModule::Bank(bk)
                }
                EconomicModuleKind::CheckingBank => EconomicModule::CheckingBank(CheckingBank::new()),
                EconomicModuleKind::ShareRegistry => {
                    return state.player_firm == Some(*firm_id)
                        && simpler_economy::game::listing::build_share_registry(
                            state,
                            *firm_id,
                            RegistryStage::Retained80,
                        );
                }
            };
            if let Some(firm) = state.actors.firms.get_mut(firm_id) {
                simpler_economy::game::econ_module::try_add_module(firm, new_mod)
            } else {
                false
            }
        }
        PlayerAction::RemoveModule { firm_id, module_index } => {
            let is_registry = state
                .actors
                .firms
                .get(firm_id)
                .and_then(|f| f.econ_modules.get(*module_index))
                .is_some_and(|m| matches!(m, EconomicModule::ShareRegistry(_)));
            if is_registry {
                let Some(pop_id) = state.player_pop else { return false };
                return state.player_firm == Some(*firm_id)
                    && simpler_economy::game::listing::drop_share_registry(
                        state,
                        *firm_id,
                        simpler_economy::game::actor::Actor::Pop(pop_id),
                    );
            }
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            if *module_index >= firm.econ_modules.len() {
                return false;
            }
            match &mut firm.econ_modules[*module_index] {
                EconomicModule::Bank(bank) => {
                    if bank.has_unsettled_obligations() || bank.get_fiduciary_outstanding() > 0.0 || bank.closing {
                        bank.closing = true;
                        bank.drop_requested = true;
                        bank.enabled = false;
                        return true;
                    }
                }
                EconomicModule::CheckingBank(cb) => {
                    if cb.is_closed() && cb.has_outstanding_fiduciary() {
                        // Keep the closed record until its fiduciary credit is retired.
                        cb.drop_requested = true;
                        return true;
                    }
                    if cb.has_unsettled_obligations() || cb.has_outstanding_fiduciary() || cb.closing {
                        cb.closing = true;
                        cb.drop_requested = true;
                        cb.enabled = false;
                        return true;
                    }
                }
                _ => {}
            }
            let removed = firm.econ_modules.remove(*module_index);
            match (removed, state.market.principal()) {
                (EconomicModule::Bank(bank), Some(coin)) => {
                    let shield = bank.reserve_need(firm.holding(coin));
                    simpler_economy::game::econ_module::finish_removed_bank(firm, coin, shield);
                }
                (EconomicModule::CheckingBank(cb), Some(coin)) => {
                    let shield = cb.former_reserve_need(firm.holding(coin));
                    simpler_economy::game::econ_module::finish_removed_checking_bank(firm, coin, shield);
                }
                _ => {}
            }
            true
        }
        PlayerAction::SetProduction { firm_id, module_index, process, target, optional_inputs } => {
            let Some(firm) = state.actors.firms.get(firm_id) else { return false };
            let holders = [&state.market.tech, &firm.tech];
            let Some(proc) = state.factuals.get_process(*process) else { return false };
            if !state.factuals.tech_tree.is_process_open(proc, &holders) {
                return false;
            }
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::Production(line)) = firm.econ_modules.get_mut(*module_index) else {
                return false;
            };
            line.process = *process;
            line.target = target.map(|t| t.clamp(0.0, 10_000.0));
            line.inputs = optional_inputs.clone();
            true
        }
        PlayerAction::SetDomesticMerchant { firm_id, module_index, enabled, capital_budget, allowed_goods } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::DomesticMerchant(dm)) = firm.econ_modules.get_mut(*module_index) else {
                return false;
            };
            dm.enabled = *enabled;
            dm.capital_budget = capital_budget.map(|c| c.max(0.0));
            dm.allowed_goods = allowed_goods.clone();
            true
        }
        PlayerAction::SetBorderMerchant { firm_id, module_index, enabled, capital_budget, allowed_goods } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::BorderMerchant(bm)) = firm.econ_modules.get_mut(*module_index) else {
                return false;
            };
            bm.enabled = *enabled;
            bm.capital_budget = capital_budget.map(|c| c.max(0.0));
            bm.allowed_goods = allowed_goods.clone();
            true
        }
        PlayerAction::SetBank { firm_id, module_index, enabled, deposit_rate, loan_rate, reserve_ratio } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::Bank(bk)) = firm.econ_modules.get_mut(*module_index) else {
                return false;
            };
            bk.enabled = *enabled;
            let dep = deposit_rate.clamp(0.0, 0.05);
            let loan = loan_rate.clamp(dep + BANK_MIN_SPREAD, 0.10);
            bk.deposit_rate = dep;
            bk.loan_rate = loan;
            bk.reserve_ratio = reserve_ratio.clamp(0.05, 0.95);
            true
        }
        PlayerAction::SetBankRatesAuto { firm_id, module_index, auto } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::Bank(bk)) = firm.econ_modules.get_mut(*module_index) else {
                return false;
            };
            bk.rates_auto = *auto;
            true
        }
        PlayerAction::SetGoodPrice { firm_id, good, bid, ask } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            if bid.is_none() && ask.is_none() {
                firm.price_modes.remove(good);
                firm.deal.bid_abs.remove(good);
                firm.deal.ask_abs.remove(good);
            } else {
                firm.price_modes.insert(*good, GoodPriceModes { bid: *bid, ask: *ask });
                if bid.is_none() {
                    firm.deal.bid_abs.remove(good);
                }
                if ask.is_none() {
                    firm.deal.ask_abs.remove(good);
                }
                firm.apply_price_modes(&state.market, &state.factuals);
            }
            true
        }
        PlayerAction::SetBudgetPolicy {
            firm_id,
            owner_pay_multiple,
            profit_payout_share,
            excess_payout_share,
            reserve_days,
        } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            firm.owner_pay_multiple = Some(owner_pay_multiple.clamp(0.0, 10.0));
            firm.profit_payout_share = Some(profit_payout_share.clamp(0.0, 1.0));
            firm.excess_payout_share = Some(excess_payout_share.clamp(0.0, 1.0));
            firm.reserve_days = Some(reserve_days.clamp(0.0, 120.0));
            true
        }
        PlayerAction::TransferOwnerToFirm { firm_id, amount } => {
            state.transfer_owner_to_firm(*firm_id, *amount) > 0.0
        }
        PlayerAction::IssueShares { firm_id, count } => {
            state.issue_firm_shares(*firm_id, *count) > 0.0
        }
        PlayerAction::BuybackShares { firm_id, count } => {
            state.buyback_firm_shares(*firm_id, *count).0 > 0.0
        }
        PlayerAction::BuildShareRegistry { firm_id, stage } => {
            state.player_firm == Some(*firm_id)
                && simpler_economy::game::listing::build_share_registry(state, *firm_id, *stage)
        }
        PlayerAction::SetShareRegistryStage { firm_id, stage } => {
            state.player_firm == Some(*firm_id)
                && simpler_economy::game::listing::set_registry_stage(state, *firm_id, *stage)
        }
        PlayerAction::DropShareRegistry { firm_id } => {
            let Some(pop_id) = state.player_pop else { return false };
            state.player_firm == Some(*firm_id)
                && simpler_economy::game::listing::drop_share_registry(
                    state,
                    *firm_id,
                    simpler_economy::game::actor::Actor::Pop(pop_id),
                )
        }
        PlayerAction::SetOwnerLabor { slot, process, share } => {
            let Some(pop_id) = state.player_pop else { return false };
            let Some(pop) = state.actors.pops.get_mut(&pop_id) else { return false };
            let clamped = share.clamp(0.0, 1.0);
            let idx = (*slot).min(pop.job.lines.len().saturating_sub(1));
            pop.job.lines[idx].process = *process;
            pop.job.lines[idx].target = Some(clamped);
            true
        }
        PlayerAction::SetPlayerBankingMode { manual } => {
            state.market.player_banking.manual = *manual;
            true
        }
        PlayerAction::SetCheckingBank { firm_id, module_index, enabled, loan_rate, transfer_fee, account_fee } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::CheckingBank(cb)) = firm.econ_modules.get_mut(*module_index) else { return false };
            // A finalized checking bank stays closed until its record expires.
            if cb.is_closed() || cb.closing {
                if cb.enabled != *enabled {
                    return false;
                }
            }
            cb.enabled = *enabled;
            if loan_rate.is_finite() { cb.loan_rate = loan_rate.max(0.0005); }
            if transfer_fee.is_finite() { cb.transfer_fee = transfer_fee.clamp(0.0, 0.1); }
            if account_fee.is_finite() { cb.account_fee = account_fee.clamp(0.0, 1.0); }
            true
        }
        PlayerAction::SetCheckingBankRatesAuto { firm_id, module_index, auto } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::CheckingBank(cb)) = firm.econ_modules.get_mut(*module_index) else { return false };
            cb.auto_rates = *auto;
            true
        }
        PlayerAction::SetCheckingBankFiduciary { firm_id, module_index, enabled } => {
            let unlocked = state.actors.firms.get(firm_id).is_some_and(|f| {
                simpler_economy::game::econ_module::is_fiduciary_unlocked(&state.factuals, &state.market, f)
            });
            if *enabled && !unlocked {
                return false;
            }
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::CheckingBank(cb)) = firm.econ_modules.get_mut(*module_index) else { return false };
            cb.set_fiduciary_enabled(*enabled)
        }
        PlayerAction::SetCheckingBankReserveTarget { firm_id, module_index, target } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::CheckingBank(cb)) = firm.econ_modules.get_mut(*module_index) else { return false };
            cb.set_auto_reserve_target(false);
            cb.set_target_reserve_ratio(*target);
            true
        }
        PlayerAction::SetCheckingBankReserveAuto { firm_id, module_index, auto } => {
            let Some(firm) = state.actors.firms.get_mut(firm_id) else { return false };
            let Some(EconomicModule::CheckingBank(cb)) = firm.econ_modules.get_mut(*module_index) else { return false };
            cb.set_auto_reserve_target(*auto);
            true
        }
        PlayerAction::ChooseCheckingBank { bank_id } => {
            if state.actors.firms.get(bank_id).is_some_and(|f| !f.is_dead() && f.checking_bank().is_some()) {
                state.market.player_banking.preferred_checking_bank = Some(*bank_id);
                true
            } else {
                false
            }
        }
        PlayerAction::PlayerCheckingDeposit { firm_actor, bank_id, share }
        | PlayerAction::PlayerCheckingWithdraw { firm_actor, bank_id, share }
        | PlayerAction::PlayerCheckingBorrow { firm_actor, bank_id, share }
        | PlayerAction::PlayerCheckingRepay { firm_actor, bank_id, share } => {
            let Some(coin) = state.market.principal() else { return false };
            let who = if *firm_actor {
                simpler_economy::game::player_banking::PlayerBankActor::Firm
            } else {
                simpler_economy::game::player_banking::PlayerBankActor::Pop
            };
            let mut pops: Vec<_> = state.actors.pops.values().cloned().collect();
            let mut firms: Vec<_> = state.actors.firms.values().cloned().collect();
            let moved = match action {
                PlayerAction::PlayerCheckingDeposit { .. } => simpler_economy::game::player_banking::player_checking_deposit(who, *bank_id, *share, coin, &mut pops, &mut firms, state.player_pop, state.player_firm),
                PlayerAction::PlayerCheckingWithdraw { .. } => simpler_economy::game::player_banking::player_checking_withdraw(who, *bank_id, *share, coin, &mut pops, &mut firms, state.player_pop, state.player_firm),
                PlayerAction::PlayerCheckingBorrow { .. } => simpler_economy::game::player_banking::player_checking_borrow(who, *bank_id, *share, coin, &mut pops, &mut firms, state.player_pop, state.player_firm),
                PlayerAction::PlayerCheckingRepay { .. } => simpler_economy::game::player_banking::player_checking_repay(who, *bank_id, *share, coin, &mut pops, &mut firms, state.player_pop, state.player_firm),
                _ => 0.0,
            };
            if moved > 0.0 {
                for p in pops { state.actors.pops.insert(p.id, p); }
                for f in firms { state.actors.firms.insert(f.id, f); }
                true
            } else {
                false
            }
        }
        PlayerAction::ChooseSavingsBank { bank_id } => {
            let ok = state.actors.firms.get(bank_id).is_some_and(|f| !f.is_dead() && f.bank().is_some());
            if ok {
                state.market.player_banking.preferred_bank = Some(*bank_id);
            }
            ok
        }
        PlayerAction::PlayerDeposit { firm_actor, bank_id, share }
        | PlayerAction::PlayerWithdraw { firm_actor, bank_id, share }
        | PlayerAction::PlayerBorrow { firm_actor, bank_id, share }
        | PlayerAction::PlayerRepay { firm_actor, bank_id, share } => {
            let Some(coin) = state.market.principal() else { return false };
            let who = if *firm_actor {
                simpler_economy::game::player_banking::PlayerBankActor::Firm
            } else {
                simpler_economy::game::player_banking::PlayerBankActor::Pop
            };
            let mut pops: Vec<_> = state.actors.pops.values().cloned().collect();
            let mut firms: Vec<_> = state.actors.firms.values().cloned().collect();
            let moved = match action {
                PlayerAction::PlayerDeposit { .. } => simpler_economy::game::player_banking::player_deposit(
                    who, *bank_id, *share, coin, &mut pops, &mut firms, state.player_pop, state.player_firm,
                ),
                PlayerAction::PlayerWithdraw { .. } => simpler_economy::game::player_banking::player_withdraw(
                    who, *bank_id, *share, coin, &mut pops, &mut firms, state.player_pop, state.player_firm,
                ),
                PlayerAction::PlayerBorrow { .. } => simpler_economy::game::player_banking::player_borrow(
                    who, *bank_id, *share, coin, &mut pops, &mut firms, state.player_pop, state.player_firm,
                ),
                _ => simpler_economy::game::player_banking::player_repay(
                    who, *bank_id, *share, coin, &mut pops, &mut firms, state.player_pop, state.player_firm,
                ),
            };
            for pop in pops {
                state.actors.pops.insert(pop.id, pop);
            }
            for firm in firms {
                state.actors.firms.insert(firm.id, firm);
            }
            moved > 0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::load_example;
    use simpler_economy::game::process::ProcessTag;

    #[test]
    fn player_can_build_share_registry_on_day_one() {
        use simpler_economy::game::econ_module::RegistryStage;
        let mut state = load_example(0).expect("load example");
        state.seed_player_starter(15.0);
        let fid = state.player_firm.expect("player firm");
        assert!(state.turn <= 1, "starting day, got {}", state.turn);
        for tech in [145, 146, 147] {
            assert!(!state.market.tech.unlocked.contains(&tech));
            assert!(!state.actors.firms[&fid].tech.unlocked.contains(&tech));
        }
        {
            let firm = &state.actors.firms[&fid];
            assert!(!firm.is_listed());
            assert!(simpler_economy::game::listing::stock_exchange_open(&state, firm));
            assert!(simpler_economy::game::listing::is_stage_open(&state, firm, RegistryStage::Retained80));
            assert!(simpler_economy::game::listing::is_stage_open(&state, firm, RegistryStage::Retained60));
            assert!(!simpler_economy::game::listing::is_stage_open(&state, firm, RegistryStage::Retained40));
            assert!(!simpler_economy::game::listing::is_stage_open(&state, firm, RegistryStage::Retained20));
            assert!(!simpler_economy::game::listing::is_stage_open(&state, firm, RegistryStage::Public0));
        }

        let mut other = load_example(0).expect("load example");
        other.seed_player_starter(15.0);
        assert_eq!(other.player_firm, Some(fid));
        assert!(apply_player_action(&mut state, &PlayerAction::AddModule {
            firm_id: fid,
            kind: EconomicModuleKind::ShareRegistry,
            process: None,
        }));
        let firm = &state.actors.firms[&fid];
        assert!(firm.is_listed());
        assert_eq!(firm.registry_stage(), Some(RegistryStage::Retained80));
        assert!(firm.share_split);
        state.advance_turn_with_player_seed(false);
        let firm = &state.actors.firms[&fid];
        let sg = simpler_economy::game::share::share_id(fid);
        assert!(firm.share_cap >= 100.0);
        assert!(firm.outstanding_shares() + firm.holding(sg) <= firm.share_cap + 1e-9);

        assert!(apply_player_action(&mut other, &PlayerAction::BuildShareRegistry {
            firm_id: fid,
            stage: RegistryStage::Retained60,
        }));
        assert_eq!(other.actors.firms[&fid].registry_stage(), Some(RegistryStage::Retained60));
    }

    #[test]
    fn add_configure_and_remove_all_module_types_and_respect_tech_lock() {
        let mut state = load_example(0).expect("load example");
        for _ in 0..5 {
            state.advance_turn_with_player_seed(false);
        }
        state.seed_player_starter(15.0);
        let fid = state.player_firm.expect("player firm");

        // Add Domestic Merchant, Border Merchant, Bank.
        assert!(apply_player_action(&mut state, &PlayerAction::AddModule { firm_id: fid, kind: EconomicModuleKind::DomesticMerchant, process: None }));
        assert!(apply_player_action(&mut state, &PlayerAction::AddModule { firm_id: fid, kind: EconomicModuleKind::BorderMerchant, process: None }));
        assert!(apply_player_action(&mut state, &PlayerAction::AddModule { firm_id: fid, kind: EconomicModuleKind::Bank, process: None }));
        assert_eq!(state.actors.firms[&fid].econ_modules.len(), 4);

        // Configure each module.
        assert!(apply_player_action(&mut state, &PlayerAction::SetDomesticMerchant {
            firm_id: fid,
            module_index: 1,
            enabled: false,
            capital_budget: Some(40.0),
            allowed_goods: vec![],
        }));
        assert!(apply_player_action(&mut state, &PlayerAction::SetBorderMerchant {
            firm_id: fid,
            module_index: 2,
            enabled: true,
            capital_budget: Some(30.0),
            allowed_goods: vec![],
        }));
        assert!(apply_player_action(&mut state, &PlayerAction::SetBank {
            firm_id: fid,
            module_index: 3,
            enabled: true,
            deposit_rate: 0.002,
            loan_rate: 0.006,
            reserve_ratio: 0.30,
        }));

        let mut hist = FirmBudgetHistory::default();
        hist.record(&state);
        let snap = capture_firm_screen(&state, fid, &hist).expect("firm snapshot");
        assert_eq!(snap.modules.len(), 4);
        assert!(snap.owner.is_some());

        // Lock bank on a non-start tech and verify catalog + command reject it.
        for tech in state.factuals.tech_tree.techs.values_mut() {
            tech.features.retain(|f| f != "econ_module:bank");
        }
        let non_start_id = *state.factuals.tech_tree.techs.values().find(|t| !t.start).map(|t| &t.id).unwrap();
        state.factuals.tech_tree.techs.get_mut(&non_start_id).unwrap().features.push("econ_module:bank".into());
        assert!(!apply_player_action(&mut state, &PlayerAction::AddModule { firm_id: fid, kind: EconomicModuleKind::Bank, process: None }));
        let snap_locked = capture_firm_screen(&state, fid, &hist).expect("firm snapshot");
        let bank_cat = snap_locked.catalog.iter().find(|c| c.kind == EconomicModuleKind::Bank).unwrap();
        assert!(!bank_cat.open);
        assert!(bank_cat.unlock_tech.is_some());

        // Remove the bank module (no deposits/loans yet).
        assert!(apply_player_action(&mut state, &PlayerAction::RemoveModule { firm_id: fid, module_index: 3 }));
        assert_eq!(state.actors.firms[&fid].econ_modules.len(), 3);
    }

    #[test]
    fn starter_firm_completes_production_and_sells_output_after_warmup() {
        let mut state = load_example(0).expect("load market_town");
        for _ in 0..NEW_GAME_WARMUP_DAYS {
            state.advance_turn_with_player_seed(false);
        }
        let minted = state.seed_player_starter(STARTER_COIN_DAYS);
        assert!(minted > 0.0 && minted < 5000.0, "starting coin should be modest, got {minted}");
        let fid = state.player_firm.expect("player firm seeded");
        let pid = state.player_pop.expect("player pop seeded");

        // Verify process picker excludes subsistence, labor, and research processes.
        let hist = FirmBudgetHistory::default();
        let snap0 = capture_firm_screen(&state, fid, &hist).expect("snapshot");
        if let Some(ModuleDetailSnapshot::Production(p)) = snap0.modules.first().map(|m| &m.detail) {
            for opt in &p.available_processes {
                let proc = state.factuals.get_process(opt.id).unwrap();
                assert!(!proc.process_tags.iter().any(|t| matches!(t, ProcessTag::Subsistence | ProcessTag::Labor)));
                assert!(!opt.name.contains("subsist"), "subsistence leaked: {}", opt.name);
                assert!(opt.name != "do research", "research leaked");
            }
        }

        let mut total_completed = 0.0;
        let mut total_sold = 0.0;
        for _ in 0..20 {
            state.advance_turn_with_player_seed(false);
            let firm = &state.actors.firms[&fid];
            for line in firm.production_lines() {
                total_completed += line.completed;
            }
            total_sold += firm.budget.sold_value;
        }
        assert!(total_completed > 0.0, "controlled starter firm should complete production over 20 days");
        assert!(total_sold > 0.0, "controlled starter firm should sell produced output over 20 days");

        // Verify owner pay basis consistency: firm.budget.wage matches owner_pay_multiple * pop.day_savings.
        let snap = capture_firm_screen(&state, fid, &hist).expect("snapshot");
        let owner = snap.owner.as_ref().expect("owner snapshot");
        let pop = &state.actors.pops[&pid];
        let basic = pop.day_savings(&state.market);
        assert!((owner.basic_needs_cost - basic).abs() < 1e-9);
        assert!((snap.budget.owner_basic_needs - basic).abs() < 1e-9);
        assert!((owner.today_pay - state.actors.firms[&fid].budget.wage).abs() < 1e-9);
    }

    #[test]
    fn price_modes_and_budget_policy_commands_apply_cleanly() {
        let mut state = load_example(0).expect("load example");
        for _ in 0..3 {
            state.advance_turn_with_player_seed(false);
        }
        state.seed_player_starter(15.0);
        let fid = state.player_firm.expect("player firm");
        let good = state.market.goods.keys().copied().find(|&g| g != TIME && !state.market.currencies.contains(&g)).unwrap();

        assert!(apply_player_action(&mut state, &PlayerAction::SetGoodPrice {
            firm_id: fid,
            good,
            bid: Some(PriceMode::Relative(-5.0)),
            ask: Some(PriceMode::Cost(15.0)),
        }));
        assert!(apply_player_action(&mut state, &PlayerAction::SetBudgetPolicy {
            firm_id: fid,
            owner_pay_multiple: 2.0,
            profit_payout_share: 0.25,
            excess_payout_share: 0.5,
            reserve_days: 10.0,
        }));
        let firm = &state.actors.firms[&fid];
        assert_eq!(firm.owner_pay_multiple, Some(2.0));
        assert_eq!(firm.profit_payout_share, Some(0.25));
        assert_eq!(firm.excess_payout_share, Some(0.5));
        assert_eq!(firm.reserve_days, Some(10.0));
        assert_eq!(firm.price_modes[&good].bid, Some(PriceMode::Relative(-5.0)));
        assert_eq!(firm.price_modes[&good].ask, Some(PriceMode::Cost(15.0)));
    }

    #[test]
    fn starter_firm_owns_no_uncreated_subfirms_after_thirty_days() {
      for example in 0..3 {
        let mut state = load_example(example).expect("load market_town");
        for _ in 0..NEW_GAME_WARMUP_DAYS {
            state.advance_turn_with_player_seed(false);
        }
        state.seed_player_starter(STARTER_COIN_DAYS);
        let fid = state.player_firm.expect("player firm");
        let pid = state.player_pop.expect("player pop");
        let coin = state.market.principal().unwrap();
        let start_cash = state.actors.firms[&fid].holding(coin);
        let mut completed = 0.0;
        let mut sold = 0.0;
        let mut div_income = 0.0;
        let mut share_buys = 0usize;
        for _ in 0..30 {
            state.market.events.lock().unwrap().clear();
            state.advance_turn_with_player_seed(false);
            let firm = &state.actors.firms[&fid];
            completed += firm.production_lines().map(|l| l.completed).sum::<f64>();
            sold += firm.budget.sold_value;
            div_income += firm.budget.dividend_income;
            for e in state.market.events.lock().unwrap().iter() {
                if let simpler_economy::game::market::SimEvent::Trade { buyer, buyer_firm, good, .. } = e {
                    if *buyer_firm && *buyer == fid && *good > simpler_economy::game::good::SHARE_BASE {
                        share_buys += 1;
                    }
                }
            }
            let held_other: Vec<usize> = firm
                .property
                .iter()
                .filter(|(g, r)| **g > simpler_economy::game::good::SHARE_BASE && **g != share_id(fid) && r.quantity > 1e-9)
                .map(|(g, _)| *g - simpler_economy::game::good::SHARE_BASE)
                .collect();
            assert!(held_other.is_empty(), "day {} player firm holds shares of {held_other:?}", state.turn);
            assert!(
                state.actors.pops[&pid].holding(share_id(fid)) >= 1.0 - 1e-9,
                "day {} owner pop should keep its share of the player firm",
                state.turn
            );
            let snap = capture_firm_screen(&state, fid, &FirmBudgetHistory::default()).expect("snapshot");
            let ui: Vec<usize> = snap.budget.subfirms.iter().map(|s| s.firm_id).collect();
            assert_eq!(ui, held_other, "UI sub-firm list must match actual share holdings");
        }
        let firm = &state.actors.firms[&fid];
        let target_runs: f64 = state.actors.firms[&fid].production_lines().map(|l| l.target.unwrap_or(1.0).max(0.0)).sum::<f64>() * 30.0;
        assert!(completed + 1e-9 >= 0.5 * target_runs, "example {example} starter completed {completed:.2} of target {target_runs:.2}");
        let proc = state.actors.firms[&fid].production_lines().next().map(|l| l.process).unwrap();
        let process = state.factuals.get_process(proc).unwrap();
        assert!(state.is_player_commercial_process(process), "starter process {} is not commercial", process.name);
        assert_ne!(process.name, "port handling");
        assert!(sold > 0.0, "starter output should sell");
        assert_eq!(share_buys, 0, "controlled firm should not buy shares at auction");
        assert!(div_income.abs() < 1e-6, "no dividend income from unowned firms, got {div_income}");

        let snap = capture_firm_screen(&state, fid, &FirmBudgetHistory::default()).unwrap();
        let ModuleDetailSnapshot::Production(p) = &snap.modules[0].detail else { panic!("production module") };
        let names: Vec<&str> = p.available_processes.iter().map(|o| o.name.as_str()).collect();
        for banned in [
            "make bureaucracy",
            "make duckats",
            "make duckats industrial",
            "make gold_token",
            "make bronze_token",
            "make copper_token",
            "make iron_token",
            "make tin_token",
            "token works",
            "rent land",
            "rent shoreline",
            "provide wind_water_power",
            "make enforcement",
            "make military_supplies",
            "warehouse",
        ] {
            assert!(!names.contains(&banned), "{banned} should not be offered");
        }
        for kept in ["brewery", "bakery", "hut builder", "make bread"] {
            assert!(names.contains(&kept), "{kept} should stay available");
        }
        let _ = (start_cash, firm);
      }
    }

    #[test]
    fn visual_history_records_once_per_day_and_stays_bounded() {
        let mut state = load_example(0).expect("load market_town");
        for _ in 0..NEW_GAME_WARMUP_DAYS {
            state.advance_turn_with_player_seed(false);
        }
        state.seed_player_starter(STARTER_COIN_DAYS);
        let fid = state.player_firm.expect("player firm");
        let mut hist = FirmBudgetHistory::default();
        hist.record(&state);
        hist.record(&state);
        assert_eq!(hist.visual.get(&fid).map(|v| v.len()).unwrap_or(0), 1, "same day is recorded once");
        for _ in 0..(FIRM_HISTORY_DAYS + 5) {
            state.advance_turn_with_player_seed(false);
            hist.record(&state);
        }
        let vis = hist.visual.get(&fid).expect("visual history");
        assert!(vis.len() <= FIRM_HISTORY_DAYS, "history is bounded, got {}", vis.len());
        assert!(vis.len() >= 2);
        assert!(vis.windows(2).all(|w| w[1].day > w[0].day));
        let snap = capture_firm_screen(&state, fid, &hist).expect("snapshot");
        assert_eq!(snap.visual.len(), vis.len());
        assert!(snap.visual.last().is_some_and(|d| d.cash.is_finite()));
    }

    /// # State Fingerprint
    ///
    /// Debug text of `state`, with the actor maps listed by ascending id.
    ///
    /// Two runs give the same text only when their pops, firms,
    /// institutions, nations, market, ledger, turn and player ids match.
    /// The fixed hasher keeps each inner map's own print order stable too.
    fn state_fingerprint(state: &simpler_economy::playstate::PlayState) -> String {
        // List each actor map by id, since the map's own order is not the state.
        fn by_id<T: std::fmt::Debug>(map: &simpler_economy::game::util::HashMap<usize, T>) -> String {
            let mut entries: Vec<(&usize, &T)> = map.iter().collect();
            entries.sort_by_key(|(id, _)| **id);
            format!("{entries:?}")
        }
        let actors = &state.actors;
        format!(
            "turn {} player {:?} {:?}\\npops {}\\nfirms {}\\ninstitutions {}\\nnations {}\\nmarket {:?}\\nledger {:?}",
            state.turn,
            state.player_pop,
            state.player_firm,
            by_id(&actors.pops),
            by_id(&actors.firms),
            by_id(&actors.institutions),
            by_id(&actors.nations),
            state.market,
            state.ledger,
        )
    }

    /// # Repeat Fingerprint
    ///
    /// Loads example 0, runs it for `days` days, seeds the starter player
    /// firm halfway through, records Finance history daily, and returns the
    /// simulation fingerprint together with the Finance snapshot.

    fn repeat_fingerprint(days: u32) -> String {
        let mut state = load_example(0).expect("load market_town");
        let mut finance = crate::finance_data::FinanceHistory::default();
        for day in 0..days {
            state.advance_turn_with_player_seed(false);
            // Seed the starter player firm halfway, as a new game does after warmup.
            if day == days / 2 {
                state.seed_player_starter(STARTER_COIN_DAYS);
            }
            // The Finance screen reads the same run as the game client does.
            finance.record(&state);
        }
        let screen = finance.screen(&state);
        assert!(!screen.banks.is_empty(), "finance bank list should include the example's banks");
        assert!(screen.history.len() <= 200);
        for bank in &screen.banks {
            assert!(screen.bank_history.series(bank.firm).len() <= 200);
        }
        format!("{}\nfinance {:?}", state_fingerprint(&state), screen)
    }

    /// # Same Setup Repeats Across Processes
    ///
    /// Runs the same example with the same seed in this process and in two
    /// child processes, and checks that all three end in the same state.
    ///
    /// Each child is this test binary run again with only this test, told by
    /// `SIMPLER_ECONOMY_REPEAT_FINGERPRINT` to write its fingerprint to that
    /// file instead of spawning children of its own. A fresh process draws
    /// fresh random hash keys, so this catches walk orders that differ from
    /// process to process.
    #[test]
    fn same_setup_repeats_across_processes() {
        const DAYS: u32 = 60;
        const CHILD_OUT: &str = "SIMPLER_ECONOMY_REPEAT_FINGERPRINT";
        if let Ok(out) = std::env::var(CHILD_OUT) {
            std::fs::write(out, repeat_fingerprint(DAYS)).expect("write fingerprint");
            return;
        }
        let own = repeat_fingerprint(DAYS);
        assert!(own.contains("player Some"), "starter player firm should be seeded");
        let exe = std::env::current_exe().expect("test binary");
        for child in 0..2 {
            let out = std::env::temp_dir().join(format!("simpler_economy_repeat_{}_{child}.txt", std::process::id()));
            let status = std::process::Command::new(&exe)
                .args(["--exact", "player_firm_data::tests::same_setup_repeats_across_processes"])
                .env(CHILD_OUT, &out)
                .status()
                .expect("run child test process");
            assert!(status.success(), "child process {child} failed");
            let theirs = std::fs::read_to_string(&out).expect("child fingerprint");
            assert!(theirs == own, "child process {child} reached a different state after {DAYS} days");
        }
    }
}
