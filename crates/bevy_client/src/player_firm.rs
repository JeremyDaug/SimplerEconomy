//! # Player Firm Screen
//!
//! Full-screen management interface for a player-controlled firm, structured
//! around a target `firm_id` so controlled sub-firms can reuse the same screens
//! later.
//!
//! Tabs:
//! - **Home**: owner wellbeing, firm prestige, owner labor assignment, active
//!   modules list (with edit/remove), and module catalog respecting tech locks.
//! - **Module Editor**: dedicated editors for Production, Domestic Merchant,
//!   Border Merchant, and Bank modules.
//! - **Goods & Pricing**: shared firm-wide inventory, daily flows, and bid/ask
//!   `PriceMode` controls (`Auto`, `Absolute`, `Relative`, `Cost`) per good.
//! - **Budget & Shares**: owner pay multiple, profit/excess payouts, reserve
//!   threshold, owner-to-firm coin transfer, share ownership and issue/buyback,
//!   summarized sub-firms, and daily/10d cash-flow breakdown + chart.
//!
//! The screen shell and tab body update all live values and charts in place on
//! daily ticks without rebuilding while the user edits controls.

use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy::ui_widgets::Button;
use simpler_economy::game::econ_module::{EconomicModuleKind, RegistryStage};
use simpler_economy::game::firm::PriceMode;

use crate::frame::BOTTOM_BAR_HEIGHT;
use crate::framing::CONTENT_TOP;
use crate::good_details::{nice_bounds, slot_center, value_y, Canvas};
use crate::palette::{hex, CREAM, INK, OCHRE, PAPER_SHADE, SAGE, SLATE, TERRACOTTA};
use crate::player_firm_data::{
    FirmCashFlowDay, FirmScreenSnapshot, ModuleDetailSnapshot, ModuleRowSnapshot, PlayerAction,
};
use crate::sim_bridge::{SimCommand, SimSnapshot, ThreadedSim};
use crate::{AppMode, FAVORITES_WIDTH};

const MUTED: u32 = 0x5E5952;
const ROW_ALT: u32 = 0xEFE8D8;
const ACTIVE_BG: u32 = 0xF1DFA8;
const CARD_BG: u32 = 0xF9F5EB;
const LOCKED_BG: u32 = 0xDFD7C4;
const NEG_RED: u32 = 0xA84332;

/// Cash-flow chart pixel dimensions.
pub const FLOW_CHART_W: usize = 460;
pub const FLOW_CHART_H: usize = 136;
const M: (f32, f32, f32, f32) = (6.0, 6.0, 8.0, 8.0);

/// # Firm Tab
///
/// Active sub-screen within the Player Firm interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FirmTab {
    #[default]
    Home,
    ModuleEditor(usize),
    Goods,
    Budget,
}

/// # Player Firm State
///
/// Whether the Player Firm screen is open, which firm it targets, and which
/// tab or module editor is active.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerFirmState {
    pub open: bool,
    pub firm_id: Option<usize>,
    pub tab: FirmTab,
    pub proc_industry: Option<usize>,
    /// Process picker text search (case-insensitive substring of the process name).
    pub proc_search: String,
    /// Whether the process search box receives typed characters.
    pub proc_search_focus: bool,
    /// The firm view is shown in its own OS window.
    pub detached: bool,
    /// Good whose stock and price chart is shown on Goods & Pricing.
    pub selected_good: Option<usize>,
    /// Typed deposit rate text, in percent per day.
    pub deposit_rate_input: String,
    /// Typed loan rate text, in percent per day.
    pub loan_rate_input: String,
    /// Which rate box has keyboard focus: None, Some(false) deposit, Some(true) loan.
    pub rate_input_focus: Option<bool>,
}

impl PlayerFirmState {
    /// # Open For
    ///
    /// Opens the firm screen for `firm_id` on the Home tab.
    pub fn open_for(&mut self, firm_id: Option<usize>) {
        self.open = true;
        if firm_id.is_some() {
            self.firm_id = firm_id;
        }
        self.tab = FirmTab::Home;
    }

    /// # Close
    ///
    /// Closes the firm screen.
    pub fn close(&mut self) {
        self.open = false;
        self.proc_search_focus = false;
    }

    /// Whether the process search box is taking keyboard input.
    pub fn search_typing(&self) -> bool {
        self.open && self.proc_search_focus
    }

    /// # Toggle
    ///
    /// Opens the firm screen for `firm_id` if closed, or closes it if open.
    pub fn toggle(&mut self, firm_id: Option<usize>) {
        if self.open {
            self.close();
        } else {
            self.open_for(firm_id);
        }
    }

    /// # Target Firm
    ///
    /// Resolved firm id: explicit selection first, then the player's primary firm.
    pub fn target_firm(&self, snapshot: &SimSnapshot) -> Option<usize> {
        self.firm_id.or(snapshot.player_firm_id)
    }
}

/// # Firm Charts
///
/// Persistent chart image handle redrawn in place on daily updates.
#[derive(Resource, Clone)]
pub struct FirmCharts {
    pub cashflow: Handle<Image>,
    pub home_cash: Handle<Image>,
    pub home_flow: Handle<Image>,
    pub home_well: Handle<Image>,
    pub prod_runs: Handle<Image>,
    pub prod_stock: Handle<Image>,
    pub module_hist: Handle<Image>,
    pub good_chart: Handle<Image>,
    pub budget_bars: Handle<Image>,
    pub sparks: std::collections::HashMap<usize, Handle<Image>>,
}

/// Structural signature of the rendered tab body; only rebuilt when this changes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BodySig {
    NoFirm,
    Home {
        firm_id: usize,
        modules: Vec<(usize, EconomicModuleKind)>,
        catalog_open: Vec<bool>,
        labor_opts: usize,
    },
    ProdEditor {
        firm_id: usize,
        module_index: usize,
        process_id: usize,
        industry: Option<usize>,
        search: String,
        search_focus: bool,
        avail_processes: Vec<usize>,
        optional_goods: Vec<usize>,
    },
    MerchantEditor {
        firm_id: usize,
        module_index: usize,
        is_border: bool,
        goods_count: usize,
    },
    BankEditor {
        firm_id: usize,
        module_index: usize,
        player_controlled: bool,
        rates_auto: bool,
    },
    CheckingBankEditor {
        firm_id: usize,
        module_index: usize,
        player_controlled: bool,
        rates_auto: bool,
    },
    ShareRegistryEditor {
        firm_id: usize,
        module_index: usize,
        stage: RegistryStage,
    },
    MissingModule(usize),
    Goods {
        firm_id: usize,
        goods: Vec<usize>,
        selected: Option<usize>,
        days: usize,
    },
    Budget {
        firm_id: usize,
        holders: usize,
        subfirms: usize,
    },
}

/// # Firm Memory
///
/// Tracks what is currently spawned and drawn so unchanged frames do zero work
/// and daily ticks update values in place.
#[derive(Resource, Default)]
pub struct FirmMemory {
    watching: Option<usize>,
    shell_open: bool,
    body_sig: Option<BodySig>,
    drawn_key: Option<(u64, u64, FirmTab, Option<usize>, bool, String, String, Option<bool>)>,
}

/// Marks the full-screen Player Firm root node.
#[derive(Component)]
pub struct FirmScreenRoot;
/// Marks the inner body container replaced only when `BodySig` changes.
#[derive(Component)]
pub struct FirmBodyRoot;
/// Marks a scrollable pane inside the Player Firm screen.
#[derive(Component)]
pub struct FirmScroll;

/// Marks the New Game warmup overlay banner.
#[derive(Component)]
pub struct WarmupBannerRoot;
/// Marks the warmup text label.
#[derive(Component)]
pub struct WarmupText;
/// Marks the warmup progress fill bar.
#[derive(Component)]
pub struct WarmupFill;

/// Marks tab buttons so active styling updates in place.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirmTabButton(pub FirmTab);

/// Marks toggle chips whose background color reflects active/inactive state.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmChip {
    ProdIndustry(Option<usize>),
    ProdProcess(usize, usize),
    ProdOptional(usize, usize),
    DomesticGood(usize, Option<usize>),
    BorderGood(usize, Option<usize>),
    OwnerLabor(usize, f64_tag::ShareTag),
    ModuleEnabled(usize),
}

/// Small integer tag for owner labor share chip matching.
pub mod f64_tag {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ShareTag(pub u8);
}

/// Marks progress/prestige fill bars updated in place.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmFill {
    Prestige,
    ModuleUtil(usize),
    InputAvail(usize),
}

/// Live text tags updated in place on every new day or command.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmText {
    HeaderTitle,
    HeaderSub,
    // Home
    OwnerName,
    OwnerSolMood,
    OwnerCoinNeeds,
    OwnerPayToday,
    OwnerBelowBasic,
    FirmPrestige,
    OwnerLaborStatus,
    FirmCash,
    FirmTodayFlow,
    FirmCounts,
    ModuleRowSummary(usize),
    // Production editor
    ProdHeader,
    ProdTargetValue,
    ProdOutputs,
    ProdEconomics,
    ProdActual,
    // Domestic merchant editor
    DomEnabledBtn,
    DomBudgetValue,
    DomActivity,
    // Border merchant editor
    BorderEnabledBtn,
    BorderBudgetValue,
    BorderActivity,
    // Bank editor
    BankEnabledBtn,
    BankDepositRate,
    BankLoanRate,
    BankReserveRatio,
    BankSummary,
    BankModeNote,
    BankDepositInput,
    BankLoanInput,
    RegistrySummary,
    // Goods table
    GoodStock(usize),
    GoodMarket(usize),
    GoodFlows(usize),
    GoodBidMode(usize),
    GoodBidVal(usize),
    GoodAskMode(usize),
    GoodAskVal(usize),
    // Budget & Shares
    OwnerPayMultVal,
    ProfitPayoutVal,
    ExcessPayoutVal,
    ReserveDaysVal,
    BudgetCashLine,
    SharesSummary,
    ShareholderRow(usize),
    SubFirmRow(usize),
    FlowToday(usize),
    FlowAvg(usize),
    FlowChartTitle,
    FlowChartY(usize),
    FlowChartX(usize),
    LimitingInput,
    GoodChartTitle,
    PopOutLabel,
    ChartNote(ChartNote),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartNote {
    HomeCash,
    HomeFlow,
    HomeWell,
    ProdRuns,
    ProdStock,
    ModuleHist,
    GoodChart,
    BudgetBars,
}

/// # Firm UI Action
///
/// Button actions within the Player Firm screen, handled by `on_firm_button`.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub enum FirmUiAction {
    Close,
    SetTab(FirmTab),
    AddModule(EconomicModuleKind),
    RemoveModule(usize),
    EditModule(usize),
    SetOwnerLabor(usize, f64),
    SetProcIndustry(Option<usize>),
    FocusProcSearch,
    ClearProcSearch,
    SetProdProcess(usize, usize),
    AdjustProdTarget(usize, f64),
    ToggleProdOptional(usize, usize),
    ToggleDomesticEnabled(usize),
    AdjustDomesticBudgetDays(usize, f64),
    SetDomesticBudgetShare(usize, f64),
    ToggleDomesticGood(usize, Option<usize>),
    ToggleBorderEnabled(usize),
    AdjustBorderBudgetDays(usize, f64),
    SetBorderBudgetShare(usize, f64),
    ToggleBorderGood(usize, Option<usize>),
    ToggleBankEnabled(usize),
    ToggleCheckingAuto(usize),
    ToggleCheckingEnabled(usize),
    ToggleCheckingFiduciary(usize),
    ToggleCheckingReserveAuto(usize),
    AdjustCheckingReserveTarget(usize, f64),
    AdjustBankDepositRate(usize, f64),
    AdjustBankLoanRate(usize, f64),
    /// Focus the numeric rate box. The bool is true for the loan rate.
    FocusBankRateInput(usize, bool),
    /// Apply the typed rate, in percent per day.
    ApplyBankRateInput(usize, bool),
    /// Open the Finance screen with this firm's bank selected.
    OpenFinanceBank,
    /// Toggle automatic deposit and loan rates on the player's bank.
    ToggleBankRatesAuto(usize),
    AdjustBankReserveRatio(usize, f64),
    SetRegistryStage(RegistryStage),
    DropShareRegistry,
    CycleGoodBidMode(usize),
    AdjustGoodBidValue(usize, f64),
    CycleGoodAskMode(usize),
    AdjustGoodAskValue(usize, f64),
    AdjustOwnerPayMult(f64),
    AdjustProfitPayout(f64),
    AdjustExcessPayout(f64),
    AdjustReserveDays(f64),
    TogglePopOut,
    SelectGood(usize),
    TransferOwnerShare(f64),
    IssueShares(f64),
    BuybackShares(f64),
}

/// # Setup Player Firm
///
/// Initializes the firm screen state, chart image, and memory resources.
pub fn setup_player_firm(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let blank = |images: &mut Assets<Image>, w: usize, h: usize| images.add(Canvas::new(w, h, CREAM).image());
    let cashflow = blank(&mut images, FLOW_CHART_W, FLOW_CHART_H);
    commands.insert_resource(FirmCharts {
        cashflow,
        home_cash: blank(&mut images, 280, 92),
        home_flow: blank(&mut images, 280, 92),
        home_well: blank(&mut images, 280, 92),
        prod_runs: blank(&mut images, 320, 100),
        prod_stock: blank(&mut images, 320, 100),
        module_hist: blank(&mut images, 420, 110),
        good_chart: blank(&mut images, 520, 120),
        budget_bars: blank(&mut images, 280, 136),
        sparks: std::collections::HashMap::new(),
    });
    commands.init_resource::<PlayerFirmState>();
    commands.init_resource::<FirmMemory>();
}

/// # Format Coin
///
/// Compact coin formatter with 2 decimal places.
pub fn fmt_coin(v: f64) -> String {
    if !v.is_finite() {
        "-".into()
    } else if v.abs() >= 1000.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// # Format Signed Coin
///
/// Signed coin formatter (`+12.34` / `-4.50`).
pub fn fmt_signed(v: f64) -> String {
    if !v.is_finite() {
        "-".into()
    } else if v.abs() < 0.005 {
        "0.00".into()
    } else if v > 0.0 {
        format!("+{:.2}", v)
    } else {
        format!("{:.2}", v)
    }
}

/// # Format Percent
///
/// Formats a `0.0..=1.0` fraction as a percentage string.

/// # Format Daily Rate
///
/// Formats a daily rate fraction as a percent with two decimals, or more
/// decimals when two would round a nonzero rate to zero.
fn fmt_rate_pct(v: f64) -> String {
    let pct = v * 100.0;
    if pct != 0.0 && pct.abs() < 0.005 {
        format!("{pct:.4}%")
    } else {
        format!("{pct:.2}%")
    }
}

pub fn fmt_pct(v: f64) -> String {
    format!("{:.1}%", v * 100.0)
}

/// # Price Mode Short
///
/// Short label for a `PriceMode` selector button.
pub fn price_mode_short(mode: Option<PriceMode>) -> &'static str {
    match mode {
        None => "Auto",
        Some(PriceMode::Absolute(_)) => "Abs",
        Some(PriceMode::Relative(_)) => "Rel",
        Some(PriceMode::Cost(_)) => "Cost",
    }
}

/// # Price Mode Value
///
/// Formatted numeric setting for a `PriceMode`.
pub fn price_mode_value(mode: Option<PriceMode>) -> String {
    match mode {
        None => "market".into(),
        Some(PriceMode::Absolute(v)) => fmt_coin(v),
        Some(PriceMode::Relative(pct)) => format!("{pct:+.0}%"),
        Some(PriceMode::Cost(pct)) => format!("{pct:+.0}%"),
    }
}

/// # Cycle Price Mode
///
/// Cycles `None -> Absolute -> Relative -> Cost -> None`, seeding sensible
/// initial values from `market_price`. Relative and Cost use percentage points
/// (e.g. `+5.0` means `+5%`, matching `Firm::mode_price`).
pub fn cycle_price_mode(current: Option<PriceMode>, market_price: f64, is_ask: bool) -> Option<PriceMode> {
    let base = market_price.max(0.05);
    match current {
        None => Some(PriceMode::Absolute((base * if is_ask { 1.05 } else { 0.95 }).max(0.01))),
        Some(PriceMode::Absolute(_)) => Some(PriceMode::Relative(if is_ask { 5.0 } else { -5.0 })),
        Some(PriceMode::Relative(_)) => Some(PriceMode::Cost(if is_ask { 15.0 } else { -5.0 })),
        Some(PriceMode::Cost(_)) => None,
    }
}

/// # Step Price Mode
///
/// Adjusts a `PriceMode` value by `dir` (`-1.0` or `+1.0`). If currently
/// `None` (Auto), switches to `Relative` first.
pub fn step_price_mode(current: Option<PriceMode>, dir: f64, market_price: f64) -> Option<PriceMode> {
    match current {
        None => Some(PriceMode::Relative((dir * 5.0).clamp(-90.0, 400.0))),
        Some(PriceMode::Absolute(v)) => {
            let step = (market_price.max(0.1) * 0.05).max(0.01);
            Some(PriceMode::Absolute((v + dir * step).max(0.01)))
        }
        Some(PriceMode::Relative(pct)) => Some(PriceMode::Relative((pct + dir * 5.0).clamp(-90.0, 400.0))),
        Some(PriceMode::Cost(pct)) => Some(PriceMode::Cost((pct + dir * 5.0).clamp(-90.0, 400.0))),
    }
}

/// # Next Target Value
///
/// Steps a production daily target by `delta`, or clears to `None` (Auto) if
/// `delta.is_nan()`.
pub fn next_target_value(current: Option<f64>, delta: f64) -> Option<f64> {
    if delta.is_nan() {
        return None;
    }
    let base = current.unwrap_or(1.0);
    Some((base + delta).clamp(0.0, 1000.0))
}

fn find_module(s: &FirmScreenSnapshot, module_index: usize) -> Option<&ModuleRowSnapshot> {
    s.modules.iter().find(|m| m.module_index == module_index)
}

fn label(text: impl Into<String>, size: f32, color: u32) -> impl Bundle {
    (
        Text::new(text),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(hex(color)),
        bevy::picking::Pickable::IGNORE,
    )
}

fn btn(p: &mut ChildSpawnerCommands, text: &str, action: FirmUiAction, width: f32, bg: u32) {
    p.spawn((
        Button,
        action,
        Node {
            min_width: px(width),
            height: px(26),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(8)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(bg)),
    ))
    .with_child(label(text, 13.0, INK));
}

fn tagged_btn(
    p: &mut ChildSpawnerCommands,
    text: &str,
    tag: FirmText,
    action: FirmUiAction,
    width: f32,
    bg: u32,
) {
    p.spawn((
        Button,
        action,
        Node {
            min_width: px(width),
            height: px(26),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(8)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(bg)),
    ))
    .with_child((label(text, 13.0, INK), tag));
}

fn chip_btn(p: &mut ChildSpawnerCommands, text: &str, action: FirmUiAction, chip: FirmChip) {
    p.spawn((
        Button,
        action,
        chip,
        Node {
            min_width: px(60),
            height: px(26),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(8)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(CREAM)),
    ))
    .with_child(label(text, 12.0, INK));
}

