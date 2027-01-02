//! # Finance
//!
//! Finance screen: overview totals, savings banks, and the
//! player's accounts. Opened from the Finance button in the navigation row.
//! Back and Escape return to the view under it.
//!
//! The screen's UI exists only while it is open. Snapshots are built only
//! while it is watched.

use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::finance_data::FinanceScreenSnapshot;
use crate::palette::{hex, CREAM, INK};
use crate::sim_bridge::{SimCommand, SimSnapshot};
use crate::UiAction;

const MUTED: u32 = 0x5E5952;
const ROW_ALT: u32 = 0xEFE8D8;

/// Bank rows kept in the table pool.
pub const BANK_POOL: usize = 32;

const BANK_COLUMNS: [(&str, f32); 10] = [
    ("Bank", 180.0),
    ("Type", 120.0),
    ("Fiduciary", 80.0),
    ("Deposit rate", 100.0),
    ("Loan rate", 90.0),
    ("Reserve ratio", 100.0),
    ("Deposits", 90.0),
    ("Loans", 90.0),
    ("Arrears", 80.0),
    ("Status", 150.0),
];

/// Whether the Finance screen is open.
#[derive(Resource, Default)]
pub struct FinanceState {
    pub open: bool,
}

impl FinanceState {
    /// # Open Screen
    ///
    /// Opens the Finance screen.
    pub fn open_screen(&mut self) {
        self.open = true;
    }

    /// # Close
    ///
    /// Closes the Finance screen.
    pub fn close(&mut self) {
        self.open = false;
    }
}

/// Last drawn Finance screen, so unchanged days are not rewritten.
#[derive(Resource, Default)]
pub struct FinanceMemory {
    watching: bool,
    drawn: Option<(u64, u64, usize)>,
}

/// Marks the Finance screen root.
#[derive(Component)]
pub struct FinanceRoot;

/// Live text on the Finance screen.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinanceText {
    Overview(usize),
    Accounts(usize),
    Services,
    History,
    Controls,
    Cell(usize, usize),
    Empty,
}

/// A pooled bank row.
#[derive(Component, Clone, Copy)]
pub struct FinanceBankSlot(pub usize);

/// # Setup Finance
///
/// Creates the Finance screen resources.
pub fn setup_finance(mut commands: Commands) {
    commands.init_resource::<FinanceState>();
    commands.init_resource::<FinanceMemory>();
}

fn label(text: impl Into<String>, size: f32, color: u32) -> impl Bundle {
    (
        Text::new(text),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(hex(color)),
        bevy::picking::Pickable::IGNORE,
    )
}

fn button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, width: f32) {
    p.spawn((
        Button,
        action,
        Node {
            min_width: px(width),
            height: px(28),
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
    .with_child(label(text, 14.0, INK));
}

/// # Spawn Screen
///
/// Spawns the Finance screen skeleton.
fn spawn_screen(commands: &mut Commands) {
    commands
        .spawn((
            crate::ModeRoot(crate::AppMode::Playing),
            FinanceRoot,
            GlobalZIndex(14),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(crate::FAVORITES_WIDTH),
                top: px(crate::framing::CONTENT_TOP),
                bottom: px(crate::frame::BOTTOM_BAR_HEIGHT),
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                padding: UiRect::axes(px(16), px(10)),
                row_gap: px(6),
                overflow: Overflow::scroll_y(),
                border: UiRect::right(px(2)),
                ..default()
            },
            BackgroundColor(hex(CREAM)),
            BorderColor::all(hex(INK)),
            ScrollPosition::default(),
        ))
        .with_children(|root| {
            root.spawn(Node { align_items: AlignItems::Center, column_gap: px(10), flex_shrink: 0.0, ..default() })
                .with_children(|h| {
                    button(h, "< Back", UiAction::CloseFinance, 80.0);
                    h.spawn(label("Finance", 22.0, INK));
                    h.spawn(label("Savings banking", 13.0, MUTED));
                });
            root.spawn(label("Overview", 16.0, INK));
            for i in 0..12 {
                root.spawn((label("", 13.0, INK), FinanceText::Overview(i)));
            }
            root.spawn((label("", 12.0, MUTED), FinanceText::History));
            root.spawn(label("Savings banks", 16.0, INK));
            root.spawn(Node { align_items: AlignItems::FlexEnd, border: UiRect::bottom(px(1)), flex_shrink: 0.0, ..default() })
                .with_children(|hdr| {
                    for (title, w) in BANK_COLUMNS {
                        hdr.spawn((label(title, 12.0, MUTED), Node { width: px(w), flex_shrink: 0.0, ..default() }));
                    }
                });
            for row in 0..BANK_POOL {
                root.spawn((
                    FinanceBankSlot(row),
                    Node { align_items: AlignItems::Center, flex_shrink: 0.0, ..default() },
                    BackgroundColor(hex(if row % 2 == 0 { CREAM } else { ROW_ALT })),
                ))
                .with_children(|r| {
                    for (col, (_, w)) in BANK_COLUMNS.iter().enumerate() {
                        r.spawn((label("", 12.0, INK), FinanceText::Cell(row, col), Node { width: px(*w), flex_shrink: 0.0, ..default() }));
                    }
                });
            }
            root.spawn((label("", 12.0, MUTED), FinanceText::Empty));
            root.spawn(label("Banking controls", 16.0, INK));
            root.spawn((label("", 13.0, INK), FinanceText::Controls));
            root.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), flex_shrink: 0.0, ..default() })
                .with_children(|row| {
                    button(row, "Automatic / Manual", UiAction::FinanceToggleMode, 160.0);
                    button(row, "Next bank", UiAction::FinanceNextBank, 100.0);
                    button(row, "Deposit pop 1/2", UiAction::FinanceDepositPop, 130.0);
                    button(row, "Deposit firm 1/2", UiAction::FinanceDepositFirm, 140.0);
                    button(row, "Withdraw pop 1/2", UiAction::FinanceWithdrawPop, 140.0);
                    button(row, "Withdraw firm 1/2", UiAction::FinanceWithdrawFirm, 150.0);
                    button(row, "Borrow pop 1/4", UiAction::FinanceBorrowPop, 130.0);
                    button(row, "Repay pop 1/2", UiAction::FinanceRepayPop, 120.0);
                });
            root.spawn(label("My accounts", 16.0, INK));
            for i in 0..6 {
                root.spawn((label("", 13.0, INK), FinanceText::Accounts(i)));
            }
            root.spawn(label("Services", 16.0, INK));
            root.spawn((label("", 13.0, MUTED), FinanceText::Services));
        });
}