/// Like [card], but allowed to shrink below its content width so long text wraps
/// inside the card instead of pushing the card past the content area.
fn card_constrained(p: &mut ChildSpawnerCommands, title: &str, body: impl FnOnce(&mut ChildSpawnerCommands)) {
    p.spawn((
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(6),
            padding: UiRect::all(px(10)),
            border: UiRect::all(px(1)),
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: px(0),
            min_width: px(0.0),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(CARD_BG)),
    ))
    .with_children(|c| {
        c.spawn(label(title, 15.0, INK));
        body(c);
    });
}

const DEV_BG: u32 = 0xF5BE82;
const DEV_ACTIVE: u32 = 0xEE9E50;
const DEV_DISABLED: u32 = 0xF8E2C9;
const DEV_INK: u32 = 0x9C3D12;

/// # Bank Button
///
/// Spawns a bank control button. When [dev] is true, the button is
/// amber with a dark orange border and starts with a DEV label.
fn bank_btn(p: &mut ChildSpawnerCommands, dev: bool, text: &str, action: FirmUiAction, width: f32, bg: u32) {
    if !dev {
        btn(p, text, action, width, bg);
        return;
    }
    let color = if bg == ACTIVE_BG { DEV_ACTIVE } else { DEV_BG };
    let text = if text.starts_with("DEV:") { text.to_string() } else { format!("DEV {text}") };
    p.spawn((
        Button,
        action,
        Node {
            min_width: px(width),
            height: px(26),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(8)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(DEV_INK)),
        BackgroundColor(hex(color)),
    ))
    .with_child(label(text, 13.0, DEV_INK));
}

/// # Bank Control Card
///
/// Spawns the bank rates and reserves card, styled as a debug panel when
/// [dev] is true.
fn bank_control_card(p: &mut ChildSpawnerCommands, dev: bool, body: impl FnOnce(&mut ChildSpawnerCommands)) {
    bank_control_card_titled(p, dev, "Bank Rates & Reserves", body);
}

/// # Bank Control Card Titled
///
/// Spawns a bank control card named [title], styled as a debug panel when
/// [dev] is true.
fn bank_control_card_titled(p: &mut ChildSpawnerCommands, dev: bool, title: &str, body: impl FnOnce(&mut ChildSpawnerCommands)) {
    if !dev {
        card(p, title, body);
        return;
    }
    p.spawn((
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(6),
            padding: UiRect::all(px(10)),
            border: UiRect::all(px(2)),
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: px(0.0),
            min_width: px(0.0),
            ..default()
        },
        BorderColor::all(hex(DEV_INK)),
        BackgroundColor(hex(0xFFF0DF)),
    ))
    .with_children(|c| {
        c.spawn(label(format!("DEV — {title}"), 15.0, DEV_INK));
        body(c);
    });
}

fn card(p: &mut ChildSpawnerCommands, title: &str, body: impl FnOnce(&mut ChildSpawnerCommands)) {
    p.spawn((
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(6),
            padding: UiRect::all(px(10)),
            border: UiRect::all(px(1)),
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: px(0.0),
            min_width: px(0.0),
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(CARD_BG)),
    ))
    .with_children(|c| {
        c.spawn(label(title, 15.0, INK));
        body(c);
    });
}

fn set_text(t: &mut Text, value: &str) {
    if t.0 != value {
        t.0.clear();
        t.0.push_str(value);
    }
}

/// # On Firm Button
///
/// Handles clicks on any `FirmUiAction` button inside the Player Firm screen.
pub fn on_firm_button(
    activate: On<bevy::picking::events::PointerPress>,
    actions: Query<&FirmUiAction>,
    parents: Query<&ChildOf>,
    mut state: ResMut<PlayerFirmState>,
    snapshot: Res<SimSnapshot>,
    mut sim: ResMut<ThreadedSim>,
    mut finance: ResMut<crate::finance::FinanceState>,
) {
    if activate.original_event_target() != activate.entity {
        return;
    }
    if activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    let mut cur = activate.entity;
    let action = loop {
        if let Ok(a) = actions.get(cur) {
            break *a;
        }
        match parents.get(cur) {
            Ok(p) => cur = p.parent(),
            Err(_) => return,
        }
    };
    let Some(firm_id) = state.target_firm(&snapshot) else {
        if matches!(action, FirmUiAction::Close) {
            state.close();
        }
        return;
    };
    let screen = snapshot.firm_screen.as_ref().filter(|s| s.firm_id == firm_id);

    // Clicking any firm control other than the search box leaves the search box,
    // so later typing does not keep editing the filter.
    if !matches!(action, FirmUiAction::FocusProcSearch) {
        state.proc_search_focus = false;
    }

    match action {
        FirmUiAction::Close => state.close(),
        FirmUiAction::TogglePopOut => state.detached = !state.detached,
        FirmUiAction::SelectGood(good) => state.selected_good = Some(good),
        FirmUiAction::SetTab(tab) => state.tab = tab,
        FirmUiAction::EditModule(idx) => state.tab = FirmTab::ModuleEditor(idx),
        FirmUiAction::AddModule(kind) => {
            sim.send(SimCommand::Player(PlayerAction::AddModule { firm_id, kind, process: None }));
        }
        FirmUiAction::RemoveModule(module_index) => {
            sim.send(SimCommand::Player(PlayerAction::RemoveModule { firm_id, module_index }));
            if state.tab == FirmTab::ModuleEditor(module_index) {
                state.tab = FirmTab::Home;
            }
        }
        FirmUiAction::SetOwnerLabor(process, share) => {
            sim.send(SimCommand::Player(PlayerAction::SetOwnerLabor { slot: 0, process, share }));
        }
        FirmUiAction::SetProcIndustry(ind) => state.proc_industry = ind,
        FirmUiAction::FocusProcSearch => state.proc_search_focus = true,
        FirmUiAction::ClearProcSearch => {
            state.proc_search.clear();
            state.proc_search_focus = false;
        }
        FirmUiAction::SetProdProcess(module_index, process) => {
            if let Some(ModuleDetailSnapshot::Production(p)) =
                screen.and_then(|s| find_module(s, module_index)).map(|m| &m.detail)
            {
                let opts: Vec<usize> = p.optional_inputs.iter().filter(|o| o.2).map(|o| o.0).collect();
                sim.send(SimCommand::Player(PlayerAction::SetProduction {
                    firm_id,
                    module_index,
                    process,
                    target: p.target,
                    optional_inputs: opts,
                }));
            }
        }
        FirmUiAction::AdjustProdTarget(module_index, delta) => {
            if let Some(ModuleDetailSnapshot::Production(p)) =
                screen.and_then(|s| find_module(s, module_index)).map(|m| &m.detail)
            {
                let opts: Vec<usize> = p.optional_inputs.iter().filter(|o| o.2).map(|o| o.0).collect();
                sim.send(SimCommand::Player(PlayerAction::SetProduction {
                    firm_id,
                    module_index,
                    process: p.process_id,
                    target: next_target_value(p.target, delta),
                    optional_inputs: opts,
                }));
            }
        }
        FirmUiAction::ToggleProdOptional(module_index, good) => {
            if let Some(ModuleDetailSnapshot::Production(p)) =
                screen.and_then(|s| find_module(s, module_index)).map(|m| &m.detail)
            {
                let mut opts: Vec<usize> = p.optional_inputs.iter().filter(|o| o.2).map(|o| o.0).collect();
                if let Some(pos) = opts.iter().position(|&g| g == good) {
                    opts.remove(pos);
                } else {
                    opts.push(good);
                }
                sim.send(SimCommand::Player(PlayerAction::SetProduction {
                    firm_id,
                    module_index,
                    process: p.process_id,
                    target: p.target,
                    optional_inputs: opts,
                }));
            }
        }
        FirmUiAction::ToggleDomesticEnabled(module_index) => {
            if let Some(ModuleDetailSnapshot::DomesticMerchant(m)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                sim.send(SimCommand::Player(PlayerAction::SetDomesticMerchant {
                    firm_id,
                    module_index,
                    enabled: !m.enabled,
                    capital_budget: m.capital_budget,
                    allowed_goods: m.allowed_goods.clone(),
                }));
            }
        }
        FirmUiAction::AdjustDomesticBudgetDays(module_index, days_delta) => {
            if let Some(s) = screen {
                if let Some(ModuleDetailSnapshot::DomesticMerchant(m)) = find_module(s, module_index).map(|r| &r.detail) {
                    let day_scale = s.day_running_cost.max(s.coin * 0.02).max(1.0);
                    let capital_budget = if days_delta.is_nan() {
                        None
                    } else {
                        let base = m.capital_budget.unwrap_or((s.coin * 0.25).max(day_scale * 5.0));
                        Some((base + days_delta * day_scale).max(0.0))
                    };
                    sim.send(SimCommand::Player(PlayerAction::SetDomesticMerchant {
                        firm_id,
                        module_index,
                        enabled: m.enabled,
                        capital_budget,
                        allowed_goods: m.allowed_goods.clone(),
                    }));
                }
            }
        }
        FirmUiAction::SetDomesticBudgetShare(module_index, share) => {
            if let Some(s) = screen {
                if let Some(ModuleDetailSnapshot::DomesticMerchant(m)) = find_module(s, module_index).map(|r| &r.detail) {
                    let capital_budget = Some((s.coin * share).max(1.0));
                    sim.send(SimCommand::Player(PlayerAction::SetDomesticMerchant {
                        firm_id,
                        module_index,
                        enabled: m.enabled,
                        capital_budget,
                        allowed_goods: m.allowed_goods.clone(),
                    }));
                }
            }
        }
        FirmUiAction::ToggleDomesticGood(module_index, good) => {
            if let Some(ModuleDetailSnapshot::DomesticMerchant(m)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                let mut allowed = m.allowed_goods.clone();
                match good {
                    None => allowed.clear(),
                    Some(g) => {
                        if let Some(pos) = allowed.iter().position(|&x| x == g) {
                            allowed.remove(pos);
                        } else {
                            allowed.push(g);
                            allowed.sort_unstable();
                        }
                    }
                }
                sim.send(SimCommand::Player(PlayerAction::SetDomesticMerchant {
                    firm_id,
                    module_index,
                    enabled: m.enabled,
                    capital_budget: m.capital_budget,
                    allowed_goods: allowed,
                }));
            }
        }
        FirmUiAction::ToggleBorderEnabled(module_index) => {
            if let Some(ModuleDetailSnapshot::BorderMerchant(m)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                sim.send(SimCommand::Player(PlayerAction::SetBorderMerchant {
                    firm_id,
                    module_index,
                    enabled: !m.enabled,
                    capital_budget: m.capital_budget,
                    allowed_goods: m.allowed_goods.clone(),
                }));
            }
        }
        FirmUiAction::AdjustBorderBudgetDays(module_index, days_delta) => {
            if let Some(s) = screen {
                if let Some(ModuleDetailSnapshot::BorderMerchant(m)) = find_module(s, module_index).map(|r| &r.detail) {
                    let day_scale = s.day_running_cost.max(s.coin * 0.02).max(1.0);
                    let capital_budget = if days_delta.is_nan() {
                        None
                    } else {
                        let base = m.capital_budget.unwrap_or((s.coin * 0.25).max(day_scale * 5.0));
                        Some((base + days_delta * day_scale).max(0.0))
                    };
                    sim.send(SimCommand::Player(PlayerAction::SetBorderMerchant {
                        firm_id,
                        module_index,
                        enabled: m.enabled,
                        capital_budget,
                        allowed_goods: m.allowed_goods.clone(),
                    }));
                }
            }
        }
        FirmUiAction::SetBorderBudgetShare(module_index, share) => {
            if let Some(s) = screen {
                if let Some(ModuleDetailSnapshot::BorderMerchant(m)) = find_module(s, module_index).map(|r| &r.detail) {
                    let capital_budget = Some((s.coin * share).max(1.0));
                    sim.send(SimCommand::Player(PlayerAction::SetBorderMerchant {
                        firm_id,
                        module_index,
                        enabled: m.enabled,
                        capital_budget,
                        allowed_goods: m.allowed_goods.clone(),
                    }));
                }
            }
        }
        FirmUiAction::ToggleBorderGood(module_index, good) => {
            if let Some(ModuleDetailSnapshot::BorderMerchant(m)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                let mut allowed = m.allowed_goods.clone();
                match good {
                    None => allowed.clear(),
                    Some(g) => {
                        if let Some(pos) = allowed.iter().position(|&x| x == g) {
                            allowed.remove(pos);
                        } else {
                            allowed.push(g);
                            allowed.sort_unstable();
                        }
                    }
                }
                sim.send(SimCommand::Player(PlayerAction::SetBorderMerchant {
                    firm_id,
                    module_index,
                    enabled: m.enabled,
                    capital_budget: m.capital_budget,
                    allowed_goods: allowed,
                }));
            }
        }
        FirmUiAction::ToggleCheckingAuto(module_index) => {
            if let Some(ModuleDetailSnapshot::CheckingBank(cb)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                sim.send(SimCommand::Player(PlayerAction::SetCheckingBankRatesAuto {
                    firm_id,
                    module_index,
                    auto: !cb.rates_auto,
                }));
            }
        }
        FirmUiAction::ToggleCheckingFiduciary(module_index) => {
            if let Some(ModuleDetailSnapshot::CheckingBank(cb)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                if !cb.fiduciary_enabled && !cb.fiduciary_unlocked {
                    return;
                }
                sim.send(SimCommand::Player(PlayerAction::SetCheckingBankFiduciary {
                    firm_id,
                    module_index,
                    enabled: !cb.fiduciary_enabled,
                }));
            }
        }
        FirmUiAction::ToggleCheckingReserveAuto(module_index) => {
            if let Some(ModuleDetailSnapshot::CheckingBank(cb)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                sim.send(SimCommand::Player(PlayerAction::SetCheckingBankReserveAuto {
                    firm_id,
                    module_index,
                    auto: !cb.auto_reserve_target,
                }));
            }
        }
        FirmUiAction::AdjustCheckingReserveTarget(module_index, delta) => {
            if let Some(ModuleDetailSnapshot::CheckingBank(cb)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                let next = (cb.target_reserve_ratio + delta).clamp(cb.reserve_floor, 1.0);
                sim.send(SimCommand::Player(PlayerAction::SetCheckingBankReserveTarget {
                    firm_id,
                    module_index,
                    target: next,
                }));
            }
        }
        FirmUiAction::ToggleCheckingEnabled(module_index) => {
            if let Some(ModuleDetailSnapshot::CheckingBank(cb)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                sim.send(SimCommand::Player(PlayerAction::SetCheckingBank {
                    firm_id,
                    module_index,
                    enabled: !cb.enabled,
                    loan_rate: cb.loan_rate,
                    transfer_fee: cb.transfer_fee,
                    account_fee: cb.account_fee,
                }));
            }
        }
        FirmUiAction::ToggleBankEnabled(module_index) => {
            if let Some(ModuleDetailSnapshot::Bank(b)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                sim.send(SimCommand::Player(PlayerAction::SetBank {
                    firm_id,
                    module_index,
                    enabled: !b.enabled,
                    deposit_rate: b.deposit_rate,
                    loan_rate: b.loan_rate,
                    reserve_ratio: b.reserve_ratio,
                }));
            }
        }
        FirmUiAction::FocusBankRateInput(_, loan) => {
            state.rate_input_focus = Some(loan);
            state.proc_search_focus = false;
        }
        FirmUiAction::ApplyBankRateInput(module_index, loan) => {
            let typed = if loan { state.loan_rate_input.clone() } else { state.deposit_rate_input.clone() };
            if let (Ok(percent), Some(ModuleDetailSnapshot::Bank(b))) = (
                typed.trim().parse::<f64>(),
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail),
            ) {
                if b.rates_auto {
                    return;
                }
                if percent.is_finite() {
                    let rate = percent / 100.0;
                    let (deposit_rate, loan_rate) = if loan {
                        (b.deposit_rate, rate.clamp(0.0, 0.10))
                    } else {
                        (rate.clamp(0.0, 0.05), b.loan_rate)
                    };
                    sim.send(SimCommand::Player(PlayerAction::SetBank {
                        firm_id,
                        module_index,
                        enabled: b.enabled,
                        deposit_rate,
                        loan_rate,
                        reserve_ratio: b.reserve_ratio,
                    }));
                }
            }
            state.rate_input_focus = None;
        }
        FirmUiAction::OpenFinanceBank => {
            finance.open_screen();
            finance.selected = Some(firm_id);
            finance.selected_checking = false;
            finance.tab = crate::finance::FinanceTab::Charts;
            // A popped-out bank window stays open; Finance opens in the hub.
            if !state.detached {
                state.close();
            }
        }
        FirmUiAction::ToggleBankRatesAuto(module_index) => {
            if let Some(ModuleDetailSnapshot::Bank(b)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                sim.send(SimCommand::Player(PlayerAction::SetBankRatesAuto {
                    firm_id,
                    module_index,
                    auto: !b.rates_auto,
                }));
            }
        }
        FirmUiAction::AdjustBankDepositRate(module_index, delta) => {
            if let Some(ModuleDetailSnapshot::Bank(b)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                if b.rates_auto {
                    return;
                }
                sim.send(SimCommand::Player(PlayerAction::SetBank {
                    firm_id,
                    module_index,
                    enabled: b.enabled,
                    deposit_rate: (b.deposit_rate + delta).clamp(0.0, 0.25),
                    loan_rate: b.loan_rate,
                    reserve_ratio: b.reserve_ratio,
                }));
            }
        }
        FirmUiAction::AdjustBankLoanRate(module_index, delta) => {
            if let Some(ModuleDetailSnapshot::Bank(b)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                if b.rates_auto {
                    return;
                }
                sim.send(SimCommand::Player(PlayerAction::SetBank {
                    firm_id,
                    module_index,
                    enabled: b.enabled,
                    deposit_rate: b.deposit_rate,
                    loan_rate: (b.loan_rate + delta).clamp(0.0, 0.50),
                    reserve_ratio: b.reserve_ratio,
                }));
            }
        }
        FirmUiAction::SetRegistryStage(stage) => {
            sim.send(SimCommand::Player(PlayerAction::SetShareRegistryStage { firm_id, stage }));
        }
        FirmUiAction::DropShareRegistry => {
            sim.send(SimCommand::Player(PlayerAction::DropShareRegistry { firm_id }));
        }
        FirmUiAction::AdjustBankReserveRatio(module_index, delta) => {
            if let Some(ModuleDetailSnapshot::Bank(b)) =
                screen.and_then(|s| find_module(s, module_index)).map(|r| &r.detail)
            {
                sim.send(SimCommand::Player(PlayerAction::SetBank {
                    firm_id,
                    module_index,
                    enabled: b.enabled,
                    deposit_rate: b.deposit_rate,
                    loan_rate: b.loan_rate,
                    reserve_ratio: (b.reserve_ratio + delta).clamp(0.05, 1.0),
                }));
            }
        }
        FirmUiAction::CycleGoodBidMode(good) => {
            if let Some(row) = screen.and_then(|s| s.goods.iter().find(|r| r.good_id == good)) {
                let bid = cycle_price_mode(row.bid_mode, row.market_price, false);
                sim.send(SimCommand::Player(PlayerAction::SetGoodPrice {
                    firm_id,
                    good,
                    bid,
                    ask: row.ask_mode,
                }));
            }
        }
        FirmUiAction::AdjustGoodBidValue(good, dir) => {
            if let Some(row) = screen.and_then(|s| s.goods.iter().find(|r| r.good_id == good)) {
                let bid = step_price_mode(row.bid_mode, dir, row.market_price);
                sim.send(SimCommand::Player(PlayerAction::SetGoodPrice {
                    firm_id,
                    good,
                    bid,
                    ask: row.ask_mode,
                }));
            }
        }
        FirmUiAction::CycleGoodAskMode(good) => {
            if let Some(row) = screen.and_then(|s| s.goods.iter().find(|r| r.good_id == good)) {
                let ask = cycle_price_mode(row.ask_mode, row.market_price, true);
                sim.send(SimCommand::Player(PlayerAction::SetGoodPrice {
                    firm_id,
                    good,
                    bid: row.bid_mode,
                    ask,
                }));
            }
        }
        FirmUiAction::AdjustGoodAskValue(good, dir) => {
            if let Some(row) = screen.and_then(|s| s.goods.iter().find(|r| r.good_id == good)) {
                let ask = step_price_mode(row.ask_mode, dir, row.market_price);
                sim.send(SimCommand::Player(PlayerAction::SetGoodPrice {
                    firm_id,
                    good,
                    bid: row.bid_mode,
                    ask,
                }));
            }
        }
        FirmUiAction::AdjustOwnerPayMult(delta) => {
            if let Some(s) = screen {
                let b = &s.budget;
                let owner_pay_multiple = if delta.is_nan() { 1.0 } else { (b.owner_pay_multiple + delta).clamp(0.0, 20.0) };
                sim.send(SimCommand::Player(PlayerAction::SetBudgetPolicy {
                    firm_id,
                    owner_pay_multiple,
                    profit_payout_share: b.profit_payout_share,
                    excess_payout_share: b.excess_payout_share,
                    reserve_days: b.reserve_days,
                }));
            }
        }
        FirmUiAction::AdjustProfitPayout(delta) => {
            if let Some(s) = screen {
                let b = &s.budget;
                let profit_payout_share = if delta.is_nan() { 0.5 } else { (b.profit_payout_share + delta).clamp(0.0, 1.0) };
                sim.send(SimCommand::Player(PlayerAction::SetBudgetPolicy {
                    firm_id,
                    owner_pay_multiple: b.owner_pay_multiple,
                    profit_payout_share,
                    excess_payout_share: b.excess_payout_share,
                    reserve_days: b.reserve_days,
                }));
            }
        }
        FirmUiAction::AdjustExcessPayout(delta) => {
            if let Some(s) = screen {
                let b = &s.budget;
                let excess_payout_share = if delta.is_nan() { 0.25 } else { (b.excess_payout_share + delta).clamp(0.0, 1.0) };
                sim.send(SimCommand::Player(PlayerAction::SetBudgetPolicy {
                    firm_id,
                    owner_pay_multiple: b.owner_pay_multiple,
                    profit_payout_share: b.profit_payout_share,
                    excess_payout_share,
                    reserve_days: b.reserve_days,
                }));
            }
        }
        FirmUiAction::AdjustReserveDays(delta) => {
            if let Some(s) = screen {
                let b = &s.budget;
                let reserve_days = if delta.is_nan() { 30.0 } else { (b.reserve_days + delta).clamp(1.0, 365.0) };
                sim.send(SimCommand::Player(PlayerAction::SetBudgetPolicy {
                    firm_id,
                    owner_pay_multiple: b.owner_pay_multiple,
                    profit_payout_share: b.profit_payout_share,
                    excess_payout_share: b.excess_payout_share,
                    reserve_days,
                }));
            }
        }
        FirmUiAction::TransferOwnerShare(share) => {
            let owner_coin = screen.and_then(|s| s.owner.as_ref()).map(|o| o.coin).unwrap_or(0.0);
            let amount = (owner_coin * share).max(0.0);
            if amount > 1e-6 {
                sim.send(SimCommand::Player(PlayerAction::TransferOwnerToFirm { firm_id, amount }));
            }
        }
        FirmUiAction::IssueShares(count) => {
            sim.send(SimCommand::Player(PlayerAction::IssueShares { firm_id, count }));
        }
        FirmUiAction::BuybackShares(count) => {
            sim.send(SimCommand::Player(PlayerAction::BuybackShares { firm_id, count }));
        }
    }
}

/// # Scroll Player Firm
///
/// Routes mouse wheel events to the active scroll container inside the Player
/// Firm screen.
pub fn scroll_player_firm(
    state: Res<PlayerFirmState>,
    mut wheel: MessageReader<MouseWheel>,
    mut scrollables: Query<&mut ScrollPosition, With<FirmScroll>>,
    table_wheel: Res<crate::finance_recent::FirmTableWheel>,
    popouts: Query<Entity, With<FirmPopoutWindow>>,
    primary: Query<Entity, With<bevy::window::PrimaryWindow>>,
) {
    if !state.open {
        return;
    }
    let host = if state.detached { popouts.iter().next() } else { primary.iter().next() };
    let delta: f32 = wheel
        .read()
        .filter(|ev| host.is_none_or(|w| ev.window == w))
        .map(|ev| match ev.unit {
            bevy::input::mouse::MouseScrollUnit::Line => ev.y * 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => ev.y,
        })
        .sum();
    if delta.abs() < 0.01 || table_wheel.0 {
        return;
    }
    for mut sp in &mut scrollables {
        sp.y = (sp.y - delta).max(0.0);
    }
}


fn key_code_char(code: KeyCode) -> Option<char> {
    Some(match code {
        KeyCode::KeyA => 'a',
        KeyCode::KeyB => 'b',
        KeyCode::KeyC => 'c',
        KeyCode::KeyD => 'd',
        KeyCode::KeyE => 'e',
        KeyCode::KeyF => 'f',
        KeyCode::KeyG => 'g',
        KeyCode::KeyH => 'h',
        KeyCode::KeyI => 'i',
        KeyCode::KeyJ => 'j',
        KeyCode::KeyK => 'k',
        KeyCode::KeyL => 'l',
        KeyCode::KeyM => 'm',
        KeyCode::KeyN => 'n',
        KeyCode::KeyO => 'o',
        KeyCode::KeyP => 'p',
        KeyCode::KeyQ => 'q',
        KeyCode::KeyR => 'r',
        KeyCode::KeyS => 's',
        KeyCode::KeyT => 't',
        KeyCode::KeyU => 'u',
        KeyCode::KeyV => 'v',
        KeyCode::KeyW => 'w',
        KeyCode::KeyX => 'x',
        KeyCode::KeyY => 'y',
        KeyCode::KeyZ => 'z',
        KeyCode::Space => ' ',
        KeyCode::Minus => '-',
        KeyCode::Digit0 => '0',
        KeyCode::Digit1 => '1',
        KeyCode::Digit2 => '2',
        KeyCode::Digit3 => '3',
        KeyCode::Digit4 => '4',
        KeyCode::Digit5 => '5',
        KeyCode::Digit6 => '6',
        KeyCode::Digit7 => '7',
        KeyCode::Digit8 => '8',
        KeyCode::Digit9 => '9',
        _ => return None,
    })
}

/// # Type Process Search
///
/// While the process search box is focused, typed characters edit the
/// process-name filter. Backspace deletes, Enter or Escape leaves the box.
pub fn firm_window_has_keyboard(
    detached: bool,
    popouts: &Query<(Entity, &Window), With<FirmPopoutWindow>>,
    primary: &Query<&Window, With<bevy::window::PrimaryWindow>>,
) -> bool {
    if detached {
        popouts.iter().any(|(_, w)| w.focused)
    } else {
        primary.iter().any(|w| w.focused)
    }
}

pub fn type_process_search(
    mut state: ResMut<PlayerFirmState>,
    keys: Res<ButtonInput<KeyCode>>,
    mut typed: MessageReader<bevy::input::keyboard::KeyboardInput>,
    popouts: Query<(Entity, &Window), With<FirmPopoutWindow>>,
    primary: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    if !state.search_typing() || !firm_window_has_keyboard(state.detached, &popouts, &primary) {
        typed.clear();
        return;
    }
    let mut saw_text = false;
    for ev in typed.read() {
        if ev.state != bevy::input::ButtonState::Pressed {
            continue;
        }
        if matches!(ev.key_code, KeyCode::Backspace | KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Escape) {
            continue;
        }
        if let Some(text) = ev.text.as_ref() {
            for ch in text.chars() {
                if !ch.is_control() && state.proc_search.len() < 40 {
                    state.proc_search.push(ch);
                    saw_text = true;
                }
            }
        }
    }
    if keys.just_pressed(KeyCode::Backspace) {
        state.proc_search.pop();
    }
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        state.proc_search_focus = false;
    }
    if saw_text {
        return;
    }
    let codes = [
        KeyCode::KeyA, KeyCode::KeyB, KeyCode::KeyC, KeyCode::KeyD, KeyCode::KeyE, KeyCode::KeyF,
        KeyCode::KeyG, KeyCode::KeyH, KeyCode::KeyI, KeyCode::KeyJ, KeyCode::KeyK, KeyCode::KeyL,
        KeyCode::KeyM, KeyCode::KeyN, KeyCode::KeyO, KeyCode::KeyP, KeyCode::KeyQ, KeyCode::KeyR,
        KeyCode::KeyS, KeyCode::KeyT, KeyCode::KeyU, KeyCode::KeyV, KeyCode::KeyW, KeyCode::KeyX,
        KeyCode::KeyY, KeyCode::KeyZ, KeyCode::Space, KeyCode::Minus,
        KeyCode::Digit0, KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4,
        KeyCode::Digit5, KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8, KeyCode::Digit9,
    ];
    for code in codes {
        if keys.just_pressed(code) {
            if let Some(ch) = key_code_char(code) {
                if state.proc_search.len() < 40 {
                    state.proc_search.push(ch);
                }
            }
        }
    }
    let _ = ();
}

/// # Sync Warmup Banner
///
/// Displays a non-blocking progress banner while New Game warms up the market
/// before seeding the player firm.
pub fn sync_warmup_banner(
    mut commands: Commands,
    mode: Res<State<AppMode>>,
    snapshot: Res<SimSnapshot>,
    roots: Query<Entity, With<WarmupBannerRoot>>,
    mut texts: Query<&mut Text, With<WarmupText>>,
    mut fills: Query<&mut Node, With<WarmupFill>>,
) {
    let active = *mode.get() == AppMode::Playing && snapshot.warmup.is_some();
    if !active {
        for e in &roots {
            commands.entity(e).despawn();
        }
        return;
    }
    let wp = snapshot.warmup.unwrap();
    let pct = if wp.total > 0 { (wp.done as f32 / wp.total as f32).clamp(0.0, 1.0) * 100.0 } else { 0.0 };
    let msg = format!("Warming up market before founding your firm: Day {} / {}", wp.done, wp.total);

    if roots.is_empty() {
        commands
            .spawn((
                WarmupBannerRoot,
                GlobalZIndex(35),
                Node {
                    position_type: PositionType::Absolute,
                    top: px(CONTENT_TOP + 14.0),
                    left: percent(50.0),
                    margin: UiRect::left(px(-220.0)),
                    width: px(440.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(8),
                    padding: UiRect::all(px(14)),
                    border: UiRect::all(px(2)),
                    ..default()
                },
                BorderColor::all(hex(INK)),
                BackgroundColor(hex(CREAM)),
            ))
            .with_children(|p| {
                p.spawn(label("Preparing New World", 16.0, INK));
                p.spawn((label(msg, 13.0, MUTED), WarmupText));
                p.spawn((
                    Node {
                        width: percent(100.0),
                        height: px(12),
                        border: UiRect::all(px(1)),
                        ..default()
                    },
                    BorderColor::all(hex(INK)),
                    BackgroundColor(hex(PAPER_SHADE)),
                ))
                .with_children(|bar| {
                    bar.spawn((
                        WarmupFill,
                        Node { width: percent(pct), height: percent(100.0), ..default() },
                        BackgroundColor(hex(SAGE)),
                    ));
                });
            });
    } else {
        for mut t in &mut texts {
            set_text(&mut t, &msg);
        }
        for mut n in &mut fills {
            n.width = percent(pct);
        }
    }
}

fn compute_body_sig(tab: FirmTab, industry: Option<usize>, search: &str, focus: bool, screen: Option<&FirmScreenSnapshot>, selected: Option<usize>) -> BodySig {
    let Some(s) = screen else {
        return BodySig::NoFirm;
    };
    match tab {
        FirmTab::Home => BodySig::Home {
            firm_id: s.firm_id,
            modules: s.modules.iter().map(|m| (m.module_index, m.kind)).collect(),
            catalog_open: s.catalog.iter().map(|c| c.open).collect(),
            labor_opts: s.owner.as_ref().map(|o| o.available_labor.len()).unwrap_or(0),
        },
        FirmTab::ModuleEditor(idx) => match find_module(s, idx).map(|m| &m.detail) {
            Some(ModuleDetailSnapshot::Production(p)) => BodySig::ProdEditor {
                firm_id: s.firm_id,
                module_index: idx,
                process_id: p.process_id,
                industry,
                search: search.to_string(),
                search_focus: focus,
                avail_processes: p.available_processes.iter().map(|pr| pr.id).collect(),
                optional_goods: p.optional_inputs.iter().map(|o| o.0).collect(),
            },
            Some(ModuleDetailSnapshot::DomesticMerchant(m)) => BodySig::MerchantEditor {
                firm_id: s.firm_id,
                module_index: idx,
                is_border: false,
                goods_count: m.storable_goods.len(),
            },
            Some(ModuleDetailSnapshot::BorderMerchant(m)) => BodySig::MerchantEditor {
                firm_id: s.firm_id,
                module_index: idx,
                is_border: true,
                goods_count: m.tradeable_goods.len(),
            },
            Some(ModuleDetailSnapshot::Bank(b)) => BodySig::BankEditor {
                firm_id: s.firm_id,
                module_index: idx,
                player_controlled: s.player_controlled,
                rates_auto: b.rates_auto,
            },
            Some(ModuleDetailSnapshot::CheckingBank(cb)) => BodySig::CheckingBankEditor {
                firm_id: s.firm_id,
                module_index: idx,
                player_controlled: s.player_controlled,
                rates_auto: cb.rates_auto,
            },
            Some(ModuleDetailSnapshot::ShareRegistry(reg)) => BodySig::ShareRegistryEditor {
                firm_id: s.firm_id,
                module_index: idx,
                stage: reg.stage,
            },
            None => BodySig::MissingModule(idx),
        },
        FirmTab::Goods => BodySig::Goods {
            firm_id: s.firm_id,
            goods: s.goods.iter().map(|g| g.good_id).collect(),
            selected,
            days: s.visual.len(),
        },
        FirmTab::Budget => BodySig::Budget {
            firm_id: s.firm_id,
            holders: s.budget.holders.len().min(8),
            subfirms: s.budget.subfirms.len(),
        },
    }
}

fn spawn_shell(commands: &mut Commands) {
    commands
        .spawn((
            FirmScreenRoot,
            GlobalZIndex(25),
            Node {
                position_type: PositionType::Absolute,
                top: px(CONTENT_TOP),
                left: px(0.0),
                right: px(FAVORITES_WIDTH),
                bottom: px(BOTTOM_BAR_HEIGHT),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(12)),
                row_gap: px(10),
                border: UiRect::right(px(2)),
                ..default()
            },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(CREAM)),
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    width: percent(100.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    row_gap: px(6),
                    flex_wrap: FlexWrap::Wrap,
                    padding: UiRect::bottom(px(8)),
                    border: UiRect::bottom(px(1)),
                    flex_shrink: 0.0,
                    ..default()
                },
                BorderColor::all(hex(INK)),
            ))
            .with_children(|bar| {
                bar.spawn(Node { flex_direction: FlexDirection::Column, row_gap: px(2), ..default() })
                    .with_children(|t| {
                        t.spawn((label("My Firm", 20.0, INK), FirmText::HeaderTitle));
                        t.spawn((label("", 12.0, MUTED), FirmText::HeaderSub));
                    });
                bar.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|tabs| {
                        for (name, tab) in [
                            ("Home", FirmTab::Home),
                            ("Goods & Pricing", FirmTab::Goods),
                            ("Budget & Shares", FirmTab::Budget),
                        ] {
                            tabs.spawn((
                                Button,
                                FirmUiAction::SetTab(tab),
                                FirmTabButton(tab),
                                Node {
                                    min_width: px(96),
                                    height: px(28),
                                    border: UiRect::all(px(1)),
                                    justify_content: JustifyContent::Center,
                                    align_items: AlignItems::Center,
                                    padding: UiRect::horizontal(px(10)),
                                    ..default()
                                },
                                BorderColor::all(hex(INK)),
                                BackgroundColor(hex(CREAM)),
                            ))
                            .with_child(label(name, 13.0, INK));
                        }
                        tagged_btn(tabs, "Pop Out", FirmText::PopOutLabel, FirmUiAction::TogglePopOut, 78.0, PAPER_SHADE);
                        btn(tabs, "Back", FirmUiAction::Close, 64.0, PAPER_SHADE);
                    });
            });

            root.spawn((
                FirmBodyRoot,
                FirmScroll,
                ScrollPosition::default(),
                Node {
                    width: percent(100.0),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Column,
                    row_gap: px(10),
                    overflow: Overflow::scroll_y(),
                    padding: UiRect::right(px(6)),
                    ..default()
                },
            ));
        });
}

fn build_body(
    p: &mut ChildSpawnerCommands,
    tab: FirmTab,
    industry: Option<usize>,
    search: (&str, bool),
    screen: Option<&FirmScreenSnapshot>,
    charts: &FirmCharts,
    selected_good: Option<usize>,
) {
    let Some(s) = screen else {
        p.spawn(label(
            "No player firm is active yet. Start a New Game or Jump Into This World to found your firm.",
            15.0,
            MUTED,
        ));
        return;
    };

    match tab {
        FirmTab::Home => build_home_body(p, s, charts),
        FirmTab::ModuleEditor(idx) => build_module_editor_body(p, s, idx, industry, search, charts),
        FirmTab::Goods => build_goods_body(p, s, charts, selected_good),
        FirmTab::Budget => build_budget_body(p, s, charts),
    }
}