fn fmt_coin(v: f64) -> String {
    if v.abs() >= 100.0 { format!("{v:.0}") } else { format!("{v:.2}") }
}

fn fmt_rate(v: f64) -> String {
    format!("{:.3}%/day", v * 100.0)
}

fn fmt_pct(v: f64) -> String {
    format!("{:.1}%", v * 100.0)
}

fn overview_lines(f: &FinanceScreenSnapshot) -> Vec<String> {
    let dep = f.avg_deposit_rate.map(fmt_rate).unwrap_or_else(|| "-".into());
    let loan = f.avg_loan_rate.map(fmt_rate).unwrap_or_else(|| "-".into());
    vec![
        format!("Total coin: {}", fmt_coin(f.total_coin)),
        format!("Cash on hand (total coin less savings deposit claims): {}", fmt_coin(f.cash_on_hand)),
        format!("Savings deposits: {}", fmt_coin(f.savings_deposits)),
        format!("Checking deposits: {} (no checking banks yet)", fmt_coin(f.checking_deposits)),
        format!("Outstanding fiduciary credit created by banks: {}", fmt_coin(f.fiduciary_created)),
        format!("Fiduciary coin created today: {}    destroyed today: {}", fmt_coin(f.fiduciary_created_today), fmt_coin(f.fiduciary_destroyed_today)),
        format!("Total loans: {}", fmt_coin(f.total_loans)),
        format!("Average deposit rate: {dep}    average loan rate: {loan}"),
        format!("Arrears: {} of loan principal", fmt_pct(f.arrears_share)),
        format!("Loan defaults written off (lifetime): {}", fmt_coin(f.loan_defaults)),
        "Bank failures: none recorded".into(),
        "Member-bank internal balances: none (excluded from total currency)".into(),
    ]
}

fn account_lines(f: &FinanceScreenSnapshot) -> Vec<String> {
    let a = &f.accounts;
    let cash = |v: Option<f64>| v.map(fmt_coin).unwrap_or_else(|| "-".into());
    vec![
        format!("Your pop cash: {}", cash(a.pop_cash)),
        format!("Your pop savings deposits: {}    loans: {}", fmt_coin(a.pop_savings), fmt_coin(a.pop_loans)),
        format!("Your firm cash: {}", cash(a.firm_cash)),
        format!("Your firm savings deposits: {}    loans: {}", fmt_coin(a.firm_savings), fmt_coin(a.firm_loans)),
        "Checking accounts, member-bank balances, fund units and broker mandates: none yet".into(),
        "Deposit-claim losses are separate from currency destruction. None yet.".into(),
    ]
}

fn bank_cells(row: &crate::finance_data::FinanceBankRow) -> [String; 10] {
    [
        row.name.clone(),
        row.bank_type.clone(),
        row.fiduciary.clone(),
        fmt_rate(row.deposit_rate),
        fmt_rate(row.loan_rate),
        fmt_pct(row.reserve_ratio),
        fmt_coin(row.deposits),
        fmt_coin(row.loans),
        fmt_pct(row.arrears_share),
        row.status.clone(),
    ]
}