fn build_home_body(p: &mut ChildSpawnerCommands, s: &FirmScreenSnapshot, charts: &FirmCharts) {
    p.spawn(Node {
        width: percent(100.0),
        column_gap: px(10),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|row| {
        card(row, "Owner Wellbeing & Prestige", |c| {
            c.spawn((label("", 14.0, INK), FirmText::OwnerName));
            c.spawn((label("", 13.0, INK), FirmText::OwnerSolMood));
            c.spawn((label("", 13.0, MUTED), FirmText::OwnerCoinNeeds));
            c.spawn((label("", 13.0, INK), FirmText::OwnerPayToday));
            c.spawn((label("", 12.0, MUTED), FirmText::OwnerBelowBasic));
            c.spawn((label("", 13.0, INK), FirmText::FirmPrestige));
            c.spawn((
                Node {
                    width: percent(100.0),
                    height: px(8),
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BorderColor::all(hex(INK)),
                BackgroundColor(hex(PAPER_SHADE)),
            ))
            .with_children(|bar| {
                bar.spawn((
                    FirmFill::Prestige,
                    Node { width: percent(0.0), height: percent(100.0), ..default() },
                    BackgroundColor(hex(OCHRE)),
                ));
            });
            c.spawn((label("", 12.0, MUTED), FirmText::OwnerLaborStatus));
            if let Some(owner) = &s.owner {
                c.spawn(Node {
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: px(6),
                    row_gap: px(4),
                    margin: UiRect::top(px(2)),
                    ..default()
                })
                .with_children(|r| {
                    chip_btn(
                        r,
                        "No Owner Labor",
                        FirmUiAction::SetOwnerLabor(0, 0.0),
                        FirmChip::OwnerLabor(0, f64_tag::ShareTag(0)),
                    );
                    for (pid, pname) in owner.available_labor.iter().take(4) {
                        chip_btn(
                            r,
                            &format!("Work: {pname}"),
                            FirmUiAction::SetOwnerLabor(*pid, 1.0),
                            FirmChip::OwnerLabor(*pid, f64_tag::ShareTag(1)),
                        );
                    }
                });
            }
        });

        card(row, "Firm Overview", |c| {
            c.spawn((label("", 15.0, INK), FirmText::FirmCash));
            c.spawn((label("", 13.0, INK), FirmText::FirmTodayFlow));
            c.spawn((label("", 13.0, MUTED), FirmText::FirmCounts));
            c.spawn(Node { column_gap: px(8), margin: UiRect::top(px(8)), ..default() }).with_children(|r| {
                btn(r, "Open Goods & Pricing", FirmUiAction::SetTab(FirmTab::Goods), 150.0, PAPER_SHADE);
                btn(r, "Open Budget & Shares", FirmUiAction::SetTab(FirmTab::Budget), 150.0, PAPER_SHADE);
            });
        });
    });

    p.spawn(Node { width: percent(100.0), column_gap: px(10), flex_shrink: 0.0, ..default() })
        .with_children(|row| {
            card(row, "Firm Cash", |c| {
                legend(c, &[("cash", SLATE)]);
                chart_image(c, charts.home_cash.clone(), 280.0, 110.0);
                chart_note(c, ChartNote::HomeCash);
            });
            card(row, "Sales vs Costs", |c| {
                legend(c, &[("sales", SAGE), ("costs", TERRACOTTA)]);
                chart_image(c, charts.home_flow.clone(), 280.0, 110.0);
                chart_note(c, ChartNote::HomeFlow);
            });
            card(row, "Owner Wellbeing & Prestige", |c| {
                legend(c, &[("living", SAGE), ("happiness", SLATE), ("prestige", OCHRE)]);
                chart_image(c, charts.home_well.clone(), 280.0, 110.0);
                chart_note(c, ChartNote::HomeWell);
            });
        });

    card(p, "Active Modules", |c| {
        if s.modules.is_empty() {
            c.spawn(label("No modules installed. Add a module below to start operating.", 13.0, MUTED));
        } else {
            for (idx, m) in s.modules.iter().enumerate() {
                let bg = if idx % 2 == 0 { CREAM } else { ROW_ALT };
                c.spawn((
                    Node {
                        width: percent(100.0),
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        padding: UiRect::axes(px(8), px(6)),
                        border: UiRect::all(px(1)),
                        column_gap: px(8),
                        ..default()
                    },
                    BorderColor::all(hex(INK)),
                    BackgroundColor(hex(bg)),
                ))
                .with_children(|row| {
                    row.spawn(Node { flex_direction: FlexDirection::Column, row_gap: px(2), ..default() })
                        .with_children(|info| {
                            info.spawn(label(format!("#{}  {}", m.module_index + 1, m.title), 14.0, INK));
                            info.spawn((label(&m.summary, 12.0, MUTED), FirmText::ModuleRowSummary(m.module_index)));
                            info.spawn((
                                Node {
                                    width: px(160),
                                    height: px(8),
                                    border: UiRect::all(px(1)),
                                    margin: UiRect::top(px(3)),
                                    ..default()
                                },
                                BorderColor::all(hex(INK)),
                                BackgroundColor(hex(PAPER_SHADE)),
                            ))
                            .with_children(|bar| {
                                bar.spawn((
                                    FirmFill::ModuleUtil(m.module_index),
                                    Node { width: percent(0.0), height: percent(100.0), ..default() },
                                    BackgroundColor(hex(SAGE)),
                                ));
                            });
                        });
                    row.spawn(Node { column_gap: px(6), ..default() }).with_children(|acts| {
                        btn(acts, "Edit", FirmUiAction::EditModule(m.module_index), 58.0, ACTIVE_BG);
                        let dev_bank = !s.player_controlled && matches!(m.detail, ModuleDetailSnapshot::Bank(_) | ModuleDetailSnapshot::CheckingBank(_));
                        bank_btn(acts, dev_bank, if dev_bank { "DEV: Remove" } else { "Remove" }, FirmUiAction::RemoveModule(m.module_index), 72.0, PAPER_SHADE);
                    });
                });
            }
        }
    });

    card(p, "Add Economic Module", |c| {
        c.spawn(Node {
            width: percent(100.0),
            flex_wrap: FlexWrap::Wrap,
            column_gap: px(10),
            row_gap: px(8),
            ..default()
        })
        .with_children(|grid| {
            for entry in &s.catalog {
                let bg = if entry.open { CREAM } else { LOCKED_BG };
                grid.spawn((
                    Node {
                        width: px(260),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(6),
                        padding: UiRect::all(px(8)),
                        border: UiRect::all(px(1)),
                        ..default()
                    },
                    BorderColor::all(hex(INK)),
                    BackgroundColor(hex(bg)),
                ))
                .with_children(|box_node| {
                    box_node.spawn(label(&entry.name, 14.0, INK));
                    if entry.open {
                        let desc = match entry.kind {
                            EconomicModuleKind::Production => "Run an unlocked production process.",
                            EconomicModuleKind::DomesticMerchant => "Buy low and sell high locally.",
                            EconomicModuleKind::BorderMerchant => "Import & export across the border.",
                            EconomicModuleKind::Bank => "Accept deposits and originate loans.",
                            EconomicModuleKind::CheckingBank => "On-demand checking accounts, instant transfers, and daily net settlement.",
                            EconomicModuleKind::ShareRegistry => "List shares on the exchange and manage public stage.",
                        };
                        box_node.spawn(label(desc, 12.0, MUTED));
                        btn(
                            box_node,
                            &format!("+ Add {}", entry.name),
                            FirmUiAction::AddModule(entry.kind),
                            130.0,
                            ACTIVE_BG,
                        );
                    } else {
                        let req = entry.unlock_tech.as_deref().unwrap_or("Unknown technology");
                        box_node.spawn(label(format!("Locked - requires: {req}"), 12.0, NEG_RED));
                    }
                });
            }
        });
    });
}

fn build_module_editor_body(p: &mut ChildSpawnerCommands, s: &FirmScreenSnapshot, module_index: usize, industry: Option<usize>, search: (&str, bool), charts: &FirmCharts) {
    p.spawn(Node {
        width: percent(100.0),
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|top| {
        btn(top, "<- Firm Home", FirmUiAction::SetTab(FirmTab::Home), 108.0, PAPER_SHADE);
        let dev_bank = !s.player_controlled && matches!(find_module(s, module_index).map(|m| &m.detail), Some(ModuleDetailSnapshot::Bank(_) | ModuleDetailSnapshot::CheckingBank(_)));
        bank_btn(top, dev_bank, if dev_bank { "DEV: Remove Module" } else { "Remove Module" }, FirmUiAction::RemoveModule(module_index), 120.0, PAPER_SHADE);
    });

    match find_module(s, module_index).map(|m| &m.detail) {
        Some(ModuleDetailSnapshot::Production(prod)) => {
            card(p, "Production Module Editor", |c| {
                c.spawn((label("", 15.0, INK), FirmText::ProdHeader));
                c.spawn((label("", 13.0, INK), FirmText::ProdEconomics));
                c.spawn((label("", 13.0, SAGE), FirmText::ProdActual));
                c.spawn((label("", 12.0, MUTED), FirmText::ProdOutputs));
            });

            p.spawn(Node { width: percent(100.0), column_gap: px(10), flex_shrink: 0.0, ..default() })
                .with_children(|row| {
                    card(row, "Completed vs Target", |c| {
                        legend(c, &[("completed", SAGE), ("target", OCHRE)]);
                        chart_image(c, charts.prod_runs.clone(), 320.0, 110.0);
                        chart_note(c, ChartNote::ProdRuns);
                    });
                    card(row, "Output Stock", |c| {
                        legend(c, &[("output stock", SLATE)]);
                        chart_image(c, charts.prod_stock.clone(), 320.0, 110.0);
                        chart_note(c, ChartNote::ProdStock);
                    });
                });
            card(p, "Input Availability", |c| {
                c.spawn((label("", 12.0, MUTED), FirmText::LimitingInput));
                if let Some(day) = s.visual.last() {
                    if let Some(crate::player_firm_data::ModuleDaySample::Production { inputs, .. }) = day.modules.iter().find(|m| m.index() == module_index) {
                        for (i, inp) in inputs.iter().enumerate() {
                            let ratio = if inp.need > 1e-9 { (inp.held / inp.need).clamp(0.0, 1.0) } else { 1.0 };
                            c.spawn(label(format!("{}  held {:.2} / need {:.2}", inp.name, inp.held, inp.need), 12.0, INK));
                            c.spawn((
                                Node { width: px(280), height: px(8), border: UiRect::all(px(1)), ..default() },
                                BorderColor::all(hex(INK)),
                                BackgroundColor(hex(PAPER_SHADE)),
                            ))
                            .with_children(|bar| {
                                bar.spawn((
                                    FirmFill::InputAvail(i),
                                    Node { width: percent((ratio * 100.0) as f32), height: percent(100.0), ..default() },
                                    BackgroundColor(hex(if ratio + 1e-9 < 1.0 { TERRACOTTA } else { SAGE })),
                                ));
                            });
                        }
                    }
                }
            });

            card(p, "Daily Target", |c| {
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|r| {
                        btn(r, "-1", FirmUiAction::AdjustProdTarget(module_index, -1.0), 40.0, PAPER_SHADE);
                        btn(r, "-0.5", FirmUiAction::AdjustProdTarget(module_index, -0.5), 48.0, PAPER_SHADE);
                        r.spawn((label("", 14.0, INK), FirmText::ProdTargetValue));
                        btn(r, "+0.5", FirmUiAction::AdjustProdTarget(module_index, 0.5), 48.0, PAPER_SHADE);
                        btn(r, "+1", FirmUiAction::AdjustProdTarget(module_index, 1.0), 40.0, PAPER_SHADE);
                        btn(r, "Auto (Open)", FirmUiAction::AdjustProdTarget(module_index, f64::NAN), 92.0, CREAM);
                    });
            });

            card(p, "Optional Inputs", |c| {
                if prod.optional_inputs.is_empty() {
                    c.spawn(label("No optional inputs for this process.", 12.0, MUTED));
                } else {
                    c.spawn(Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6), ..default() })
                        .with_children(|r| {
                            for (gid, gname, _) in &prod.optional_inputs {
                                chip_btn(
                                    r,
                                    gname,
                                    FirmUiAction::ToggleProdOptional(module_index, *gid),
                                    FirmChip::ProdOptional(module_index, *gid),
                                );
                            }
                        });
                }
            });

            card(p, "Process Selection (Commercial Unlocked, Filter by Industry)", |c| {
                c.spawn(Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(4), ..default() })
                    .with_children(|r| {
                        chip_btn(r, "All Industries", FirmUiAction::SetProcIndustry(None), FirmChip::ProdIndustry(None));
                        for (i, ind_name) in prod.industries.iter().enumerate() {
                            chip_btn(
                                r,
                                ind_name,
                                FirmUiAction::SetProcIndustry(Some(i)),
                                FirmChip::ProdIndustry(Some(i)),
                            );
                        }
                    });
                let selected_ind = industry.and_then(|i| prod.industries.get(i)).map(|s| s.as_str());
                let (query, focused) = search;
                let query_lc = query.trim().to_lowercase();
                c.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    margin: UiRect::top(px(6)),
                    ..default()
                })
                .with_children(|r| {
                    r.spawn(label("Search:", 12.0, MUTED));
                    let shown = if query.is_empty() {
                        if focused { "|".to_string() } else { "click to type a process name".to_string() }
                    } else if focused {
                        format!("{query}|")
                    } else {
                        query.to_string()
                    };
                    r.spawn((
                        Button,
                        FirmUiAction::FocusProcSearch,
                        Node {
                            min_width: px(260),
                            height: px(26),
                            border: UiRect::all(px(1)),
                            align_items: AlignItems::Center,
                            padding: UiRect::horizontal(px(8)),
                            ..default()
                        },
                        BorderColor::all(hex(if focused { OCHRE } else { INK })),
                        BackgroundColor(hex(CREAM)),
                    ))
                    .with_child(label(&shown, 12.0, if query.is_empty() && !focused { MUTED } else { INK }));
                    btn(r, "Clear", FirmUiAction::ClearProcSearch, 56.0, PAPER_SHADE);
                });
                c.spawn(Node {
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: px(6),
                    row_gap: px(6),
                    margin: UiRect::top(px(6)),
                    ..default()
                })
                .with_children(|r| {
                    let mut shown_count = 0;
                    for pr in prod
                        .available_processes
                        .iter()
                        .filter(|pr| selected_ind.is_none_or(|ind| pr.industry == ind))
                        .filter(|pr| query_lc.is_empty() || pr.name.to_lowercase().contains(&query_lc))
                    {
                        shown_count += 1;
                        chip_btn(
                            r,
                            &pr.name,
                            FirmUiAction::SetProdProcess(module_index, pr.id),
                            FirmChip::ProdProcess(module_index, pr.id),
                        );
                    }
                    if shown_count == 0 {
                        r.spawn(label("No processes match this search and industry.", 12.0, MUTED));
                    }
                });
            });
        }
        Some(ModuleDetailSnapshot::DomesticMerchant(m)) => {
            card(p, "Domestic Merchant Controls", |c| {
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(8), ..default() })
                    .with_children(|r| {
                        r.spawn(label("Bank open to new business:", 13.0, INK));
                        r.spawn((
                            Button,
                            FirmUiAction::ToggleDomesticEnabled(module_index),
                            FirmChip::ModuleEnabled(module_index),
                            Node {
                                min_width: px(86),
                                height: px(26),
                                border: UiRect::all(px(1)),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                padding: UiRect::horizontal(px(8)),
                                ..default()
                            },
                            BorderColor::all(hex(INK)),
                            BackgroundColor(hex(ACTIVE_BG)),
                        ))
                        .with_child((label("Active", 13.0, INK), FirmText::DomEnabledBtn));
                    });
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|r| {
                        r.spawn(label("Capital Budget:", 13.0, INK));
                        btn(r, "-5d", FirmUiAction::AdjustDomesticBudgetDays(module_index, -5.0), 42.0, PAPER_SHADE);
                        btn(r, "-1d", FirmUiAction::AdjustDomesticBudgetDays(module_index, -1.0), 42.0, PAPER_SHADE);
                        r.spawn((label("", 13.0, INK), FirmText::DomBudgetValue));
                        btn(r, "+1d", FirmUiAction::AdjustDomesticBudgetDays(module_index, 1.0), 42.0, PAPER_SHADE);
                        btn(r, "+5d", FirmUiAction::AdjustDomesticBudgetDays(module_index, 5.0), 42.0, PAPER_SHADE);
                        btn(r, "25% Cash", FirmUiAction::SetDomesticBudgetShare(module_index, 0.25), 74.0, CREAM);
                        btn(r, "50% Cash", FirmUiAction::SetDomesticBudgetShare(module_index, 0.50), 74.0, CREAM);
                        btn(r, "Unlimited", FirmUiAction::AdjustDomesticBudgetDays(module_index, f64::NAN), 82.0, CREAM);
                    });
                c.spawn((label("", 13.0, INK), FirmText::DomActivity));
                c.spawn(label(
                    "Note: Arbitrage spread and lot liquidation remain autonomous; player controls enable/pause, capital cap, and traded goods.",
                    12.0,
                    MUTED,
                ));
            });

            card(p, "Allowed Goods (empty = all storable goods)", |c| {
                c.spawn(Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6), ..default() })
                    .with_children(|r| {
                        chip_btn(
                            r,
                            "All Goods",
                            FirmUiAction::ToggleDomesticGood(module_index, None),
                            FirmChip::DomesticGood(module_index, None),
                        );
                        for (gid, gname, _) in &m.storable_goods {
                            chip_btn(
                                r,
                                gname,
                                FirmUiAction::ToggleDomesticGood(module_index, Some(*gid)),
                                FirmChip::DomesticGood(module_index, Some(*gid)),
                            );
                        }
                    });
            });
            card(p, "Holdings and Profit", |c| {
                legend(c, &[("holdings or imports", SAGE), ("profit or exports", TERRACOTTA)]);
                chart_image(c, charts.module_hist.clone(), 420.0, 120.0);
                chart_note(c, ChartNote::ModuleHist);
            });
        }
        Some(ModuleDetailSnapshot::BorderMerchant(m)) => {
            card(p, "Border Merchant Controls", |c| {
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(8), ..default() })
                    .with_children(|r| {
                        r.spawn(label("Status:", 13.0, INK));
                        r.spawn((
                            Button,
                            FirmUiAction::ToggleBorderEnabled(module_index),
                            FirmChip::ModuleEnabled(module_index),
                            Node {
                                min_width: px(86),
                                height: px(26),
                                border: UiRect::all(px(1)),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                padding: UiRect::horizontal(px(8)),
                                ..default()
                            },
                            BorderColor::all(hex(INK)),
                            BackgroundColor(hex(ACTIVE_BG)),
                        ))
                        .with_child((label("Active", 13.0, INK), FirmText::BorderEnabledBtn));
                    });
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|r| {
                        r.spawn(label("Capital Budget:", 13.0, INK));
                        btn(r, "-5d", FirmUiAction::AdjustBorderBudgetDays(module_index, -5.0), 42.0, PAPER_SHADE);
                        btn(r, "-1d", FirmUiAction::AdjustBorderBudgetDays(module_index, -1.0), 42.0, PAPER_SHADE);
                        r.spawn((label("", 13.0, INK), FirmText::BorderBudgetValue));
                        btn(r, "+1d", FirmUiAction::AdjustBorderBudgetDays(module_index, 1.0), 42.0, PAPER_SHADE);
                        btn(r, "+5d", FirmUiAction::AdjustBorderBudgetDays(module_index, 5.0), 42.0, PAPER_SHADE);
                        btn(r, "25% Cash", FirmUiAction::SetBorderBudgetShare(module_index, 0.25), 74.0, CREAM);
                        btn(r, "50% Cash", FirmUiAction::SetBorderBudgetShare(module_index, 0.50), 74.0, CREAM);
                        btn(r, "Unlimited", FirmUiAction::AdjustBorderBudgetDays(module_index, f64::NAN), 82.0, CREAM);
                    });
                c.spawn((label("", 13.0, INK), FirmText::BorderActivity));
                c.spawn(label(
                    "Note: Cross-border arbitrage picks profitable trades automatically within your enabled status, capital cap, and goods filter.",
                    12.0,
                    MUTED,
                ));
            });

            card(p, "Allowed Goods (empty = all tradeable goods)", |c| {
                c.spawn(Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6), ..default() })
                    .with_children(|r| {
                        chip_btn(
                            r,
                            "All Goods",
                            FirmUiAction::ToggleBorderGood(module_index, None),
                            FirmChip::BorderGood(module_index, None),
                        );
                        for (gid, gname, _) in &m.tradeable_goods {
                            chip_btn(
                                r,
                                gname,
                                FirmUiAction::ToggleBorderGood(module_index, Some(*gid)),
                                FirmChip::BorderGood(module_index, Some(*gid)),
                            );
                        }
                    });
            });
            card(p, "Holdings and Profit", |c| {
                legend(c, &[("holdings or imports", SAGE), ("profit or exports", TERRACOTTA)]);
                chart_image(c, charts.module_hist.clone(), 420.0, 120.0);
                chart_note(c, ChartNote::ModuleHist);
            });
        }
        Some(ModuleDetailSnapshot::CheckingBank(cb)) => {
            let dev = !s.player_controlled;
            // Keep the card to its content height above the recent account tables.
            p.spawn(Node { width: percent(100.0), flex_shrink: 0.0, ..default() }).with_children(|wrapper| {
            bank_control_card_titled(wrapper, dev, "Checking Bank", |c| {
                if dev {
                    c.spawn(label("DEV — debug controls. This bank is not yours; normal players cannot manage it.", 13.0, DEV_INK));
                }
                c.spawn(label(
                    format!(
                        "Status: {}  |  Fiduciary credit: Off (comes in PR 4)  |  Fulfillment: {:.0}%",
                        if cb.enabled { "Open" } else { "Closed" },
                        cb.fulfillment * 100.0,
                    ),
                    13.0,
                    INK,
                ));
                c.spawn(label(
                    format!(
                        "Checking deposits: {:.2} ({} accounts)  |  Loans: {:.2} ({} loans, {:.1}% arrears)",
                        cb.total_deposits, cb.depositor_count, cb.total_loans, cb.loan_count, cb.arrears_share * 100.0,
                    ),
                    13.0,
                    INK,
                ));
                c.spawn(label(
                    format!(
                        "Net settlement due: {:.2}  |  Interbank loans: {:.2}  |  Transfers today: {}  |  Loan rate: {:.3}%/d  |  Net: {:+.2}/d",
                        cb.net_due, cb.interbank_due, cb.transfers_today, cb.loan_rate * 100.0, cb.day_net,
                    ),
                    13.0,
                    MUTED,
                ));
                c.spawn(label(
                    format!(
                        "Checking interest: {:.3}%/d  |  Daily account fee: {:.3}% of balance",
                        cb.deposit_rate * 100.0, cb.account_fee * 100.0,
                    ),
                    13.0,
                    MUTED,
                ));
                c.spawn(label(
                    format!(
                        "Fiduciary: {}  |  Created credit: {:.1}  |  Reserves: actual {:.1}% / target {:.1}% / floor {:.1}%{}",
                        if cb.fiduciary_enabled { "On" } else { "Off" },
                        cb.fiduciary_outstanding,
                        cb.actual_reserve_ratio * 100.0,
                        cb.target_reserve_ratio * 100.0,
                        cb.reserve_floor * 100.0,
                        if cb.watched { format!("  [WATCHED: {}d below floor]", cb.days_below_floor) } else { String::new() },
                    ),
                    13.0,
                    if cb.watched { TERRACOTTA } else { MUTED },
                ));
                if !cb.reasons.is_empty() {
                    c.spawn(label(format!("Warnings: {}", cb.reasons.join(", ")), 12.0, TERRACOTTA));
                }
                c.spawn(Node { column_gap: px(8), row_gap: px(4), flex_wrap: FlexWrap::Wrap, margin: UiRect::top(px(6)), ..default() }).with_children(|row| {
                    let fid_label = if !cb.fiduciary_unlocked && !cb.fiduciary_enabled {
                        "Fiduciary: Locked"
                    } else if cb.fiduciary_enabled {
                        "Fiduciary: On"
                    } else {
                        "Fiduciary: Off"
                    };
                    bank_btn(
                        row,
                        dev,
                        fid_label,
                        FirmUiAction::ToggleCheckingFiduciary(module_index),
                        126.0,
                        if cb.fiduciary_enabled { ACTIVE_BG } else { PAPER_SHADE },
                    );
                    bank_btn(
                        row,
                        dev,
                        if cb.auto_reserve_target { "Reserve: Auto" } else { "Reserve: Manual" },
                        FirmUiAction::ToggleCheckingReserveAuto(module_index),
                        130.0,
                        PAPER_SHADE,
                    );
                    for (lbl, delta) in [("-5pp", -0.05), ("-1pp", -0.01), ("+1pp", 0.01), ("+5pp", 0.05)] {
                        bank_btn(
                            row,
                            dev,
                            lbl,
                            FirmUiAction::AdjustCheckingReserveTarget(module_index, delta),
                            46.0,
                            PAPER_SHADE,
                        );
                    }
                    bank_btn(
                        row,
                        dev,
                        if cb.rates_auto { "Rates: Auto" } else { "Rates: Manual" },
                        FirmUiAction::ToggleCheckingAuto(module_index),
                        120.0,
                        PAPER_SHADE,
                    );
                    bank_btn(
                        row,
                        dev,
                        if cb.enabled { "Pause new business" } else { "Reopen" },
                        FirmUiAction::ToggleCheckingEnabled(module_index),
                        140.0,
                        PAPER_SHADE,
                    );
                    bank_btn(row, dev, "Remove checking bank", FirmUiAction::RemoveModule(module_index), 156.0, PAPER_SHADE);
                });
            });
            });
            p.spawn((
                crate::finance_recent::FirmRecentTables,
                crate::finance_recent::FirmCheckingRecentTables,
                Node { width: percent(100.0), flex_direction: FlexDirection::Column, row_gap: px(5), flex_shrink: 0.0, ..default() },
            ));
        }
        Some(ModuleDetailSnapshot::ShareRegistry(reg)) => {
            card(p, "Share Registry", |c| {
                let stage_wait = if reg.current_turn >= reg.cooldown_until {
                    "Ready".into()
                } else {
                    format!("day {}", reg.cooldown_until)
                };
                let delist_wait = if reg.current_turn >= reg.delist_cooldown_until {
                    "Ready".into()
                } else {
                    format!("day {}", reg.delist_cooldown_until)
                };
                c.spawn((
                    label(
                        format!(
                            "Stage: {} retained (float {:.0})  |  Holders: {}  |  Clerical: {:.2}/d  |  Upkeep: {:.2}/d  |  Fulfillment: {:.0}% (scales payouts)",
                            reg.stage.label(),
                            reg.float_shares,
                            reg.holder_count,
                            reg.daily_clerical_need,
                            reg.last_upkeep_coin,
                            reg.fulfillment * 100.0,
                        ),
                        13.0,
                        INK,
                    ),
                    FirmText::RegistrySummary,
                ));
                c.spawn(label(
                    format!("Next stage change: {}  |  Next delist: {}", stage_wait, delist_wait),
                    12.0,
                    MUTED,
                ));
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(8), ..default() })
                    .with_children(|r| {
                        if let Some((up, open)) = reg.step_up {
                            if open {
                                btn(r, &format!("Step up ({})", up.label()), FirmUiAction::SetRegistryStage(up), 116.0, PAPER_SHADE);
                            }
                        }
                        if let Some((down, open)) = reg.step_down {
                            if open {
                                btn(r, &format!("Step down ({})", down.label()), FirmUiAction::SetRegistryStage(down), 126.0, PAPER_SHADE);
                            }
                        }
                        btn(r, "Drop Registry (Delist)", FirmUiAction::DropShareRegistry, 150.0, PAPER_SHADE);
                    });
            });
        }
        Some(ModuleDetailSnapshot::Bank(b)) => {
            let dev = !s.player_controlled;
            bank_control_card(p, dev, |c| {
                if dev {
                    c.spawn(label("DEV — debug controls. This bank is not yours; normal players cannot manage it.", 13.0, DEV_INK));
                }
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(8), ..default() })
                    .with_children(|r| {
                        r.spawn(label("Status:", 13.0, INK));
                        r.spawn((
                            Button,
                            FirmUiAction::ToggleBankEnabled(module_index),
                            FirmChip::ModuleEnabled(module_index),
                            Node {
                                min_width: px(86),
                                height: px(26),
                                border: UiRect::all(px(1)),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                padding: UiRect::horizontal(px(8)),
                                ..default()
                            },
                            BorderColor::all(hex(if dev { DEV_INK } else { INK })),
                            BackgroundColor(hex(if dev { DEV_ACTIVE } else { ACTIVE_BG })),
                        ))
                        .with_child((label("Open", 13.0, INK), FirmText::BankEnabledBtn));
                    });
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(8), ..default() }).with_children(|r| {
                    let mode = if b.rates_auto { "Auto" } else { "Manual" };
                    r.spawn(label(format!("Rate setting: {mode}"), 13.0, INK));
                    bank_btn(r, dev, if b.rates_auto { "Switch to Manual" } else { "Switch to Auto" }, FirmUiAction::ToggleBankRatesAuto(module_index), 140.0, if b.rates_auto { ACTIVE_BG } else { PAPER_SHADE });
                });
                c.spawn(label(if b.rates_auto { "Auto sets deposit and loan rates each day with the same logic AI banks use. Manual rate controls are off." } else { "Rates are daily, in percent. Steps are percentage points (pp), added to the current rate." }, 12.0, MUTED));
                for (loan, title) in [(false, "Deposit Rate:"), (true, "Loan Rate:")] {
                    c.spawn(Node { align_items: AlignItems::Center, column_gap: px(4), flex_wrap: FlexWrap::Wrap, row_gap: px(3), ..default() })
                        .with_children(|r| {
                            r.spawn(label(title, 13.0, INK));
                            for (text, pp) in [("-1", -1.0), ("-0.5", -0.5), ("-0.1", -0.1), ("-0.01", -0.01)] {
                                let delta = pp / 100.0;
                                let action = if loan { FirmUiAction::AdjustBankLoanRate(module_index, delta) } else { FirmUiAction::AdjustBankDepositRate(module_index, delta) };
                                if b.rates_auto {
                                    r.spawn((
                                        Node { min_width: px(58), height: px(26), border: UiRect::all(px(1)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, padding: UiRect::horizontal(px(8)), ..default() },
                                        BorderColor::all(hex(if dev { DEV_INK } else { INK })),
                                        BackgroundColor(hex(if dev { DEV_DISABLED } else { 0xD9D2C3 })),
                                    )).with_child(label(format!("{text}pp"), 12.0, MUTED));
                                } else {
                                    bank_btn(r, dev, &format!("{text}pp"), action, 58.0, PAPER_SHADE);
                                }
                            }
                            r.spawn((label("", 13.0, INK), if loan { FirmText::BankLoanRate } else { FirmText::BankDepositRate }));
                            for (text, pp) in [("+0.01", 0.01), ("+0.1", 0.1), ("+0.5", 0.5), ("+1", 1.0)] {
                                let delta = pp / 100.0;
                                let action = if loan { FirmUiAction::AdjustBankLoanRate(module_index, delta) } else { FirmUiAction::AdjustBankDepositRate(module_index, delta) };
                                if b.rates_auto {
                                    r.spawn((
                                        Node { min_width: px(58), height: px(26), border: UiRect::all(px(1)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, padding: UiRect::horizontal(px(8)), ..default() },
                                        BorderColor::all(hex(if dev { DEV_INK } else { INK })),
                                        BackgroundColor(hex(if dev { DEV_DISABLED } else { 0xD9D2C3 })),
                                    )).with_child(label(format!("{text}pp"), 12.0, MUTED));
                                } else {
                                    bank_btn(r, dev, &format!("{text}pp"), action, 58.0, PAPER_SHADE);
                                }
                            }
                            let focused = false;
                            let _ = focused;
                            if b.rates_auto {
                                r.spawn((
                                    Node { min_width: px(72), height: px(26), border: UiRect::all(px(1)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, padding: UiRect::horizontal(px(6)), ..default() },
                                    BorderColor::all(hex(if dev { DEV_INK } else { INK })),
                                    BackgroundColor(hex(if dev { DEV_DISABLED } else { 0xD9D2C3 })),
                                )).with_child((label("%", 13.0, MUTED), if loan { FirmText::BankLoanInput } else { FirmText::BankDepositInput }));
                            } else {
                            r.spawn((
                                Button,
                                FirmUiAction::FocusBankRateInput(module_index, loan),
                                Node { min_width: px(72), height: px(26), border: UiRect::all(px(1)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, padding: UiRect::horizontal(px(6)), ..default() },
                                BorderColor::all(hex(if dev { DEV_INK } else { INK })),
                                BackgroundColor(hex(if dev { DEV_BG } else { PAPER_SHADE })),
                            )).with_child((label("%", 13.0, INK), if loan { FirmText::BankLoanInput } else { FirmText::BankDepositInput }));
                            }
                            if b.rates_auto {
                                r.spawn((
                                    Node { min_width: px(40), height: px(26), border: UiRect::all(px(1)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() },
                                    BorderColor::all(hex(if dev { DEV_INK } else { INK })),
                                    BackgroundColor(hex(if dev { DEV_DISABLED } else { 0xD9D2C3 })),
                                )).with_child(label("Set", 12.0, MUTED));
                            } else {
                                bank_btn(r, dev, "Set", FirmUiAction::ApplyBankRateInput(module_index, loan), 40.0, PAPER_SHADE);
                            }
                        });
                }
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|r| {
                        r.spawn(label("Reserve Ratio:", 13.0, INK));
                        bank_btn(r, dev, "-5%", FirmUiAction::AdjustBankReserveRatio(module_index, -0.05), 44.0, PAPER_SHADE);
                        bank_btn(r, dev, "-1%", FirmUiAction::AdjustBankReserveRatio(module_index, -0.01), 44.0, PAPER_SHADE);
                        r.spawn((label("", 13.0, INK), FirmText::BankReserveRatio));
                        bank_btn(r, dev, "+1%", FirmUiAction::AdjustBankReserveRatio(module_index, 0.01), 44.0, PAPER_SHADE);
                        bank_btn(r, dev, "+5%", FirmUiAction::AdjustBankReserveRatio(module_index, 0.05), 44.0, PAPER_SHADE);
                    });
                c.spawn((label("", 13.0, INK), FirmText::BankSummary));
                c.spawn((label("", 12.0, INK), FirmText::BankModeNote));
                btn(c, "Open Finance: bank list and charts", FirmUiAction::OpenFinanceBank, 250.0, PAPER_SHADE);
            });

            p.spawn((
                crate::finance_recent::FirmRecentTables,
                Node { width: percent(100.0), flex_direction: FlexDirection::Column, row_gap: px(5), flex_shrink: 0.0, ..default() },
            ));
            card(p, "Deposits and Loans", |c| {
                legend(c, &[("deposits", SAGE), ("loans", TERRACOTTA)]);
                chart_image(c, charts.module_hist.clone(), 420.0, 120.0);
                chart_note(c, ChartNote::ModuleHist);
            });
        }
        None => {
            p.spawn(label("Module no longer exists. Return to Firm Home.", 14.0, MUTED));
        }
    }
}


fn build_goods_body(p: &mut ChildSpawnerCommands, s: &FirmScreenSnapshot, charts: &FirmCharts, selected: Option<usize>) {
    p.spawn(label(
        "Shared firm-wide inventory and pricing. Click Mode to cycle Auto / Abs (fixed coin) / Rel (market %) / Cost (cost markup %), and use -/+ to adjust.",
        12.0,
        MUTED,
    ));

    if s.goods.is_empty() {
        p.spawn(label("This firm does not handle any goods yet. Add a Production or Merchant module first.", 14.0, MUTED));
        return;
    }

    p.spawn((
        Node {
            width: percent(100.0),
            padding: UiRect::axes(px(8), px(6)),
            border: UiRect::all(px(1)),
            column_gap: px(8),
            align_items: AlignItems::Center,
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(PAPER_SHADE)),
    ))
    .with_children(|hdr| {
        hdr.spawn((label("Good", 13.0, INK), Node { width: px(130), ..default() }));
        hdr.spawn((label("Stock", 13.0, INK), Node { width: px(64), ..default() }));
        hdr.spawn((label("Market", 13.0, INK), Node { width: px(68), ..default() }));
        hdr.spawn((label("Flows (Make/Buy/Sell)", 13.0, INK), Node { width: px(155), ..default() }));
        hdr.spawn((label("Bid Price Setting", 13.0, INK), Node { width: px(195), ..default() }));
        hdr.spawn((label("Ask Price Setting", 13.0, INK), Node { width: px(195), ..default() }));
        hdr.spawn((label("Stock trend", 13.0, INK), Node { width: px(90), ..default() }));
    });

    for (idx, g) in s.goods.iter().enumerate() {
        let bg = if idx % 2 == 0 { CREAM } else { ROW_ALT };
        p.spawn((
            Node {
                width: percent(100.0),
                padding: UiRect::axes(px(8), px(5)),
                border: UiRect::horizontal(px(1)).with_bottom(px(1)),
                column_gap: px(8),
                align_items: AlignItems::Center,
                flex_shrink: 0.0,
                ..default()
            },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(bg)),
        ))
        .with_children(|row| {
            row.spawn((
                Button,
                FirmUiAction::SelectGood(g.good_id),
                Node { width: px(130), max_width: px(130), flex_shrink: 0.0, overflow: Overflow::clip(), ..default() },
            ))
            .with_child((
                label(&g.name, 13.0, INK),
                TextLayout::new(Justify::Left, LineBreak::WordBoundary),
                Node { max_width: px(130), overflow: Overflow::clip(), ..default() },
            ));
            row.spawn((label("", 13.0, INK), FirmText::GoodStock(g.good_id), Node { width: px(64), ..default() }));
            row.spawn((label("", 13.0, MUTED), FirmText::GoodMarket(g.good_id), Node { width: px(68), ..default() }));
            row.spawn((label("", 12.0, MUTED), FirmText::GoodFlows(g.good_id), Node { width: px(155), ..default() }));

            row.spawn(Node { width: px(195), column_gap: px(4), align_items: AlignItems::Center, ..default() })
                .with_children(|c| {
                    tagged_btn(c, "Auto", FirmText::GoodBidMode(g.good_id), FirmUiAction::CycleGoodBidMode(g.good_id), 46.0, ACTIVE_BG);
                    btn(c, "-", FirmUiAction::AdjustGoodBidValue(g.good_id, -1.0), 26.0, PAPER_SHADE);
                    c.spawn((label("", 12.0, INK), FirmText::GoodBidVal(g.good_id), Node { width: px(64), ..default() }));
                    btn(c, "+", FirmUiAction::AdjustGoodBidValue(g.good_id, 1.0), 26.0, PAPER_SHADE);
                });

            row.spawn(Node { width: px(195), column_gap: px(4), align_items: AlignItems::Center, ..default() })
                .with_children(|c| {
                    tagged_btn(c, "Auto", FirmText::GoodAskMode(g.good_id), FirmUiAction::CycleGoodAskMode(g.good_id), 46.0, ACTIVE_BG);
                    btn(c, "-", FirmUiAction::AdjustGoodAskValue(g.good_id, -1.0), 26.0, PAPER_SHADE);
                    c.spawn((label("", 12.0, INK), FirmText::GoodAskVal(g.good_id), Node { width: px(64), ..default() }));
                    btn(c, "+", FirmUiAction::AdjustGoodAskValue(g.good_id, 1.0), 26.0, PAPER_SHADE);
                });
            row.spawn(Node {
                width: px(90),
                height: px(22),
                align_items: AlignItems::FlexEnd,
                column_gap: px(1),
                ..default()
            })
            .with_children(|spark| {
                let vals: Vec<f64> = s.visual.iter().filter_map(|d| d.goods.iter().find(|g2| g2.0 == g.good_id).map(|g2| g2.1)).collect();
                let hi = vals.iter().copied().fold(0.0_f64, f64::max).max(1e-6);
                for v in vals.iter().rev().take(24).rev() {
                    let h = ((*v / hi) * 20.0).clamp(1.0, 20.0) as f32;
                    spark.spawn((
                        Node { width: px(3), height: px(h), ..default() },
                        BackgroundColor(hex(SLATE)),
                    ));
                }
            });
        });
    }
    let chosen = selected.or_else(|| s.goods.first().map(|g| g.good_id));
    card(p, "Selected Good", |c| {
        let name = chosen.and_then(|id| s.goods.iter().find(|g| g.good_id == id).map(|g| g.name.as_str()));
        c.spawn((label(good_chart_title(name), 12.0, MUTED), FirmText::GoodChartTitle));
        legend(c, &[("stock", SAGE), ("price", TERRACOTTA)]);
        chart_image(c, charts.good_chart.clone(), 520.0, 130.0);
        chart_note(c, ChartNote::GoodChart);
    });
}