/// Queries and resources [refresh_finance] uses.
#[derive(bevy::ecs::system::SystemParam)]
pub struct FinanceUi<'w, 's> {
    snapshot: Res<'w, SimSnapshot>,
    state: ResMut<'w, FinanceState>,
    stock: Res<'w, crate::stock_market::StockMarketState>,
    foreign: Res<'w, crate::foreign_exchange::ForeignExchangeState>,
    player_firm: Res<'w, crate::player_firm::PlayerFirmState>,
    tech_tree: Res<'w, crate::tech_tree::TechTreeState>,
    actors_screen: Res<'w, crate::actor_summary::ActorSummaryState>,
    mode: Res<'w, State<crate::AppMode>>,
    bridge: ResMut<'w, crate::sim_bridge::ThreadedSim>,
    roots: Query<'w, 's, Entity, With<FinanceRoot>>,
    texts: Query<'w, 's, (&'static FinanceText, &'static mut Text, &'static mut Node)>,
    rows: Query<'w, 's, (&'static FinanceBankSlot, &'static mut Node), Without<FinanceText>>,
    detail_bar: Query<'w, 's, &'static mut Visibility, With<crate::DetailBar>>,
}

/// # Refresh Finance
///
/// Tells the sim thread whether the Finance screen is watching, spawns the
/// screen while it is open and despawns it when it closes, and updates its
/// text in place when the day changes.
pub fn refresh_finance(mut commands: Commands, mut ui: FinanceUi, mut mem: ResMut<FinanceMemory>) {
    let playing = *ui.mode.get() == crate::AppMode::Playing;
    if !playing && ui.state.open {
        ui.state.close();
    }
    // Another full screen opening leaves the Finance screen.
    let other_open = ui.stock.open
        || ui.foreign.open
        || (ui.player_firm.open && !ui.player_firm.detached)
        || ui.tech_tree.open
        || ui.actors_screen.open;
    if other_open && ui.state.open {
        ui.state.close();
    }
    let open = ui.state.open && playing;
    if open {
        for mut vis in ui.detail_bar.iter_mut() {
            if *vis != Visibility::Hidden {
                *vis = Visibility::Hidden;
            }
        }
    }
    if open != mem.watching {
        ui.bridge.send(SimCommand::WatchFinance(open));
        mem.watching = open;
    }
    if !open {
        for root in ui.roots.iter() {
            commands.entity(root).despawn();
        }
        mem.drawn = None;
        return;
    }
    if ui.roots.is_empty() {
        spawn_screen(&mut commands);
        mem.drawn = None;
        return;
    }
    let Some(f) = ui.snapshot.finance.as_ref() else { return };
    let key = (ui.snapshot.day, ui.snapshot.commands_applied, f.banks.len());
    if mem.drawn.as_ref() == Some(&key) {
        return;
    }
    mem.drawn = Some(key);

    let overview = overview_lines(f);
    let accounts = account_lines(f);
    let history = if f.history.is_empty() {
        "History: none yet".to_string()
    } else {
        let first = f.history.first().map(|d| d.day).unwrap_or(f.day);
        format!("History: {} days, from day {} to day {}", f.history.len(), first, f.day)
    };
    for (mark, mut text, mut node) in ui.texts.iter_mut() {
        let value = match *mark {
            FinanceText::Overview(i) => overview.get(i).cloned().unwrap_or_default(),
            FinanceText::Accounts(i) => accounts.get(i).cloned().unwrap_or_default(),
            FinanceText::Services => "Brokers, mutual funds, underwriters and market makers: none yet.".into(),
            FinanceText::History => history.clone(),
            FinanceText::Controls => {
                let mode = if f.manual { "Manual" } else { "Automatic" };
                let bank = f.preferred_bank.map(|id| {
                    f.banks.iter().find(|b| b.firm == id).map(|b| format!("{} ({})", b.name, id)).unwrap_or_else(|| format!("bank {id}"))
                }).unwrap_or_else(|| "none chosen; automatic choice by rate".into());
                format!("Mode: {mode}. Chosen savings bank: {bank}. Deposit and withdraw use half of coin or the deposit. Borrow uses a quarter of lendable cash. Repay uses half of principal.")
            }
            FinanceText::Empty => {
                if f.banks.is_empty() {
                    "No savings banks.".into()
                } else if f.banks.len() > BANK_POOL {
                    format!("Showing {} of {} savings banks.", BANK_POOL, f.banks.len())
                } else {
                    String::new()
                }
            }
            FinanceText::Cell(row, col) => f.banks.get(row).map(|b| bank_cells(b)[col].clone()).unwrap_or_default(),
        };
        if text.0 != value {
            text.0 = value;
        }
        let _ = &mut node;
    }
    for (slot, mut node) in ui.rows.iter_mut() {
        let want = if slot.0 < f.banks.len() { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
}