fn good_chart_title(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{name}. Click a good name to select another good."),
        None => "No good selected. Click a good name to select it.".into(),
    }
}

const FLOW_LABELS: [&str; 9] = [
    "Sales Revenue",
    "Input Costs",
    "Labor Costs",
    "Taxes Paid",
    "Owner Pay",
    "Dividends",
    "Merchant Net",
    "Bank Net",
    "Net Cash Flow",
];

fn build_budget_body(p: &mut ChildSpawnerCommands, s: &FirmScreenSnapshot, charts: &FirmCharts) {
    p.spawn(Node { width: percent(100.0), column_gap: px(10), flex_shrink: 0.0, ..default() })
        .with_children(|row| {
            card(row, "Owner Pay, Payouts & Reserves", |c| {
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|r| {
                        r.spawn((label("Owner Pay:", 13.0, INK), Node { width: px(105), ..default() }));
                        btn(r, "-0.25x", FirmUiAction::AdjustOwnerPayMult(-0.25), 54.0, PAPER_SHADE);
                        r.spawn((label("", 13.0, INK), FirmText::OwnerPayMultVal, Node { min_width: px(120), ..default() }));
                        btn(r, "+0.25x", FirmUiAction::AdjustOwnerPayMult(0.25), 54.0, PAPER_SHADE);
                        btn(r, "1.0x", FirmUiAction::AdjustOwnerPayMult(f64::NAN), 46.0, CREAM);
                    });
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|r| {
                        r.spawn((label("Std Payout:", 13.0, INK), Node { width: px(105), ..default() }));
                        btn(r, "-5%", FirmUiAction::AdjustProfitPayout(-0.05), 44.0, PAPER_SHADE);
                        r.spawn((label("", 13.0, INK), FirmText::ProfitPayoutVal, Node { min_width: px(80), ..default() }));
                        btn(r, "+5%", FirmUiAction::AdjustProfitPayout(0.05), 44.0, PAPER_SHADE);
                        btn(r, "50%", FirmUiAction::AdjustProfitPayout(f64::NAN), 46.0, CREAM);
                    });
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|r| {
                        r.spawn((label("Excess Payout:", 13.0, INK), Node { width: px(105), ..default() }));
                        btn(r, "-5%", FirmUiAction::AdjustExcessPayout(-0.05), 44.0, PAPER_SHADE);
                        r.spawn((label("", 13.0, INK), FirmText::ExcessPayoutVal, Node { min_width: px(80), ..default() }));
                        btn(r, "+5%", FirmUiAction::AdjustExcessPayout(0.05), 44.0, PAPER_SHADE);
                        btn(r, "25%", FirmUiAction::AdjustExcessPayout(f64::NAN), 46.0, CREAM);
                    });
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), ..default() })
                    .with_children(|r| {
                        r.spawn((label("Reserve Days:", 13.0, INK), Node { width: px(105), ..default() }));
                        btn(r, "-5d", FirmUiAction::AdjustReserveDays(-5.0), 44.0, PAPER_SHADE);
                        r.spawn((label("", 13.0, INK), FirmText::ReserveDaysVal, Node { min_width: px(80), ..default() }));
                        btn(r, "+5d", FirmUiAction::AdjustReserveDays(5.0), 44.0, PAPER_SHADE);
                        btn(r, "30d", FirmUiAction::AdjustReserveDays(f64::NAN), 46.0, CREAM);
                    });
            });

            card_constrained(row, "Capital Transfer & Shares", |c| {
                c.spawn((label("", 13.0, INK), FirmText::BudgetCashLine));
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), row_gap: px(4), flex_wrap: FlexWrap::Wrap, ..default() })
                    .with_children(|r| {
                        r.spawn(label("Owner -> Firm:", 12.0, MUTED));
                        btn(r, "10% Purse", FirmUiAction::TransferOwnerShare(0.10), 78.0, ACTIVE_BG);
                        btn(r, "25% Purse", FirmUiAction::TransferOwnerShare(0.25), 78.0, ACTIVE_BG);
                        btn(r, "50% Purse", FirmUiAction::TransferOwnerShare(0.50), 78.0, ACTIVE_BG);
                    });
                c.spawn((label("", 13.0, INK), FirmText::SharesSummary));
                c.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), row_gap: px(4), flex_wrap: FlexWrap::Wrap, ..default() })
                    .with_children(|r| {
                        btn(r, "Treasury -> Owner (+1)", FirmUiAction::IssueShares(1.0), 156.0, PAPER_SHADE);
                        btn(r, "Buyback -> Treasury (-1)", FirmUiAction::BuybackShares(1.0), 166.0, PAPER_SHADE);
                    });
                c.spawn((
                    label(
                        "Note: Treasury/buyback only moves shares between the firm treasury and the owner (buyback returns firm coin to the owner). Public offerings are not yet supported.",
                        11.0,
                        MUTED,
                    ),
                    TextLayout::new(Justify::Left, LineBreak::WordBoundary),
                    Node { width: percent(100.0), max_width: percent(100.0), ..default() },
                ));
                for i in 0..s.budget.holders.len().min(8) {
                    c.spawn((label("", 12.0, MUTED), FirmText::ShareholderRow(i)));
                }
            });
        });

    card(p, "Owned Sub-Firms", |c| {
        if s.budget.subfirms.is_empty() {
            c.spawn(label("No sub-firms owned by this firm.", 12.0, MUTED));
        } else {
            for i in 0..s.budget.subfirms.len() {
                c.spawn((label("", 13.0, INK), FirmText::SubFirmRow(i)));
            }
        }
    });

    p.spawn(Node { width: percent(100.0), column_gap: px(10), flex_shrink: 0.0, ..default() })
        .with_children(|row| {
            card(row, "Money Flows (Today vs 10-Day Avg)", |c| {
                c.spawn(Node { width: percent(100.0), column_gap: px(8), ..default() }).with_children(|h| {
                    h.spawn((label("Category", 12.0, MUTED), Node { width: px(120), ..default() }));
                    h.spawn((label("Today", 12.0, MUTED), Node { width: px(80), ..default() }));
                    h.spawn((label("10d Avg", 12.0, MUTED), Node { width: px(80), ..default() }));
                });
                for (i, name) in FLOW_LABELS.iter().enumerate() {
                    let bold_color = if i == 8 { INK } else { MUTED };
                    c.spawn(Node { width: percent(100.0), column_gap: px(8), ..default() }).with_children(|r| {
                        r.spawn((label(*name, 13.0, bold_color), Node { width: px(120), ..default() }));
                        r.spawn((label("", 13.0, INK), FirmText::FlowToday(i), Node { width: px(80), ..default() }));
                        r.spawn((label("", 13.0, MUTED), FirmText::FlowAvg(i), Node { width: px(80), ..default() }));
                    });
                }
            });

            card(row, "Where Money Goes", |c| {
                legend(c, &[("sales", SAGE), ("inputs", TERRACOTTA), ("labor", OCHRE), ("tax", SLATE), ("owner pay", INK), ("dividends", MUTED)]);
                chart_image(c, charts.budget_bars.clone(), 280.0, 150.0);
                chart_note(c, ChartNote::BudgetBars);
            });
            card(row, "Cash Flow Over Time", |c| {
                legend(c, &[("sales", SAGE), ("outflows", TERRACOTTA), ("net", SLATE)]);
                c.spawn((label("", 12.0, MUTED), FirmText::FlowChartTitle));
                c.spawn(Node { column_gap: px(4), ..default() }).with_children(|plot| {
                    plot.spawn(Node {
                        width: px(52),
                        height: px(FLOW_CHART_H as f32),
                        position_type: PositionType::Relative,
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|axis| {
                        for k in 0..5 {
                            let top = M.2 + (FLOW_CHART_H as f32 - M.2 - M.3) * k as f32 / 4.0 - 7.0;
                            axis.spawn((
                                label("", 10.0, INK),
                                FirmText::FlowChartY(k),
                                Node { position_type: PositionType::Absolute, right: px(2), top: px(top), ..default() },
                            ));
                        }
                    });
                    plot.spawn(Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, flex_shrink: 1.0, min_width: px(0.0), ..default() }).with_children(|col| {
                        col.spawn((
                            ImageNode {
                                image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                                ..ImageNode::new(charts.cashflow.clone())
                            },
                            Node {
                                width: percent(100.0),
                                min_width: px(0.0),
                                height: px(FLOW_CHART_H as f32),
                                border: UiRect::all(px(1)),
                                ..default()
                            },
                            BorderColor::all(hex(INK)),
                        ));
                        col.spawn(Node {
                            width: percent(100.0),
                            min_width: px(0.0),
                            height: px(14),
                            position_type: PositionType::Relative,
                            ..default()
                        })
                        .with_children(|axis| {
                            for k in 0..3 {
                                axis.spawn((
                                    label("", 10.0, INK),
                                    FirmText::FlowChartX(k),
                                    Node { position_type: PositionType::Absolute, left: px(0), top: px(0), ..default() },
                                ));
                            }
                        });
                    });
                });
            });
        });
}


#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirmChartImage;

fn legend(p: &mut ChildSpawnerCommands, items: &[(&str, u32)]) {
    p.spawn(Node {
        width: percent(100.0),
        column_gap: px(10),
        align_items: AlignItems::Center,
        flex_wrap: FlexWrap::Wrap,
        ..default()
    })
    .with_children(|row| {
        for (name, color) in items {
            row.spawn(Node { align_items: AlignItems::Center, column_gap: px(4), ..default() })
                .with_children(|item| {
                    item.spawn((
                        Node { width: px(10), height: px(10), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
                        BorderColor::all(hex(INK)),
                        BackgroundColor(hex(*color)),
                    ));
                    item.spawn(label(*name, 11.0, MUTED));
                });
        }
    });
}

fn chart_note(p: &mut ChildSpawnerCommands, note: ChartNote) {
    p.spawn((
        label("", 11.0, INK),
        FirmText::ChartNote(note),
        TextLayout::new(Justify::Left, LineBreak::WordBoundary),
        Node { width: percent(100.0), ..default() },
    ));
}

fn chart_image(p: &mut ChildSpawnerCommands, image: Handle<Image>, _w: f32, h: f32) {
    p.spawn((
        FirmChartImage,
        ImageNode {
            image_mode: bevy::ui::widget::NodeImageMode::Stretch,
            ..ImageNode::new(image)
        },
        Node {
            width: percent(100.0),
            height: px(h),
            min_width: px(0.0),
            border: UiRect::all(px(1)),
            flex_shrink: 1.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
    ));
}


fn series_note(name: &str, values: &[f64]) -> String {
    let finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return format!("{name}: no history");
    }
    let lo = finite.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let now = *finite.last().unwrap();
    format!("{name} now {now:.2}, min {lo:.2}, max {hi:.2}")
}

fn draw_series(series: &[Vec<f64>], colors: &[u32], w: usize, h: usize) -> Canvas {
    draw_series_scaled(series, colors, w, h, false)
}

fn draw_series_scaled(series: &[Vec<f64>], colors: &[u32], w: usize, h: usize, normalize_each: bool) -> Canvas {
    let mut c = Canvas::new(w, h, CREAM);
    let (l, r, top, bot) = (4.0, 4.0, 6.0, 6.0);
    c.line(l, h as f32 - bot, w as f32 - r, h as f32 - bot, 1.0, INK, 1.0);
    let n = series.iter().map(|s| s.len()).max().unwrap_or(0);
    if n == 0 {
        return c;
    }
    let mut lo = 0.0_f64;
    let mut hi = 0.0_f64;
    for s in series {
        for v in s {
            if v.is_finite() {
                lo = lo.min(*v);
                hi = hi.max(*v);
            }
        }
    }
    if (hi - lo).abs() < 1e-9 {
        hi = lo + 1.0;
    }
    let left = l;
    let right = w as f32 - r;
    let ytop = top;
    let ybot = h as f32 - bot;
    for (si, s) in series.iter().enumerate() {
        let color = colors.get(si).copied().unwrap_or(SLATE);
        let (mut slo, mut shi) = (lo, hi);
        if normalize_each {
            slo = f64::INFINITY;
            shi = f64::NEG_INFINITY;
            for v in s {
                if v.is_finite() {
                    slo = slo.min(*v);
                    shi = shi.max(*v);
                }
            }
            if !slo.is_finite() {
                slo = 0.0;
                shi = 1.0;
            }
            if (shi - slo).abs() < 1e-9 {
                shi = slo + 1.0;
            }
        }
        let mut prev: Option<(f32, f32)> = None;
        for (i, v) in s.iter().enumerate() {
            let x = if n <= 1 { (left + right) * 0.5 } else { left + (right - left) * i as f32 / (n - 1) as f32 };
            let y = ybot - ((v - slo) / (shi - slo)) as f32 * (ybot - ytop);
            if let Some((px0, py0)) = prev {
                c.line(px0, py0, x, y, 1.6, color, 1.0);
            }
            prev = Some((x, y));
        }
    }
    c
}

fn draw_bars(values: &[f64], colors: &[u32], w: usize, h: usize) -> Canvas {
    let mut c = Canvas::new(w, h, CREAM);
    if values.is_empty() {
        return c;
    }
    let hi = values.iter().copied().fold(0.0_f64, f64::max).max(1e-6);
    let n = values.len() as f32;
    let gap = 6.0;
    let bw = ((w as f32 - gap * (n + 1.0)) / n).max(4.0);
    for (i, v) in values.iter().enumerate() {
        let x0 = gap + i as f32 * (bw + gap);
        let bh = ((*v).max(0.0) / hi) as f32 * (h as f32 - 12.0);
        let y1 = h as f32 - 4.0;
        c.fill_rect(x0, y1 - bh, x0 + bw, y1, colors.get(i).copied().unwrap_or(SLATE), 1.0);
    }
    c
}

fn put_image(images: &mut Assets<Image>, handle: &Handle<Image>, canvas: Canvas) {
    if let Some(mut img) = images.get_mut(handle) {
        *img = canvas.image();
    }
}

/// # Draw Cash Flow Chart
///
/// Renders sales revenue (sage), total outflow (terracotta), and net cash flow
/// (slate) over recent days.
pub fn draw_cashflow_chart(series: &[FirmCashFlowDay]) -> (Canvas, (f64, f64)) {
    let mut c = Canvas::new(FLOW_CHART_W, FLOW_CHART_H, CREAM);
    let (l, r, t, b) = M;
    let (w, h) = (FLOW_CHART_W as f32, FLOW_CHART_H as f32);
    for k in 0..=4 {
        let y = t + (h - t - b) * k as f32 / 4.0;
        let ink = if k == 4 { INK } else { 0xCFC4AC };
        c.line(l, y, w - r, y, if k == 4 { 1.4 } else { 1.0 }, ink, 1.0);
    }
    c.line(l, t, l, h - b, 1.4, INK, 1.0);
    if series.is_empty() {
        return (c, (0.0, 1.0));
    }
    let mut lo = 0.0_f64;
    let mut hi = 0.0_f64;
    for d in series {
        let out = d.inputs + d.labor + d.taxes + d.owner_wage + d.dividends;
        lo = lo.min(d.net).min(0.0);
        hi = hi.max(d.sales).max(out).max(d.net);
    }
    let bounds = nice_bounds(lo, hi, true);
    let (left, right, top, bottom) = (l + 4.0, w - r - 4.0, t + 4.0, h - b);
    let n = series.len();
    let draw_line = |c: &mut Canvas, color: u32, f: fn(&FirmCashFlowDay) -> f64| {
        let mut prev: Option<(f32, f32)> = None;
        for (i, d) in series.iter().enumerate() {
            let x = slot_center(i, n, left, right);
            let y = value_y(f(d), bounds.0, bounds.1, top, bottom);
            if let Some((px0, py0)) = prev {
                c.line(px0, py0, x, y, 1.8, color, 1.0);
            }
            prev = Some((x, y));
        }
    };
    draw_line(&mut c, SAGE, |d| d.sales);
    draw_line(&mut c, TERRACOTTA, |d| d.inputs + d.labor + d.taxes + d.owner_wage + d.dividends);
    draw_line(&mut c, SLATE, |d| d.net);
    (c, bounds)
}

fn flow_values(d: &FirmCashFlowDay) -> [f64; 9] {
    [
        d.sales,
        -d.inputs,
        -d.labor,
        -d.taxes,
        -d.owner_wage,
        -d.dividends,
        d.merchant_net,
        d.bank_net,
        d.net,
    ]
}

/// # Sync Player Firm
///
/// Manages the lifecycle of the Player Firm screen, tells the simulation thread
/// which firm to watch, rebuilds the tab body only on structural changes, and
/// updates all live text, chips, fill bars, and charts in place.
#[allow(clippy::too_many_arguments)]
pub fn sync_player_firm(
    mut commands: Commands,
    mode: Res<State<AppMode>>,
    mut state: ResMut<PlayerFirmState>,
    snapshot: Res<SimSnapshot>,
    mut sim: ResMut<ThreadedSim>,
    mut mem: ResMut<FirmMemory>,
    charts: Res<FirmCharts>,
    mut images: ResMut<Assets<Image>>,
    roots: Query<Entity, With<FirmScreenRoot>>,
    body_roots: Query<Entity, With<FirmBodyRoot>>,
    children_q: Query<&Children>,
    mut texts: Query<(&FirmText, &mut Text, &mut Node)>,
    mut tab_btns: Query<(&FirmTabButton, &mut BackgroundColor), (Without<FirmChip>, Without<FirmFill>)>,
    mut chips: Query<(&FirmChip, &mut BackgroundColor), (Without<FirmTabButton>, Without<FirmFill>)>,
    mut fills: Query<(&FirmFill, &mut Node), Without<FirmText>>,
) {
    let open = state.open && *mode.get() == AppMode::Playing;
    let target = if open { state.target_firm(&snapshot) } else { None };
    if open && state.firm_id.is_none() && target.is_some() {
        state.firm_id = target;
    }

    if mem.watching != target {
        sim.send(SimCommand::WatchFirm(target));
        mem.watching = target;
    }

    if !open {
        if mem.shell_open {
            for e in &roots {
                commands.entity(e).despawn();
            }
            mem.shell_open = false;
            mem.body_sig = None;
            mem.drawn_key = None;
        }
        return;
    }

    if !mem.shell_open {
        spawn_shell(&mut commands);
        mem.shell_open = true;
        mem.body_sig = None;
        mem.drawn_key = None;
        return;
    }

    let screen = snapshot.firm_screen.as_ref().filter(|s| Some(s.firm_id) == target);
    let desired_sig = compute_body_sig(state.tab, state.proc_industry, &state.proc_search, state.proc_search_focus, screen, state.selected_good);

    if mem.body_sig.as_ref() != Some(&desired_sig) {
        if let Ok(body_entity) = body_roots.single() {
            if let Ok(kids) = children_q.get(body_entity) {
                for k in kids.iter() {
                    commands.entity(k).despawn();
                }
            }
            commands.entity(body_entity).with_children(|p| {
                build_body(p, state.tab, state.proc_industry, (&state.proc_search, state.proc_search_focus), screen, &charts, state.selected_good);
            });
            mem.body_sig = Some(desired_sig);
            mem.drawn_key = None;
        }
        return;
    }

    let key = (snapshot.day, snapshot.commands_applied, state.tab, target, state.detached, state.deposit_rate_input.clone(), state.loan_rate_input.clone(), state.rate_input_focus);
    if mem.drawn_key.as_ref() == Some(&key) {
        return;
    }
    mem.drawn_key = Some(key);

    for (tb, mut bg) in &mut tab_btns {
        let active = tb.0 == state.tab
            || (tb.0 == FirmTab::Home && matches!(state.tab, FirmTab::ModuleEditor(_)));
        bg.0 = hex(if active { ACTIVE_BG } else { CREAM });
    }

    let Some(s) = screen else {
        for (tag, mut text, _) in &mut texts {
            if *tag == FirmText::HeaderTitle {
                set_text(&mut text, "My Firm");
            } else if *tag == FirmText::HeaderSub {
                set_text(&mut text, "Waiting for firm data...");
            }
        }
        return;
    };

    {
        let vis = &s.visual;
        put_image(&mut images, &charts.home_cash, draw_series(&[vis.iter().map(|d| d.cash).collect()], &[SLATE], 640, 110));
        put_image(&mut images, &charts.home_flow, draw_series(&[vis.iter().map(|d| d.sales).collect(), vis.iter().map(|d| d.costs).collect()], &[SAGE, TERRACOTTA], 640, 110));
        put_image(&mut images, &charts.home_well, draw_series_scaled(&[
            vis.iter().map(|d| d.owner_sol).collect(),
            vis.iter().map(|d| d.owner_happiness).collect(),
            vis.iter().map(|d| d.prestige).collect(),
        ], &[SAGE, SLATE, OCHRE], 640, 110, true));
        if let FirmTab::ModuleEditor(idx) = state.tab {
            let mut completed = Vec::new();
            let mut target = Vec::new();
            let mut stock = Vec::new();
            let mut a = Vec::new();
            let mut b = Vec::new();
            for day in vis {
                if let Some(m) = day.modules.iter().find(|m| m.index() == idx) {
                    match m {
                        crate::player_firm_data::ModuleDaySample::Production { completed: c, target: tg, output_stock, .. } => {
                            completed.push(*c); target.push(*tg); stock.push(*output_stock);
                        }
                        crate::player_firm_data::ModuleDaySample::DomesticMerchant { holdings, profit, .. } => {
                            a.push(*holdings); b.push(*profit);
                        }
                        crate::player_firm_data::ModuleDaySample::BorderMerchant { imported, exported, .. } => {
                            a.push(*imported); b.push(*exported);
                        }
                        crate::player_firm_data::ModuleDaySample::Bank { deposits, loans, .. } | crate::player_firm_data::ModuleDaySample::CheckingBank { deposits, loans, .. } => {
                            a.push(*deposits); b.push(*loans);
                        }
                        crate::player_firm_data::ModuleDaySample::ShareRegistry { float_shares, upkeep, .. } => {
                            a.push(*float_shares); b.push(*upkeep);
                        }
                    }
                }
            }
            put_image(&mut images, &charts.prod_runs, draw_series(&[completed, target], &[SAGE, OCHRE], 640, 110));
            put_image(&mut images, &charts.prod_stock, draw_series(&[stock], &[SLATE], 640, 110));
            put_image(&mut images, &charts.module_hist, draw_series_scaled(&[a, b], &[SAGE, TERRACOTTA], 720, 120, true));
        }
        let chosen = state.selected_good.or_else(|| s.goods.first().map(|g| g.good_id));
        if let Some(gid) = chosen {
            let stock: Vec<f64> = vis.iter().map(|d| d.goods.iter().find(|g| g.0 == gid).map(|g| g.1).unwrap_or(0.0)).collect();
            let price: Vec<f64> = vis.iter().map(|d| d.goods.iter().find(|g| g.0 == gid).map(|g| g.2).unwrap_or(0.0)).collect();
            put_image(&mut images, &charts.good_chart, draw_series_scaled(&[stock, price], &[SAGE, TERRACOTTA], 900, 130, true));
        }
        let today = &s.budget.today;
        put_image(&mut images, &charts.budget_bars, draw_bars(
            &[today.sales, today.inputs, today.labor, today.taxes, today.owner_wage, today.dividends],
            &[SAGE, TERRACOTTA, OCHRE, SLATE, INK, MUTED],
            640, 150,
        ));
    }

    let flow_bounds = if state.tab == FirmTab::Budget {
        let (canvas, bounds) = draw_cashflow_chart(&s.budget.history);
        if let Some(mut img) = images.get_mut(&charts.cashflow) {
            *img = canvas.image();
        }
        bounds
    } else {
        (0.0, 1.0)
    };

    for (fill, mut node) in &mut fills {
        match fill {
            FirmFill::Prestige => node.width = percent(s.prestige.clamp(0.0, 100.0) as f32),
            FirmFill::ModuleUtil(idx) => {
                let util = s.visual.last().and_then(|d| d.modules.iter().find(|m| m.index() == *idx)).map(|m| m.utilization()).unwrap_or(0.0);
                let pct = match s.modules.iter().find(|m| m.module_index == *idx).map(|m| &m.detail) {
                    Some(ModuleDetailSnapshot::Production(_)) | Some(ModuleDetailSnapshot::Bank(_)) => util * 100.0,
                    _ => {
                        let peak = s.visual.iter().flat_map(|d| d.modules.iter()).filter(|m| m.index() == *idx).map(|m| m.utilization()).fold(0.0, f64::max).max(1e-6);
                        (util / peak * 100.0).clamp(0.0, 100.0)
                    }
                };
                node.width = percent(pct as f32);
            }
            FirmFill::InputAvail(_) => {}

        }
    }

    for (chip, mut bg) in &mut chips {
        let on = match *chip {
            FirmChip::OwnerLabor(pid, tag) => match s.owner.as_ref().and_then(|o| o.labor_slots.first()) {
                Some(slot) => {
                    if tag.0 == 0 {
                        slot.share <= 1e-6
                    } else {
                        slot.process_id == pid && slot.share > 1e-6
                    }
                }
                None => tag.0 == 0,
            },
            FirmChip::ProdIndustry(ind) => state.proc_industry == ind,
            FirmChip::ProdProcess(idx, pid) => matches!(
                find_module(s, idx).map(|m| &m.detail),
                Some(ModuleDetailSnapshot::Production(p)) if p.process_id == pid
            ),
            FirmChip::ProdOptional(idx, gid) => match find_module(s, idx).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Production(p)) => {
                    p.optional_inputs.iter().any(|o| o.0 == gid && o.2)
                }
                _ => false,
            },
            FirmChip::DomesticGood(idx, gid) => match find_module(s, idx).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::DomesticMerchant(m)) => match gid {
                    None => m.allowed_goods.is_empty(),
                    Some(g) => m.allowed_goods.contains(&g),
                },
                _ => false,
            },
            FirmChip::BorderGood(idx, gid) => match find_module(s, idx).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::BorderMerchant(m)) => match gid {
                    None => m.allowed_goods.is_empty(),
                    Some(g) => m.allowed_goods.contains(&g),
                },
                _ => false,
            },
            FirmChip::ModuleEnabled(idx) => match find_module(s, idx).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::DomesticMerchant(m)) => m.enabled,
                Some(ModuleDetailSnapshot::BorderMerchant(m)) => m.enabled,
                Some(ModuleDetailSnapshot::Bank(b)) => b.enabled,
                _ => true,
            },
        };
        let dev_bank = !s.player_controlled && matches!(*chip, FirmChip::ModuleEnabled(idx) if matches!(find_module(s, idx).map(|m| &m.detail), Some(ModuleDetailSnapshot::Bank(_) | ModuleDetailSnapshot::CheckingBank(_))));
        bg.0 = hex(if dev_bank {
            if on { DEV_ACTIVE } else { DEV_BG }
        } else if on { ACTIVE_BG } else { CREAM });
    }

    let today_vals = flow_values(&s.budget.today);
    let avg_vals = flow_values(&s.budget.avg_10d);
    let active_idx = match state.tab {
        FirmTab::ModuleEditor(idx) => Some(idx),
        _ => None,
    };

    for (tag, mut text, mut node) in &mut texts {
        let val = match *tag {
            FirmText::HeaderTitle => format!("{}  (#{})", s.name, s.firm_id),
            FirmText::HeaderSub => format!(
                "Day {}  |  Cash: {} {}  |  Prestige: {:.1}  |  Modules: {}",
                s.day,
                fmt_coin(s.coin),
                s.currency_name,
                s.prestige,
                s.modules.len()
            ),
            FirmText::OwnerName => match &s.owner {
                Some(o) => format!("Owner: Pop #{}", o.pop_id),
                None => "Owner: None".into(),
            },
            FirmText::OwnerSolMood => match &s.owner {
                Some(o) => format!("SOL: {:.2}   |   Happiness: {:.2}", o.sol, o.mood),
                None => String::new(),
            },
            FirmText::OwnerCoinNeeds => match &s.owner {
                Some(o) => format!(
                    "Owner Coin: {}   |   Basic Needs Cost: {}/day",
                    fmt_coin(o.coin),
                    fmt_coin(o.basic_needs_cost)
                ),
                None => String::new(),
            },
            FirmText::OwnerPayToday => match &s.owner {
                Some(o) => format!(
                    "Owner Pay Target: {:.2}x ({}/d)  |  Paid Today: {}",
                    o.owner_pay_multiple,
                    fmt_coin(o.owner_pay_multiple * o.basic_needs_cost),
                    fmt_coin(o.today_pay)
                ),
                None => String::new(),
            },
            FirmText::OwnerBelowBasic => match &s.owner {
                Some(o) => format!(
                    "Days below basic needs: {}  (owner does not do subsistence work)",
                    o.days_below_basic
                ),
                None => String::new(),
            },
            FirmText::FirmPrestige => format!("Firm Prestige: {:.1} / 100", s.prestige),
            FirmText::OwnerLaborStatus => match s.owner.as_ref().and_then(|o| o.labor_slots.first()) {
                Some(slot) if slot.share > 1e-6 => {
                    format!("Owner Labor: {} ({:.0}% time)", slot.process_name, slot.share * 100.0)
                }
                _ => "Owner Labor: Not assigned".into(),
            },
            FirmText::FirmCash => format!("Firm Cash: {} {}", fmt_coin(s.coin), s.currency_name),
            FirmText::FirmTodayFlow => format!(
                "Today: Sales {}  |  Net {}",
                fmt_coin(s.budget.today.sales),
                fmt_signed(s.budget.today.net)
            ),
            FirmText::FirmCounts => format!(
                "Modules: {}  |  Tracked Goods: {}  |  Sub-Firms: {}",
                s.modules.len(),
                s.goods.len(),
                s.budget.subfirms.len()
            ),
            FirmText::ModuleRowSummary(idx) => find_module(s, idx).map(|m| m.summary.clone()).unwrap_or_default(),
            FirmText::ProdHeader => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Production(p)) => {
                    format!("Module #{} - Process: {}", active_idx.unwrap_or(0) + 1, p.process_name)
                }
                _ => String::new(),
            },
            FirmText::ProdTargetValue => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Production(p)) => match p.target {
                    Some(t) => format!("Target: {:.2}/day", t),
                    None => "Target: Auto (Open)".into(),
                },
                _ => String::new(),
            },
            FirmText::ProdOutputs => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Production(p)) => format!("Outputs (per run): {}", p.output_summary),
                _ => String::new(),
            },
            FirmText::ProdEconomics => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Production(p)) => format!(
                    "Est. Daily Cost: {}   |   Est. Revenue: {}   |   Est. Margin: {}",
                    fmt_coin(p.est_cost),
                    fmt_coin(p.est_revenue),
                    fmt_signed(p.est_margin)
                ),
                _ => String::new(),
            },
            FirmText::ProdActual => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Production(p)) => format!(
                    "Actual Output Today: completed {:.2} / {:.2} runs  ({:.2} {} made)",
                    p.completed, p.attempted, p.actual_output_units, p.output_good_name
                ),
                _ => String::new(),
            },
            FirmText::DomEnabledBtn => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::DomesticMerchant(m)) => {
                    if m.enabled { "Active".into() } else { "Paused".into() }
                }
                _ => String::new(),
            },
            FirmText::DomBudgetValue => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::DomesticMerchant(m)) => match m.capital_budget {
                    Some(b) => fmt_coin(b),
                    None => "Unlimited".into(),
                },
                _ => String::new(),
            },
            FirmText::DomActivity => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::DomesticMerchant(m)) => format!(
                    "Stock: {:.1} (cost {})  |  Lots: {}  |  Day Net: {}  |  EMA: {}  |  Bought/Sold: {:.1}/{:.1}",
                    m.stock_units,
                    fmt_coin(m.stock_cost),
                    m.lots_count,
                    fmt_signed(m.day_net),
                    fmt_signed(m.ema_profit),
                    m.bought_units,
                    m.sold_units
                ),
                _ => String::new(),
            },
            FirmText::BorderEnabledBtn => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::BorderMerchant(m)) => {
                    if m.enabled { "Active".into() } else { "Paused".into() }
                }
                _ => String::new(),
            },
            FirmText::BorderBudgetValue => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::BorderMerchant(m)) => match m.capital_budget {
                    Some(b) => fmt_coin(b),
                    None => "Unlimited".into(),
                },
                _ => String::new(),
            },
            FirmText::BorderActivity => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::BorderMerchant(m)) => format!(
                    "Today: Imported {:.2}, Exported {:.2}   |   Lifetime: Imported {:.1}, Exported {:.1}",
                    m.day_imported, m.day_exported, m.lifetime_imported, m.lifetime_exported
                ),
                _ => String::new(),
            },
            FirmText::BankEnabledBtn => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Bank(b)) => {
                    let status = if b.enabled { "Open" } else { "Paused" };
                    if s.player_controlled { status.into() } else { format!("DEV {status}") }
                }
                _ => String::new(),
            },
            FirmText::BankDepositRate => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Bank(b)) => fmt_rate_pct(b.deposit_rate),
                _ => String::new(),
            },
            FirmText::BankLoanRate => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Bank(b)) => fmt_rate_pct(b.loan_rate),
                _ => String::new(),
            },
            FirmText::BankReserveRatio => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Bank(b)) => fmt_pct(b.reserve_ratio),
                _ => String::new(),
            },
            FirmText::RegistrySummary => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::ShareRegistry(reg)) => format!(
                    "Stage: {} retained (float {:.0})  |  Holders: {}  |  Clerical: {:.2}/d  |  Upkeep: {:.2}/d  |  Fulfillment: {:.0}% (scales payouts)",
                    reg.stage.label(),
                    reg.float_shares,
                    reg.holder_count,
                    reg.daily_clerical_need,
                    reg.last_upkeep_coin,
                    reg.fulfillment * 100.0,
                ),
                _ => String::new(),
            },
            FirmText::BankSummary => match active_idx.and_then(|i| find_module(s, i)).map(|m| &m.detail) {
                Some(ModuleDetailSnapshot::Bank(b)) => {
                    let status = if !b.enabled {
                        "Paused: closed to new business".to_string()
                    } else if b.reasons.is_empty() {
                        "Healthy".to_string()
                    } else {
                        format!("Troubled: {}", b.reasons.join(", "))
                    };
                    let reserve = if b.total_deposits > 0.0 {
                        format!("{} / {}", fmt_pct(b.reserve_held), fmt_pct(b.reserve_ratio))
                    } else {
                        format!("- / {}", fmt_pct(b.reserve_ratio))
                    };
                    format!(
                        "Status: {status}. Deposits: {} ({}). Loans: {} ({}). Cash: {}. Reserve held / required: {reserve}. Arrears: {}. Day net: {}.",
                        fmt_coin(b.total_deposits),
                        b.depositor_count,
                        fmt_coin(b.total_loans),
                        b.loan_count,
                        fmt_coin(b.cash),
                        fmt_pct(b.arrears_share),
                        fmt_signed(b.day_net),
                    )
                }
                _ => String::new(),
            },
            FirmText::BankModeNote => {
                let mode = if s.banking_manual { "Manual" } else { "Automatic (avoids troubled banks)" };
                format!("Your banking mode as a depositor and borrower: {mode}. That mode decides how you place deposits and take loans. It does not switch this bank module on or off. Open Finance to see every bank, its status, and its charts.")
            }
            FirmText::BankDepositInput => {
                let text = if state.deposit_rate_input.is_empty() { "type %".to_string() } else { state.deposit_rate_input.clone() };
                if state.rate_input_focus == Some(false) { format!("{text}|") } else { text }
            }
            FirmText::BankLoanInput => {
                let text = if state.loan_rate_input.is_empty() { "type %".to_string() } else { state.loan_rate_input.clone() };
                if state.rate_input_focus == Some(true) { format!("{text}|") } else { text }
            }
            FirmText::GoodStock(gid) => s
                .goods
                .iter()
                .find(|g| g.good_id == gid)
                .map(|g| format!("{:.2}", g.inventory))
                .unwrap_or_default(),
            FirmText::GoodMarket(gid) => s
                .goods
                .iter()
                .find(|g| g.good_id == gid)
                .map(|g| fmt_coin(g.market_price))
                .unwrap_or_default(),
            FirmText::GoodFlows(gid) => s
                .goods
                .iter()
                .find(|g| g.good_id == gid)
                .map(|g| format!("+{:.1} / +{:.1} / -{:.1}", g.day_made, g.day_bought, g.day_sold))
                .unwrap_or_default(),
            FirmText::GoodBidMode(gid) => s
                .goods
                .iter()
                .find(|g| g.good_id == gid)
                .map(|g| price_mode_short(g.bid_mode).to_string())
                .unwrap_or_default(),
            FirmText::GoodBidVal(gid) => s
                .goods
                .iter()
                .find(|g| g.good_id == gid)
                .map(|g| price_mode_value(g.bid_mode))
                .unwrap_or_default(),
            FirmText::GoodAskMode(gid) => s
                .goods
                .iter()
                .find(|g| g.good_id == gid)
                .map(|g| price_mode_short(g.ask_mode).to_string())
                .unwrap_or_default(),
            FirmText::GoodAskVal(gid) => s
                .goods
                .iter()
                .find(|g| g.good_id == gid)
                .map(|g| price_mode_value(g.ask_mode))
                .unwrap_or_default(),
            FirmText::OwnerPayMultVal => format!(
                "{:.2}x ({}/d)",
                s.budget.owner_pay_multiple,
                fmt_coin(s.budget.owner_pay_multiple * s.budget.owner_basic_needs)
            ),
            FirmText::ProfitPayoutVal => fmt_pct(s.budget.profit_payout_share),
            FirmText::ExcessPayoutVal => fmt_pct(s.budget.excess_payout_share),
            FirmText::ReserveDaysVal => format!(
                "{:.0}d ({})",
                s.budget.reserve_days,
                fmt_coin(s.budget.reserve_target_coin)
            ),
            FirmText::BudgetCashLine => format!(
                "Firm Cash: {}   |   Owner Coin: {}",
                fmt_coin(s.coin),
                fmt_coin(s.owner.as_ref().map(|o| o.coin).unwrap_or(0.0))
            ),
            FirmText::SharesSummary => format!(
                "Shares: {:.1} out / {:.1} total (Treasury: {:.1}, Est: {}/sh)",
                s.budget.outstanding_shares,
                s.budget.total_shares,
                s.budget.treasury_shares,
                fmt_coin(s.budget.share_value)
            ),
            FirmText::ShareholderRow(i) => s
                .budget
                .holders
                .get(i)
                .map(|(h, sh, pct)| format!("{h} - {sh:.1} shares ({pct:.0}%)"))
                .unwrap_or_default(),
            FirmText::SubFirmRow(i) => s
                .budget
                .subfirms
                .get(i)
                .map(|sf| {
                    format!(
                        "{} (#{})  |  Stake: {:.0}%  |  Cash: {}  |  Net/day: {}",
                        sf.name,
                        sf.firm_id,
                        sf.ownership_pct,
                        fmt_coin(sf.cash),
                        fmt_signed(sf.daily_net),
                    )
                })
                .unwrap_or_default(),
            FirmText::FlowToday(i) => fmt_signed(today_vals[i]),
            FirmText::FlowAvg(i) => fmt_signed(avg_vals[i]),
            FirmText::LimitingInput => {
                let mut msg = "No input history yet.".to_string();
                if let (Some(idx), Some(day)) = (active_idx, s.visual.last()) {
                    if let Some(crate::player_firm_data::ModuleDaySample::Production { inputs, .. }) = day.modules.iter().find(|m| m.index() == idx) {
                        let limiting = inputs.iter().min_by(|a, b| {
                            let ra = if a.need > 1e-9 { a.held / a.need } else { 1.0 };
                            let rb = if b.need > 1e-9 { b.held / b.need } else { 1.0 };
                            ra.partial_cmp(&rb).unwrap_or(std::cmp::Ordering::Equal)
                        });
                        msg = match limiting {
                            Some(inp) => format!("Limiting input: {} (held {:.2}, need {:.2})", inp.name, inp.held, inp.need),
                            None => "No required inputs.".to_string(),
                        };
                    }
                }
                msg
            }
            FirmText::GoodChartTitle => {
                let chosen = state.selected_good.or_else(|| s.goods.first().map(|g| g.good_id));
                good_chart_title(chosen.and_then(|id| s.goods.iter().find(|g| g.good_id == id)).map(|g| g.name.as_str()))
            },

            FirmText::ChartNote(note) => {
                let vis = &s.visual;
                let last_mod = |idx: usize| vis.iter().rev().find_map(|d| d.modules.iter().find(|m| m.index() == idx));
                match note {
                    ChartNote::HomeCash => series_note("cash", &vis.iter().map(|d| d.cash).collect::<Vec<_>>()),
                    ChartNote::HomeFlow => {
                        let sales: Vec<f64> = vis.iter().map(|d| d.sales).collect();
                        let costs: Vec<f64> = vis.iter().map(|d| d.costs).collect();
                        format!("{}   |   {}", series_note("sales", &sales), series_note("costs", &costs))
                    }
                    ChartNote::HomeWell => {
                        let sol: Vec<f64> = vis.iter().map(|d| d.owner_sol).collect();
                        let hap: Vec<f64> = vis.iter().map(|d| d.owner_happiness).collect();
                        let pre: Vec<f64> = vis.iter().map(|d| d.prestige).collect();
                        format!("{}
{}
{}  (scaled separately)", series_note("living", &sol), series_note("happiness", &hap), series_note("prestige", &pre))
                    }
                    ChartNote::ProdRuns | ChartNote::ProdStock | ChartNote::ModuleHist => {
                        let idx = active_idx;
                        let mut a = Vec::new();
                        let mut b = Vec::new();
                        let mut c = Vec::new();
                        let mut names = ("holdings", "profit");
                        if let Some(idx) = idx {
                            for day in vis {
                                if let Some(m) = day.modules.iter().find(|m| m.index() == idx) {
                                    match m {
                                        crate::player_firm_data::ModuleDaySample::Production { completed, target, output_stock, .. } => {
                                            a.push(*completed); b.push(*target); c.push(*output_stock);
                                        }
                                        crate::player_firm_data::ModuleDaySample::DomesticMerchant { holdings, profit, .. } => {
                                            a.push(*holdings); b.push(*profit);
                                        }
                                        crate::player_firm_data::ModuleDaySample::BorderMerchant { imported, exported, .. } => {
                                            a.push(*imported); b.push(*exported);
                                            names = ("imports", "exports");
                                        }
                                        crate::player_firm_data::ModuleDaySample::Bank { deposits, loans, .. } | crate::player_firm_data::ModuleDaySample::CheckingBank { deposits, loans, .. } => {
                                            a.push(*deposits); b.push(*loans);
                                            names = ("deposits", "loans");
                                        }
                                        crate::player_firm_data::ModuleDaySample::ShareRegistry { float_shares, upkeep, .. } => {
                                            a.push(*float_shares); b.push(*upkeep);
                                            names = ("float", "upkeep");
                                        }
                                    }
                                }
                            }
                        }
                        let _ = last_mod;
                        match note {
                            ChartNote::ProdRuns => format!("{}   |   {}", series_note("completed", &a), series_note("target", &b)),
                            ChartNote::ProdStock => series_note("stock", &c),
                            _ => format!("{}   |   {}", series_note(names.0, &a), series_note(names.1, &b)),
                        }
                    }
                    ChartNote::GoodChart => {
                        let chosen = state.selected_good.or_else(|| s.goods.first().map(|g| g.good_id));
                        if let Some(gid) = chosen {
                            let stock: Vec<f64> = vis.iter().map(|d| d.goods.iter().find(|g| g.0 == gid).map(|g| g.1).unwrap_or(0.0)).collect();
                            let price: Vec<f64> = vis.iter().map(|d| d.goods.iter().find(|g| g.0 == gid).map(|g| g.2).unwrap_or(0.0)).collect();
                            format!("{}   |   {}", series_note("stock", &stock), series_note("price", &price))
                        } else {
                            "No good selected.".into()
                        }
                    }
                    ChartNote::BudgetBars => {
                        let today = &s.budget.today;
                        format!(
                            "sales {:.2}   inputs {:.2}   labor {:.2}   tax {:.2}   owner pay {:.2}   dividends {:.2}",
                            today.sales, today.inputs, today.labor, today.taxes, today.owner_wage, today.dividends
                        )
                    }
                }
            }
            FirmText::PopOutLabel => if state.detached { "Dock".into() } else { "Pop Out".into() },
            FirmText::FlowChartTitle => format!(
                "{} days",
                s.budget.history.len()
            ),
            FirmText::FlowChartY(k) => fmt_coin(flow_bounds.1 - (flow_bounds.1 - flow_bounds.0) * k as f64 / 4.0),
            FirmText::FlowChartX(k) => {
                let series = &s.budget.history;
                if series.is_empty() {
                    String::new()
                } else {
                    let n = series.len();
                    let i = match k { 0 => 0, 1 => (n - 1) / 2, _ => n - 1 };
                    let lbl = format!("Day {}", series[i].day);
                    let (l, r, _, _) = M;
                    let x = slot_center(i, n, l + 4.0, FLOW_CHART_W as f32 - r - 4.0);
                    let approx_w = lbl.len() as f32 * 6.2;
                    let lx = if n == 1 {
                        x - approx_w / 2.0
                    } else if k == 0 {
                        x - 4.0
                    } else if i == n - 1 {
                        x - approx_w + 4.0
                    } else {
                        x - approx_w / 2.0
                    };
                    let frac = (lx.clamp(0.0, FLOW_CHART_W as f32 - approx_w)) / FLOW_CHART_W as f32;
                    node.left = percent(frac * 100.0);
                    lbl
                }
            }
        };
        set_text(&mut text, &val);
    }
}

#[cfg(test)]
mod player_firm_ui_should {
    use super::*;

    #[test]
    fn toggle_and_preserve_target_firm_id() {
        let mut st = PlayerFirmState::default();
        assert!(!st.open);
        st.open_for(Some(42));
        assert!(st.open);
        assert_eq!(st.firm_id, Some(42));
        assert_eq!(st.tab, FirmTab::Home);
        st.tab = FirmTab::Budget;
        st.toggle(Some(42));
        assert!(!st.open);
        st.toggle(None);
        assert!(st.open);
        assert_eq!(st.firm_id, Some(42));
        assert_eq!(st.tab, FirmTab::Home);
    }

    #[test]
    fn cycle_and_step_price_modes_cleanly() {
        let m1 = cycle_price_mode(None, 10.0, true);
        assert!(matches!(m1, Some(PriceMode::Absolute(_))));
        let m2 = cycle_price_mode(m1, 10.0, true);
        assert!(matches!(m2, Some(PriceMode::Relative(_))));
        let m3 = cycle_price_mode(m2, 10.0, true);
        assert!(matches!(m3, Some(PriceMode::Cost(_))));
        assert_eq!(cycle_price_mode(m3, 10.0, true), None);

        let stepped = step_price_mode(Some(PriceMode::Relative(5.0)), 1.0, 10.0);
        assert_eq!(stepped, Some(PriceMode::Relative(10.0)));
        assert_eq!(next_target_value(Some(2.0), 0.5), Some(2.5));
        assert_eq!(next_target_value(Some(2.0), f64::NAN), None);
    }
}

/// Marks the secondary OS window that holds the popped-out firm view.
#[derive(Component)]
pub struct FirmPopoutWindow;

/// Marks the UI camera that draws the firm view into the pop-out window.
#[derive(Component)]
pub struct FirmPopoutCamera;

/// Placeholder shown in the main window while the firm view is popped out.
#[derive(Component)]
pub struct FirmDockPlaceholder;

/// Pop-out / dock state transitions, kept pure for tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmWindowPlace {
    Closed,
    Docked,
    PoppedOut,
}

pub fn firm_window_place(open: bool, detached: bool) -> FirmWindowPlace {
    if !open {
        FirmWindowPlace::Closed
    } else if detached {
        FirmWindowPlace::PoppedOut
    } else {
        FirmWindowPlace::Docked
    }
}

/// Closing the pop-out window docks the firm view instead of closing it.
pub fn dock_after_window_close(detached: bool) -> bool {
    let _ = detached;
    false
}

/// # Sync Firm Window
///
/// Moves the whole player firm screen into a second OS window, or docks it
/// back into the main window. Closing that window docks the view.
#[allow(clippy::too_many_arguments)]
pub fn sync_firm_window(
    mut commands: Commands,
    mut state: ResMut<PlayerFirmState>,
    mut close: MessageReader<bevy::window::WindowCloseRequested>,
    windows: Query<Entity, With<FirmPopoutWindow>>,
    cameras: Query<Entity, With<FirmPopoutCamera>>,
    roots: Query<Entity, With<FirmScreenRoot>>,
    placeholders: Query<Entity, With<FirmDockPlaceholder>>,
    mut applied: Local<Option<FirmWindowPlace>>,
) {
    let win = windows.iter().next();
    for ev in close.read() {
        if win == Some(ev.window) {
            state.detached = false;
        }
    }
    if !state.open {
        state.detached = false;
    }
    let place = firm_window_place(state.open, state.detached);
    if *applied == Some(place) && !(place == FirmWindowPlace::PoppedOut && roots.is_empty()) {
        return;
    }
    // The firm root is spawned by sync_player_firm. Wait until it exists
    // before attaching it to the pop-out camera.
    if place == FirmWindowPlace::PoppedOut && roots.is_empty() {
        return;
    }
    *applied = Some(place);
    match place {
        FirmWindowPlace::PoppedOut => {
            let window = if let Some(w) = win {
                w
            } else {
                commands.spawn((
                    FirmPopoutWindow,
                    Window {
                        title: "Player Firm".into(),
                        resolution: (980u32, 760u32).into(),
                        position: bevy::window::WindowPosition::At(bevy::math::IVec2::new(600, 80)),
                        ..default()
                    },
                )).id()
            };
            let camera = if let Some(c) = cameras.iter().next() {
                c
            } else {
                commands.spawn((
                    FirmPopoutCamera,
                    Camera2d,
                    Camera { order: 2, ..default() },
                    bevy::camera::RenderTarget::Window(bevy::window::WindowRef::Entity(window)),
                )).id()
            };
            for root in &roots {
                commands.entity(root).insert(bevy::ui::UiTargetCamera(camera));
                commands.entity(root).insert(Node {
                    position_type: PositionType::Absolute,
                    top: px(0.0),
                    left: px(0.0),
                    right: px(0.0),
                    bottom: px(0.0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(px(12)),
                    row_gap: px(10),
                    ..default()
                });
            }
            if placeholders.is_empty() {
                commands.spawn((
                    FirmDockPlaceholder,
                    GlobalZIndex(24),
                    Node {
                        position_type: PositionType::Absolute,
                        top: px(CONTENT_TOP + 12.0),
                        left: px(16.0),
                        padding: UiRect::all(px(10)),
                        border: UiRect::all(px(1)),
                        column_gap: px(8),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BorderColor::all(hex(INK)),
                    BackgroundColor(hex(CREAM)),
                ))
                .with_children(|p| {
                    p.spawn(label("Player firm is in its own window.", 13.0, INK));
                    btn(p, "Dock", FirmUiAction::TogglePopOut, 64.0, ACTIVE_BG);
                });
            }
        }
        FirmWindowPlace::Docked | FirmWindowPlace::Closed => {
            for w in &windows {
                commands.entity(w).despawn();
            }
            for c in &cameras {
                commands.entity(c).despawn();
            }
            for e in &placeholders {
                commands.entity(e).despawn();
            }
            if place == FirmWindowPlace::Docked {
                for root in &roots {
                    commands.entity(root).remove::<bevy::ui::UiTargetCamera>();
                    commands.entity(root).insert(Node {
                        position_type: PositionType::Absolute,
                        top: px(CONTENT_TOP),
                        left: px(0.0),
                        right: px(FAVORITES_WIDTH),
                        bottom: px(BOTTOM_BAR_HEIGHT),
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(px(12)),
                        row_gap: px(10),
                        border: UiRect::right(px(2)),
                        ..default()
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod firm_window_should {
    use super::*;

    #[test]
    fn pop_out_and_dock_states() {
        assert_eq!(firm_window_place(false, false), FirmWindowPlace::Closed);
        assert_eq!(firm_window_place(false, true), FirmWindowPlace::Closed);
        assert_eq!(firm_window_place(true, false), FirmWindowPlace::Docked);
        assert_eq!(firm_window_place(true, true), FirmWindowPlace::PoppedOut);
        assert!(!dock_after_window_close(true), "closing the pop-out docks the firm view");
        let mut st = PlayerFirmState::default();
        st.open_for(Some(1));
        st.detached = true;
        assert_eq!(firm_window_place(st.open, st.detached), FirmWindowPlace::PoppedOut);
        st.detached = dock_after_window_close(st.detached);
        assert_eq!(firm_window_place(st.open, st.detached), FirmWindowPlace::Docked);
        assert!(st.open, "docking keeps the firm screen open");
    }
}


/// # Type Bank Rate
///
/// Types a daily rate in percent into the focused bank rate box.
/// Enter applies nothing by itself; the Set button applies the text.
pub fn type_bank_rate(
    mut state: ResMut<PlayerFirmState>,
    keys: Res<ButtonInput<KeyCode>>,
    mut typed: MessageReader<bevy::input::keyboard::KeyboardInput>,
) {
    let Some(loan) = state.rate_input_focus else {
        return;
    };
    if !state.open {
        state.rate_input_focus = None;
        return;
    }
    for ev in typed.read() {
        if ev.state != bevy::input::ButtonState::Pressed {
            continue;
        }
        if matches!(ev.key_code, KeyCode::Backspace | KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Escape) {
            continue;
        }
        if let Some(text) = ev.text.as_ref() {
            let buf = if loan { &mut state.loan_rate_input } else { &mut state.deposit_rate_input };
            for ch in text.chars() {
                if (ch.is_ascii_digit() || ch == '.') && buf.len() < 8 {
                    buf.push(ch);
                }
            }
        }
    }
    if keys.just_pressed(KeyCode::Backspace) {
        let buf = if loan { &mut state.loan_rate_input } else { &mut state.deposit_rate_input };
        buf.pop();
    }
    if keys.just_pressed(KeyCode::Escape) {
        state.rate_input_focus = None;
    }
}
