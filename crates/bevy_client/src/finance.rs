//! # Finance
//!
//! Finance screen: a sortable, searchable list of savings banks, full-width
//! account charts for the selected bank, overview totals, and the player's
//! accounts. Opened from the Finance button in the navigation row.
//! Back and Escape return to the view under it.
//!
//! The screen's UI exists only while it is open. Snapshots are built only
//! while it is watched.

use std::cmp::Ordering;

use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::finance_bank_data::{BankDaySample, BankStatus};
use crate::finance_data::{FinanceBankRow, FinanceScreenSnapshot};
use crate::good_details::{fmt_axis, nice_bounds, value_y, Canvas};
use crate::palette::{hex, CREAM, INK, OCHRE, SAGE, SLATE, TERRACOTTA};
use crate::sim_bridge::{SimCommand, SimSnapshot};
use crate::UiAction;

const MUTED: u32 = 0x5E5952;
const ROW_ALT: u32 = 0xEFE8D8;
const ACTIVE: u32 = 0xF1DFA8;
const SELECTED: u32 = 0xE3D3A8;

/// Chart image size in pixels.
const CHART_W: usize = 1100;
const CHART_H: usize = 136;
/// Plot margins inside a chart image: left, right, top, bottom.
const M: (f32, f32, f32, f32) = (6.0, 6.0, 8.0, 8.0);

/// Bank list columns: title, relative width, numeric, hover explanation.
pub const BANK_COLUMNS: [(&str, f32, bool, &str); 16] = [
    ("Bank", 168.0, false, "The bank module. Click a row to select it; double-click to open its charts."),
    ("Host firm", 104.0, false, "The firm whose books hold this bank module, with the firm's id."),
    ("Fid.", 44.0, false, "Whether this checking bank has fiduciary money creation enabled (Fid) or off."),
    ("Status", 150.0, false, "Healthy, troubled with every reason, or closed. Closed banks remain listed for 30 days after closure and are then removed."),
    ("Res. act/tgt/flr", 122.0, true, "Actual reserve ratio, target reserve ratio, and effective reserve floor."),
    ("Fiduciary", 68.0, true, "Outstanding fiduciary coin created by this checking bank and not yet retired."),
    ("Dep. rate", 62.0, true, "Interest the bank pays on deposits, per day."),
    ("Loan rate", 62.0, true, "Base interest the bank charges on loans, per day."),
    ("Deposits", 64.0, true, "Coin owed to all depositors of this bank."),
    ("Loans", 62.0, true, "Outstanding loan principal owed to this bank by its borrowers."),
    ("# loans", 48.0, true, "Number of outstanding loans this bank has made."),
    ("Arrears", 58.0, true, "Share of outstanding loan principal behind on payments."),
    ("Cash", 60.0, true, "Coin the host firm holds now."),
    ("Age", 42.0, true, "Days the bank module or host has operated."),
    ("My deposit", 76.0, true, "Deposits of your pop and your firm together at this bank."),
    ("My loan", 64.0, true, "Outstanding loans of your pop and your firm together from this bank."),
];

/// Views of the Finance screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FinanceTab {
    #[default]
    Banks,
    Charts,
    Overview,
}

/// Finance screen state: open, view, search, filter, sorting, and selection.
#[derive(Resource, Default)]
pub struct FinanceState {
    pub open: bool,
    pub tab: FinanceTab,
    pub search: String,
    pub search_focus: bool,
    pub status: Option<BankStatus>,
    /// 0 = all, 1 = savings only, 2 = checking only.
    pub kind_filter: u8,
    pub sort_col: usize,
    pub sort_desc: bool,
    /// Bank selected by clicking a row, kept only by this screen.
    pub selected: Option<usize>,
    /// Whether the selected bank row is a checking bank.
    pub selected_checking: bool,
    /// Last bank-row click: firm and time in seconds, for double-click.
    pub last_row_click: Option<(usize, f64)>,
}

/// Longest gap between two clicks on the same bank row that opens its charts.
pub const BANK_DOUBLE_CLICK_SECS: f64 = 0.4;

impl FinanceState {
    /// # Open Screen
    ///
    /// Opens the Finance screen.
    pub fn open_screen(&mut self) {
        self.open = true;
    }

    /// # Close
    ///
    /// Closes the Finance screen and leaves its search box.
    pub fn close(&mut self) {
        self.open = false;
        self.search_focus = false;
    }

    /// # Toggle Sort
    ///
    /// Header click on [col]: flips direction when already sorted by it,
    /// otherwise sorts text ascending and numbers descending.
    pub fn toggle_sort(&mut self, col: usize) {
        if col >= BANK_COLUMNS.len() {
            return;
        }
        if self.sort_col == col {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort_col = col;
            self.sort_desc = BANK_COLUMNS[col].2;
        }
    }
}

/// Last drawn Finance screen, so unchanged screens are not rewritten.
#[derive(Resource, Default)]
pub struct FinanceMemory {
    watching: bool,
    drawn: Option<DrawnKey>,
    charts: Option<(ChartCacheKey, Vec<RenderedChart>)>,
    market_charts: Option<(ChartCacheKey, Vec<RenderedChart>)>,
}

/// Identifies a cached set of bank chart images.
#[derive(Clone, Debug, PartialEq)]
struct ChartCacheKey {
    bank: usize,
    is_checking: bool,
    day: u64,
    commands: u64,
    samples: usize,
}

/// Everything that changes what the Finance screen draws.
#[derive(Clone, Debug, PartialEq)]
struct DrawnKey {
    day: u64,
    commands: u64,
    banks: usize,
    view: (FinanceTab, String, bool, Option<BankStatus>, u8, usize, bool, Option<(usize, bool)>),
    recent_sort: [(usize, bool); 2],
}

/// Marks the Finance screen root.
#[derive(Component)]
pub struct FinanceRoot;

/// The content under the Finance header, rewritten when the view changes.
#[derive(Component)]
pub struct FinanceContent;

/// A bank list column header that explains itself on hover.
#[derive(Component)]
pub struct FinanceTip(pub usize);

/// The Finance screen's hover explanation box.
#[derive(Component)]
pub struct FinanceTooltip;

/// Text inside [FinanceTooltip].
#[derive(Component)]
pub struct FinanceTooltipText;

/// # Label
///
/// A text label of [size] pixels in [color] that lets clicks pass through.
fn label(text: impl Into<String>, size: f32, color: u32) -> impl Bundle {
    (
        Text::new(text),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(hex(color)),
        bevy::picking::Pickable::IGNORE,
    )
}

/// # Button
///
/// Spawns a clickable button under [p] that carries [action]. [active]
/// highlights it.
fn button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, active: bool) {
    p.spawn((
        Button,
        action,
        Node {
            min_height: px(26),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(8)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(if active { ACTIVE } else { CREAM })),
    ))
    .with_child(label(text, 13.0, INK));
}

/// # Row Node
///
/// Returns a wrapping horizontal row node.
fn toolbar() -> Node {
    Node {
        align_items: AlignItems::Center,
        column_gap: px(6),
        row_gap: px(4),
        flex_wrap: FlexWrap::Wrap,
        flex_shrink: 0.0,
        ..default()
    }
}

/// # Numeric Value
///
/// The numeric sort value of [row] in column [col].
fn numeric(row: &FinanceBankRow, col: usize) -> f64 {
    match col {
        4 => row.reserve_ratio,
        5 => row.fiduciary_outstanding,
        6 => row.deposit_rate,
        7 => row.loan_rate,
        8 => row.deposits,
        9 => row.loans,
        10 => row.loan_count as f64,
        11 => row.arrears_share,
        12 => row.cash,
        13 => row.age as f64,
        14 => row.player_deposits,
        15 => row.player_loans,
        _ => 0.0,
    }
}

/// # Visible Banks
///
/// Filters [rows] by the search text (bank name, host firm, or status) and
/// the status filter, then sorts by the chosen column. Ties keep firm id
/// order. Returns the visible rows.
pub fn visible_banks<'a>(rows: &'a [FinanceBankRow], state: &FinanceState) -> Vec<&'a FinanceBankRow> {
    let query = state.search.trim().to_lowercase();
    let mut out: Vec<&FinanceBankRow> = rows
        .iter()
        .filter(|r| state.status.is_none_or(|s| r.condition == s))
        .filter(|r| match state.kind_filter { 1 => !r.is_checking, 2 => r.is_checking, _ => true })
        .filter(|r| {
            query.is_empty()
                || r.name.to_lowercase().contains(&query)
                || r.host.to_lowercase().contains(&query)
                || r.bank_type.to_lowercase().contains(&query)
                || r.fiduciary.to_lowercase().contains(&query)
                || (query == "fiduciary" && r.fiduciary == "Fid")
                || r.status.to_lowercase().contains(&query)
        })
        .collect();
    out.sort_by(|a, b| {
        let ord = match state.sort_col {
            0 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            1 => a.host.to_lowercase().cmp(&b.host.to_lowercase()),
            2 => a.fiduciary.cmp(&b.fiduciary),
            3 => a.condition.cmp(&b.condition).then_with(|| a.status.cmp(&b.status)),
            c => numeric(a, c).partial_cmp(&numeric(b, c)).unwrap_or(Ordering::Equal),
        };
        let ord = if state.sort_desc { ord.reverse() } else { ord };
        ord.then_with(|| a.firm.cmp(&b.firm))
    });
    out
}

/// # Selected Bank
///
/// The bank selected in [state], else the saved preferred bank when it has
/// outstanding loans, else the live bank with the most outstanding loans,
/// else the preferred bank, else the first live bank, else the first bank.
/// Returns None when there are none.
///
/// The recent loans list covers every bank. Opening the charts on the
/// lowest-id bank, which often has no loans, made the loans chart look
/// empty while that list was full.
pub fn selected_bank<'a>(f: &'a FinanceScreenSnapshot, state: &FinanceState) -> Option<&'a FinanceBankRow> {
    if let Some(row) = state.selected.and_then(|id| f.banks.iter().find(|b| b.firm == id && b.is_checking == state.selected_checking)) {
        return Some(row);
    }
    // Without a selection, default to a bank of the filtered type.
    let matches_kind = |b: &&FinanceBankRow| match state.kind_filter {
        1 => !b.is_checking,
        2 => b.is_checking,
        _ => true,
    };
    let preferred = f.preferred_bank.and_then(|id| f.banks.iter().filter(matches_kind).find(|b| b.firm == id && !b.is_checking))
        .or_else(|| (state.kind_filter == 2).then(|| f.preferred_checking_bank.and_then(|id| f.banks.iter().find(|b| b.firm == id && b.is_checking))).flatten());
    if preferred.is_some_and(|b| b.loan_count > 0) {
        return preferred;
    }
    let lender = f
        .banks
        .iter()
        .filter(matches_kind)
        .filter(|b| b.condition != BankStatus::Closed && b.loan_count > 0)
        .max_by_key(|b| b.loan_count);
    lender
        .or(preferred)
        .or_else(|| f.banks.iter().filter(matches_kind).find(|b| b.condition != BankStatus::Closed))
        .or_else(|| f.banks.iter().find(matches_kind))
        .or_else(|| f.banks.first())
}

/// # Forget Removed Selection
///
/// Clears a selection whose bank is no longer listed in [f]. An open chart
/// view of that bank returns to the bank list.
fn forget_removed_selection(state: &mut FinanceState, f: &FinanceScreenSnapshot) {
    if state.selected.is_some_and(|id| !f.banks.iter().any(|b| b.firm == id && b.is_checking == state.selected_checking)) {
        state.selected = None;
        state.selected_checking = false;
        state.last_row_click = None;
        if state.tab == FinanceTab::Charts {
            state.tab = FinanceTab::Banks;
        }
    }
}

/// # Bank Cells
///
/// Text of each bank list column for [row].
fn bank_cells(row: &FinanceBankRow) -> Vec<String> {
    let reserve = if row.condition == BankStatus::Closed {
        "-".into()
    } else if row.is_checking && row.fiduciary == "Fid" {
        let act = if row.deposits + row.fiduciary_outstanding > 0.0 { fmt_pct(row.reserve_ratio) } else { "-".into() };
        format!("{} / {} / {}", act, fmt_pct(row.target_ratio), fmt_pct(row.required_ratio))
    } else if row.deposits > 0.0 {
        format!("{} / {}", fmt_pct(row.reserve_ratio), fmt_pct(row.required_ratio))
    } else {
        format!("- / {}", fmt_pct(row.required_ratio))
    };
    let status = if row.reasons.is_empty() {
        row.condition.label().to_string()
    } else {
        format!("{}: {}", row.condition.label(), row.reasons.join(", "))
    };
    vec![
        row.name.clone(),
        row.host.clone(),
        row.fiduciary.clone(),
        status,
        reserve,
        if row.is_checking || row.fiduciary_outstanding > 0.0 { fmt_coin(row.fiduciary_outstanding) } else { "-".into() },
        format!("{:.3}%", clean(row.deposit_rate) * 100.0),
        format!("{:.3}%", clean(row.loan_rate) * 100.0),
        fmt_coin(row.deposits),
        fmt_coin(row.loans),
        format!("{}", row.loan_count),
        fmt_pct(row.arrears_share),
        fmt_coin(row.cash),
        format!("{}d", row.age),
        fmt_coin(row.player_deposits),
        fmt_coin(row.player_loans),
    ]
}

/// # Clean
///
/// Returns 0 for a value too small to show, so no negative zero appears.
pub(crate) fn clean(v: f64) -> f64 {
    if v.abs() < 1e-9 { 0.0 } else { v }
}

pub(crate) fn fmt_coin(v: f64) -> String {
    let v = clean(v);
    if v.abs() >= 100.0 { format!("{v:.0}") } else { format!("{v:.2}") }
}

fn fmt_rate(v: f64) -> String {
    format!("{:.3}%/day", v * 100.0)
}

fn fmt_pct(v: f64) -> String {
    format!("{:.1}%", clean(v) * 100.0)
}

fn overview_lines(f: &FinanceScreenSnapshot) -> Vec<String> {
    let dep = f.avg_deposit_rate.map(fmt_rate).unwrap_or_else(|| "-".into());
    let loan = f.avg_loan_rate.map(fmt_rate).unwrap_or_else(|| "-".into());
    vec![
        format!("Total coin: {}", fmt_coin(f.total_coin)),
        format!("Cash on hand (total coin less deposit claims): {}", fmt_coin(f.cash_on_hand)),
        format!("Savings deposits: {}", fmt_coin(f.savings_deposits)),
        format!("Checking deposits: {}", fmt_coin(f.checking_deposits)),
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



/// # Cell Node
///
/// The cell node of column [col], sharing the table width in proportion.
fn cell_node(col: usize) -> Node {
    Node {
        flex_grow: BANK_COLUMNS[col].1,
        flex_shrink: 1.0,
        flex_basis: px(0),
        min_width: px(0),
        justify_content: if BANK_COLUMNS[col].2 { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
        align_items: AlignItems::Center,
        padding: UiRect::horizontal(px(4)),
        overflow: Overflow::clip(),
        ..default()
    }
}

/// # Spawn Bank List
///
/// Spawns the search and status filters and the bank table under [p].
fn spawn_bank_list(p: &mut ChildSpawnerCommands, f: &FinanceScreenSnapshot, state: &FinanceState) {
    let rows = visible_banks(&f.banks, state);
    p.spawn(toolbar()).with_children(|bar| {
        bar.spawn(label("Search:", 12.0, MUTED));
        let search = crate::stock_market::search_text(&state.search, state.search_focus, "click to type a bank or host firm");
        button(bar, &search, UiAction::FinanceSearchFocus, state.search_focus);
        bar.spawn(label("Status:", 12.0, MUTED));
        for (i, status) in [None, Some(BankStatus::Healthy), Some(BankStatus::Troubled), Some(BankStatus::Closing), Some(BankStatus::Closed)].into_iter().enumerate() {
            let count = f.banks.iter().filter(|b| status.is_none_or(|s| b.condition == s)).count();
            let name = status.map(BankStatus::label).unwrap_or("All");
            button(bar, &format!("{name} ({count})"), UiAction::FinanceStatus(i), state.status == status);
        }
        button(bar, "All types", UiAction::FinanceKind(0), state.kind_filter == 0);
        button(bar, "Savings", UiAction::FinanceKind(1), state.kind_filter == 1);
        button(bar, "Checking", UiAction::FinanceKind(2), state.kind_filter == 2);
        button(bar, "Clear", UiAction::FinanceClear, false);
        bar.spawn(label(format!("{} of {} banks", rows.len(), f.banks.len()), 12.0, MUTED));
    });
    p.spawn(label("Click a column header to sort; hover it for an explanation. Click a bank row to select it. Double-click a row to open its charts.", 12.0, MUTED));
    p.spawn(Node { flex_direction: FlexDirection::Column, flex_shrink: 0.0, width: Val::Percent(100.0), ..default() })
        .with_children(|table| {
            table
                .spawn((
                    Node { align_items: AlignItems::Stretch, border: UiRect::bottom(px(1)), flex_shrink: 0.0, width: Val::Percent(100.0), ..default() },
                    BorderColor::all(hex(INK)),
                ))
                .with_children(|hdr| {
                    for (i, (title, _, _, _)) in BANK_COLUMNS.iter().enumerate() {
                        let mut node = cell_node(i);
                        node.min_height = px(34);
                        let mark = if state.sort_col == i { if state.sort_desc { " v" } else { " ^" } } else { "" };
                        hdr.spawn((Button, UiAction::FinanceSort(i), FinanceTip(i), node, BackgroundColor(hex(if state.sort_col == i { ACTIVE } else { CREAM }))))
                            .with_child(label(format!("{title}{mark}"), 11.0, INK));
                    }
                });
            for (i, row) in rows.iter().enumerate() {
                let selected = selected_bank(f, state).is_some_and(|s| s.firm == row.firm && s.is_checking == row.is_checking);
                table
                    .spawn((
                        Button,
                        UiAction::FinanceSelect(row.firm, row.is_checking),
                        Node {
                            align_items: AlignItems::Stretch,
                            padding: UiRect::vertical(px(3)),
                            flex_shrink: 0.0,
                            width: Val::Percent(100.0),
                            ..default()
                        },
                        BackgroundColor(hex(if selected { SELECTED } else if i % 2 == 0 { CREAM } else { ROW_ALT })),
                    ))
                    .with_children(|r| {
                        for (c, value) in bank_cells(row).into_iter().enumerate() {
                            let color = if c == 2 {
                                match row.condition {
                                    BankStatus::Healthy => SAGE,
                                    BankStatus::Troubled => TERRACOTTA,
                                    BankStatus::Closing => TERRACOTTA,
                                    BankStatus::Closed => MUTED,
                                }
                            } else {
                                INK
                            };
                            let wrap = if c == 0 || c == 1 || c == 2 { LineBreak::WordBoundary } else { LineBreak::NoWrap };
                            r.spawn((cell_node(c), bevy::picking::Pickable::IGNORE))
                                .with_child((label(value, 11.0, color), TextLayout::new(Justify::Left, wrap)));
                        }
                    });
            }
            if rows.is_empty() {
                table.spawn(label(if f.banks.is_empty() { "No savings banks." } else { "No banks match the search and status filter." }, 13.0, MUTED));
            }
        });
}


/// # Spawn Recent Loans
///
/// Lists loans originated in the history window, newest first: day,
/// borrower, bank, amount, rate, and term.
fn spawn_recent_loans(p: &mut ChildSpawnerCommands, f: &FinanceScreenSnapshot) {
    p.spawn((label("Recent loans", 16.0, INK), Node { margin: UiRect::top(px(6)), flex_shrink: 0.0, ..default() }));
    p.spawn(label("Loans originated in the kept history, newest first. A loan that has been fully repaid stays listed until its day leaves the window.", 12.0, MUTED));
    if f.recent_loans.is_empty() {
        p.spawn(label("No loans were originated in the kept history.", 13.0, MUTED));
        return;
    }
    let header = ["Day", "Borrower", "Bank", "Amount", "Rate", "Term"];
    p.spawn(Node { width: Val::Percent(100.0), flex_shrink: 0.0, border: UiRect::bottom(px(1)), ..default() })
        .insert(BorderColor::all(hex(INK)))
        .with_children(|row| {
            for (i, title) in header.iter().enumerate() {
                row.spawn(loan_cell(i)).with_child(label(*title, 12.0, INK));
            }
        });
    for (i, loan) in f.recent_loans.iter().take(12).enumerate() {
        let bank = f.banks.iter().find(|b| b.firm == loan.bank).map(|b| b.name.clone()).unwrap_or_else(|| format!("Bank {}", loan.bank));
        let cells = [
            format!("{}", loan.day),
            loan.borrower.clone(),
            bank,
            fmt_coin(loan.amount),
            format!("{:.2}%/day", clean(loan.rate) * 100.0),
            format!("{} days", loan.term_days),
        ];
        p.spawn((
            Node { width: Val::Percent(100.0), flex_shrink: 0.0, padding: UiRect::vertical(px(2)), ..default() },
            BackgroundColor(hex(if i % 2 == 0 { CREAM } else { ROW_ALT })),
        ))
        .with_children(|row| {
            for (c, value) in cells.into_iter().enumerate() {
                row.spawn(loan_cell(c)).with_child(label(value, 12.0, INK));
            }
        });
    }
    if f.recent_loans.len() > 12 {
        p.spawn(label(format!("{} earlier loans in the window are not shown.", f.recent_loans.len() - 12), 12.0, MUTED));
    }
}

/// # Loan Cell
///
/// Column node for the recent loans list.
fn loan_cell(col: usize) -> Node {
    let grow = [40.0, 160.0, 180.0, 70.0, 80.0, 60.0][col];
    Node {
        flex_grow: grow,
        flex_shrink: 1.0,
        flex_basis: px(0),
        min_width: px(0),
        padding: UiRect::horizontal(px(4)),
        justify_content: if col >= 3 { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
        ..default()
    }
}

/// # Spawn Controls
///
/// Spawns the player banking controls for the selected bank under [p].
fn spawn_controls(p: &mut ChildSpawnerCommands, f: &FinanceScreenSnapshot, state: &FinanceState) {
    let selected = selected_bank(f, state);
    let mode = if f.manual { "Manual" } else { "Automatic (avoids troubled banks)" };
    let name = selected.map(|b| b.name.clone()).unwrap_or_else(|| "none".into());
    p.spawn((label("Banking controls", 16.0, INK), Node { margin: UiRect::top(px(6)), flex_shrink: 0.0, ..default() }));
    p.spawn(label(format!("Selected bank: {name}. Mode: {mode}."), 13.0, INK));
    if let Some(b) = selected.filter(|b| b.condition != BankStatus::Closed) {
        p.spawn(label(
            format!(
                "Your deposit here: {}. Your loan here: {}. New loans from this bank start at {} for up to 30 days.",
                fmt_coin(b.player_deposits),
                fmt_coin(b.player_loans),
                fmt_rate(b.loan_rate)
            ),
            12.0,
            MUTED,
        ));
    } else if selected.is_some() {
        p.spawn(label("This bank is closed. Select an open bank to deposit, withdraw, borrow, or repay.", 12.0, MUTED));
    }
    p.spawn(toolbar()).with_children(|row| {
        button(row, "Automatic / Manual", UiAction::FinanceToggleMode, false);
        if selected.is_some_and(|b| b.condition != BankStatus::Closed) {
            button(row, "Deposit pop 1/2", UiAction::FinanceDepositPop, false);
            button(row, "Deposit firm 1/2", UiAction::FinanceDepositFirm, false);
            button(row, "Withdraw pop 1/2", UiAction::FinanceWithdrawPop, false);
            button(row, "Withdraw firm 1/2", UiAction::FinanceWithdrawFirm, false);
            button(row, "Borrow pop 1/4", UiAction::FinanceBorrowPop, false);
            button(row, "Repay pop 1/2", UiAction::FinanceRepayPop, false);
        }
        if state.tab == FinanceTab::Banks && selected.is_some() {
            button(row, "View charts", UiAction::FinanceTab(1), false);
        }
    });
}

/// One line of a chart: legend name, color, value reader, and dashed flag.
type Series = (&'static str, u32, fn(&BankDaySample) -> f64, bool);

/// # Draw Chart
///
/// Draws [lines] of [series] on one chart, with the horizontal axis by day.
/// Returns the chart and its value bounds.
fn draw_chart(series: &[BankDaySample], lines: &[Series]) -> (Canvas, (f64, f64)) {
    let mut c = Canvas::new(CHART_W, CHART_H, CREAM);
    let (l, r, t, b) = M;
    let (w, h) = (CHART_W as f32, CHART_H as f32);
    for k in 0..=4 {
        let y = t + (h - t - b) * k as f32 / 4.0;
        c.line(l, y, w - r, y, if k == 4 { 1.4 } else { 1.0 }, if k == 4 { INK } else { 0xCFC4AC }, 1.0);
    }
    c.line(l, t, l, h - b, 1.4, INK, 1.0);
    if series.is_empty() {
        return (c, (0.0, 1.0));
    }
    let mut hi = 0.0f64;
    let mut lo = 0.0f64;
    for s in series {
        for line in lines {
            let v = (line.2)(s);
            if v.is_finite() {
                hi = hi.max(v);
                lo = lo.min(v);
            }
        }
    }
    let bounds = nice_bounds(lo, hi, true);
    let bounds = (bounds.0.min(0.0), bounds.1.max(0.0));
    let (left, right, top, bottom) = (l + 4.0, w - r - 4.0, t + 4.0, h - b);
    let first = series[0].day;
    let last = series[series.len() - 1].day;
    if bounds.0 < 0.0 && bounds.1 > bounds.0 {
        let zy = value_y(0.0, bounds.0, bounds.1, top, bottom);
        c.line(left, zy, right, zy, 1.2, INK, 1.0);
    }
    for &(_, color, read, dashed) in lines {
        let pts: Vec<(f32, f32)> = series
            .iter()
            .map(|s| {
                let x = if last > first { left + (right - left) * (s.day - first) as f32 / (last - first) as f32 } else { (left + right) / 2.0 };
                let v = read(s);
                let y = if bounds.1 <= bounds.0 { bottom } else { value_y(if v.is_finite() { v } else { 0.0 }, bounds.0, bounds.1, top, bottom) };
                (x, y)
            })
            .collect();
        for i in 0..pts.len().saturating_sub(1) {
            if series[i + 1].day > series[i].day + 1 {
                continue;
            }
            if dashed {
                c.dashed(pts[i].0, pts[i].1, pts[i + 1].0, pts[i + 1].1, 2.0, color, 8.0, 5.0);
            } else {
                c.line(pts[i].0, pts[i].1, pts[i + 1].0, pts[i + 1].1, 2.0, color, 1.0);
            }
        }
        let (x, y) = pts[pts.len() - 1];
        c.dot(x, y, 3.0, color);
    }
    (c, bounds)
}

/// A rendered chart: title, legend lines, whether values are percentages,
/// image, and value bounds.
#[derive(Clone)]
struct RenderedChart {
    title: &'static str,
    lines: Vec<Series>,
    percent: bool,
    image: Handle<Image>,
    bounds: (f64, f64),
}

/// # Render Chart Images
///
/// Draws the selected bank's charts and adds them to [images]. Returns the
/// rendered charts, or an empty list when no bank is selected.
fn render_chart_images(f: &FinanceScreenSnapshot, state: &FinanceState, images: &mut Assets<Image>) -> Vec<RenderedChart> {
    let Some(bank) = selected_bank(f, state) else { return Vec::new() };
    let series = f.bank_history.series_for(bank.firm, bank.is_checking);
    let charts: [(&str, Vec<Series>, bool); 4] = [
        (
            "Cash, deposits, loans, and cash available for lending",
            vec![
                ("Cash", SLATE, |s| s.cash, false),
                ("Deposits", SAGE, |s| s.deposits, false),
                ("Loans", OCHRE, |s| s.loans, false),
                ("Available for lending", TERRACOTTA, |s| s.cash - s.required_reserves, true),
                ("Fiduciary credit", 0x6A4C93, |s| s.fiduciary_outstanding, true),
            ],
            false,
        ),
        ("Arrears", vec![("Loan principal in arrears", TERRACOTTA, |s| s.arrears, false)], false),
        (
            "Rates (per day)",
            vec![("Deposit rate", OCHRE, |s| s.deposit_rate * 100.0, false), ("Loan rate", SLATE, |s| s.loan_rate * 100.0, false)],
            true,
        ),
        (
            "Your balance with this bank",
            vec![("Your deposits", SAGE, |s| s.player_deposits, false), ("Your loans", TERRACOTTA, |s| s.player_loans, true)],
            false,
        ),
    ];
    charts
        .into_iter()
        .map(|(title, lines, percent)| {
            let (canvas, bounds) = draw_chart(&series, &lines);
            RenderedChart { title, lines, percent, image: images.add(canvas.image()), bounds }
        })
        .collect()
}

/// # Cached Chart Images
///
/// Returns the selected bank's chart images, reusing the last set while
/// the bank, day, and applied commands are unchanged.
fn cached_chart_images(
    f: &FinanceScreenSnapshot,
    state: &FinanceState,
    images: &mut Assets<Image>,
    mem: &mut FinanceMemory,
    day: u64,
    commands: u64,
) -> Vec<RenderedChart> {
    let Some(bank) = selected_bank(f, state) else { return Vec::new() };
    let samples = f.bank_history.series_for(bank.firm, bank.is_checking).len();
    let key = ChartCacheKey { bank: bank.firm, is_checking: bank.is_checking, day, commands, samples };
    if let Some((cached, charts)) = mem.charts.as_ref()
        && *cached == key
    {
        return charts.clone();
    }
    let charts = render_chart_images(f, state, images);
    mem.charts = Some((key, charts.clone()));
    charts
}

/// # Spawn Chart View
///
/// Spawns the account charts of the selected bank under [p], two columns
/// of about half the screen width, followed by recent loans and the
/// banking controls.
fn spawn_chart_view(p: &mut ChildSpawnerCommands, f: &FinanceScreenSnapshot, state: &FinanceState, charts: Vec<RenderedChart>, recent: crate::finance_recent::RecentTableState) {
    let Some(bank) = selected_bank(f, state) else {
        p.spawn(label("No savings bank to chart.", 13.0, MUTED));
        return;
    };
    let series = f.bank_history.series_for(bank.firm, bank.is_checking);
    p.spawn(label(format!("{} — account charts", bank.name), 18.0, INK));
    let span = match (series.first(), series.last()) {
        (Some(a), Some(b)) => format!("Days {} to {}, {} recorded days (at most 200 kept).", a.day, b.day, series.len()),
        _ => "No history recorded yet.".into(),
    };
    p.spawn(label(format!("Host firm: {}. {}. {span}", bank.host, bank.status), 12.0, MUTED));
    let note = format!("Outstanding loans at this bank: {} totaling {}.", bank.loan_count, fmt_coin(bank.loans));
    p.spawn(label(note, 12.0, MUTED));
    p.spawn(chart_grid(charts.len()))
        .with_children(|grid| {
    let chart_count = charts.len();
    for (index, RenderedChart { title, lines, percent, image, bounds }) in charts.into_iter().enumerate() {
        let full = chart_count % 2 == 1 && index + 1 == chart_count;
        let p = &mut *grid;
        p.spawn((FinanceChartPanel(index), Node { flex_direction: FlexDirection::Column, flex_shrink: 0.0, border: UiRect::top(px(1)), padding: UiRect::top(px(4)), width: Val::Percent(100.0), min_width: px(0), grid_column: if full { bevy::ui::GridPlacement::span(2) } else { bevy::ui::GridPlacement::auto() }, ..default() }))
            .insert(BorderColor::all(hex(INK)))
            .with_children(|chart| {
                chart.spawn(toolbar()).with_children(|head| {
                    head.spawn(label(title, 14.0, INK));
                    for (name, color, read, dashed) in &lines {
                        let latest = series.last().map(|s| if percent { format!("{:.3}%", clean(read(s))) } else { fmt_coin(read(s)) }).unwrap_or_else(|| "-".into());
                        let style = if *dashed { " (dashed)" } else { "" };
                        head.spawn(label(format!("{name}{style}: {latest}"), 12.0, *color));
                    }
                });
                chart.spawn(Node { column_gap: px(4), flex_shrink: 0.0, width: Val::Percent(100.0), ..default() }).with_children(|row| {
                    row.spawn((FinanceChartPart::Axis, Node { width: px(58), height: px(CHART_H as f32), position_type: PositionType::Relative, flex_shrink: 0.0, ..default() }))
                        .with_children(|axis| {
                            for k in 0..5 {
                                let v = bounds.1 - (bounds.1 - bounds.0) * k as f64 / 4.0;
                                let text = if percent { format!("{:.2}%", v) } else if v == 0.0 { "0".into() } else { fmt_axis(v) };
                                axis.spawn((FinanceChartPart::Tick(k), label(text, 10.0, INK), Node { position_type: PositionType::Absolute, right: px(2), top: px(tick_top(CHART_H as f32, k)), ..default() }));
                            }
                        });
                    row.spawn(Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, min_width: px(0), ..default() }).with_children(|col| {
                        col.spawn((
                            FinanceChartPart::Image(index),
                            ImageNode { image_mode: bevy::ui::widget::NodeImageMode::Stretch, ..ImageNode::new(image) },
                            Node { width: Val::Percent(100.0), height: px(CHART_H as f32), min_width: px(0), min_height: px(0), flex_shrink: 0.0, border: UiRect::all(px(1)), ..default() },
                            BorderColor::all(hex(INK)),
                        ));
                        if let (Some(a), Some(b)) = (series.first(), series.last()) {
                            col.spawn(Node { justify_content: JustifyContent::SpaceBetween, width: Val::Percent(100.0), ..default() }).with_children(|axis| {
                                axis.spawn(label(format!("Day {}", a.day), 10.0, INK));
                                if b.day > a.day + 1 {
                                    axis.spawn(label(format!("Day {}", (a.day + b.day) / 2), 10.0, INK));
                                }
                                if b.day > a.day {
                                    axis.spawn(label(format!("Day {}", b.day), 10.0, INK));
                                }
                            });
                        }
                    });
                });
            });
    }
        });
    let empty = crate::finance_bank_data::RecentBankAccounts::default();
    let accounts = if bank.is_checking { &f.recent_checking_accounts } else { &f.recent_accounts };
    crate::finance_recent::spawn_tables(p, &bank.name, accounts.get(&bank.firm).unwrap_or(&empty), &recent, 0);
    spawn_controls(p, f, state);
}


/// # Render Market Charts
///
/// Draws market-wide charts from the bounded bank history.
fn render_market_charts(f: &FinanceScreenSnapshot, images: &mut Assets<Image>) -> Vec<RenderedChart> {
    let series = f.bank_history.market_series();
    let charts: [(&str, Vec<Series>, bool); 5] = [
        (
            "Cash, deposits, loans, and cash available for lending",
            vec![
                ("Cash", SLATE, |s| s.cash, false),
                ("Deposits", SAGE, |s| s.deposits, false),
                ("Loans", OCHRE, |s| s.loans, false),
                ("Available for lending", TERRACOTTA, |s| s.cash - s.required_reserves, true),
                ("Fiduciary credit", 0x6A4C93, |s| s.fiduciary_outstanding, true),
            ],
            false,
        ),
        ("Total arrears", vec![("Loan principal in arrears", TERRACOTTA, |s| s.arrears, false)], false),
        ("Outstanding loan count", vec![("Loans", SLATE, |s| s.loan_count as f64, false)], false),
        (
            "Banks by status",
            vec![
                ("Healthy", SAGE, |s| s.healthy_banks as f64, false),
                ("Troubled", OCHRE, |s| s.troubled_banks as f64, true),
                ("Closed", TERRACOTTA, |s| s.closed_banks as f64, false),
            ],
            false,
        ),
        (
            "Average rates (per day)",
            vec![("Deposit rate", OCHRE, |s| s.deposit_rate * 100.0, false), ("Loan rate", SLATE, |s| s.loan_rate * 100.0, false)],
            true,
        ),
    ];
    charts
        .into_iter()
        .map(|(title, lines, percent)| {
            let (canvas, bounds) = draw_chart(&series, &lines);
            RenderedChart { title, lines, percent, image: images.add(canvas.image()), bounds }
        })
        .collect()
}

/// # Cached Market Charts
///
/// Reuses the last market-wide chart images while the day and applied
/// commands are unchanged.
fn cached_market_charts(
    f: &FinanceScreenSnapshot,
    images: &mut Assets<Image>,
    mem: &mut FinanceMemory,
    day: u64,
    commands: u64,
) -> Vec<RenderedChart> {
    let samples = f.bank_history.market_series().len();
    let key = ChartCacheKey { bank: usize::MAX, is_checking: false, day, commands, samples };
    if let Some((cached, charts)) = mem.market_charts.as_ref()
        && *cached == key
    {
        return charts.clone();
    }
    let charts = render_market_charts(f, images);
    mem.market_charts = Some((key, charts.clone()));
    charts
}

fn spawn_market_charts(p: &mut ChildSpawnerCommands, f: &FinanceScreenSnapshot, charts: Vec<RenderedChart>) {
    let series = f.bank_history.market_series();
    p.spawn(label("Market-wide charts", 16.0, INK));
    p.spawn(label("Totals across every bank, over the kept history of at most 200 days.", 12.0, MUTED));
    p.spawn(chart_grid(charts.len()))
        .with_children(|grid| {
            let chart_count = charts.len();
            for (index, RenderedChart { title, lines, percent, image, bounds }) in charts.into_iter().enumerate() {
                let full = chart_count % 2 == 1 && index + 1 == chart_count;
                let p = &mut *grid;
                p.spawn((FinanceChartPanel(index), Node { flex_direction: FlexDirection::Column, flex_shrink: 0.0, border: UiRect::top(px(1)), padding: UiRect::top(px(4)), width: Val::Percent(100.0), min_width: px(0), grid_column: if full { bevy::ui::GridPlacement::span(2) } else { bevy::ui::GridPlacement::auto() }, ..default() }))
                    .insert(BorderColor::all(hex(INK)))
                    .with_children(|chart| {
                        chart.spawn(toolbar()).with_children(|head| {
                            head.spawn(label(title, 14.0, INK));
                            for (name, color, read, dashed) in &lines {
                                let latest = series.last().map(|s| if percent { format!("{:.3}%", clean(read(s))) } else { fmt_coin(read(s)) }).unwrap_or_else(|| "-".into());
                                let style = if *dashed { " (dashed)" } else { "" };
                                head.spawn(label(format!("{name}{style}: {latest}"), 12.0, *color));
                            }
                        });
                        chart.spawn(Node { column_gap: px(4), flex_shrink: 0.0, width: Val::Percent(100.0), ..default() }).with_children(|row| {
                            row.spawn((FinanceChartPart::Axis, Node { width: px(58), height: px(CHART_H as f32), position_type: PositionType::Relative, flex_shrink: 0.0, ..default() }))
                                .with_children(|axis| {
                                    for k in 0..5 {
                                        let v = bounds.1 - (bounds.1 - bounds.0) * k as f64 / 4.0;
                                        let text = if percent { format!("{:.2}%", v) } else if v == 0.0 { "0".into() } else { fmt_axis(v) };
                                        axis.spawn((FinanceChartPart::Tick(k), label(text, 10.0, INK), Node { position_type: PositionType::Absolute, right: px(2), top: px(tick_top(CHART_H as f32, k)), ..default() }));
                                    }
                                });
                            row.spawn(Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, min_width: px(0), ..default() }).with_children(|col| {
                                col.spawn((
                                    FinanceChartPart::Image(index),
                                    ImageNode { image_mode: bevy::ui::widget::NodeImageMode::Stretch, ..ImageNode::new(image) },
                                    Node { width: Val::Percent(100.0), height: px(CHART_H as f32), min_width: px(0), min_height: px(0), flex_shrink: 0.0, border: UiRect::all(px(1)), ..default() },
                                    BorderColor::all(hex(INK)),
                                ));
                                if let (Some(a), Some(b)) = (series.first(), series.last()) {
                                    col.spawn(Node { justify_content: JustifyContent::SpaceBetween, width: Val::Percent(100.0), ..default() }).with_children(|axis| {
                                        axis.spawn(label(format!("Day {}", a.day), 10.0, INK));
                                        if b.day > a.day + 1 {
                                            axis.spawn(label(format!("Day {}", (a.day + b.day) / 2), 10.0, INK));
                                        }
                                        if b.day > a.day {
                                            axis.spawn(label(format!("Day {}", b.day), 10.0, INK));
                                        }
                                    });
                                }
                            });
                        });
                    });
            }
        });
}

/// # Spawn Overview
///
/// Spawns the economy-wide overview, the player's accounts, and services under [p].
fn spawn_overview(p: &mut ChildSpawnerCommands, f: &FinanceScreenSnapshot, charts: Vec<RenderedChart>) {
    spawn_market_charts(p, f, charts);
    p.spawn(label("Overview", 16.0, INK));
    for line in overview_lines(f) {
        p.spawn(label(line, 13.0, INK));
    }
    let history = if f.history.is_empty() {
        "History: none yet".to_string()
    } else {
        let first = f.history.first().map(|d| d.day).unwrap_or(f.day);
        format!("History: {} days, from day {} to day {}", f.history.len(), first, f.day)
    };
    p.spawn(label(history, 12.0, MUTED));
    p.spawn(label("My accounts", 16.0, INK));
    for line in account_lines(f) {
        p.spawn(label(line, 13.0, INK));
    }
    p.spawn(label("Services", 16.0, INK));
    p.spawn(label("Brokers, mutual funds, underwriters and market makers: none yet.", 13.0, MUTED));
}

/// # Setup Finance
///
/// Creates the Finance screen resources.
pub fn setup_finance(mut commands: Commands) {
    commands.init_resource::<FinanceState>();
    commands.init_resource::<FinanceMemory>();
    commands.init_resource::<crate::finance_recent::RecentTableState>();
    commands.init_resource::<crate::finance_recent::FirmTableWheel>();
}

/// # Spawn Screen
///
/// Spawns the Finance screen skeleton, scrolling in [FinanceRoot].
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
                    button(h, "< Back", UiAction::CloseFinance, false);
                    h.spawn(label("Finance", 22.0, INK));
                    button(h, "Banks", UiAction::FinanceTab(0), false);
                    button(h, "Bank charts", UiAction::FinanceTab(1), false);
                    button(h, "Overview & accounts", UiAction::FinanceTab(2), false);
                });
            root.spawn((
                FinanceContent,
                Node { flex_direction: FlexDirection::Column, flex_shrink: 0.0, row_gap: px(5), width: Val::Percent(100.0), ..default() },
            ));
        });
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
    content: Query<'w, 's, Entity, With<FinanceContent>>,
    detail_bar: Query<'w, 's, &'static mut Visibility, With<crate::DetailBar>>,
    images: ResMut<'w, Assets<Image>>,
    tabs: Query<'w, 's, (&'static UiAction, &'static mut BackgroundColor)>,
    recent: Res<'w, crate::finance_recent::RecentTableState>,
}

/// # Refresh Finance
///
/// Tells the sim thread whether the Finance screen is watching, spawns the
/// screen while it is open and despawns it when it closes, and redraws its
/// content when the day, a command, or the view changes.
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
    if ui.state.selected.is_some_and(|id| !f.banks.iter().any(|b| b.firm == id && b.is_checking == ui.state.selected_checking)) {
        forget_removed_selection(&mut ui.state, f);
        mem.charts = None;
    }
    let s = &*ui.state;
    let key = DrawnKey {
        day: ui.snapshot.day,
        commands: ui.snapshot.commands_applied,
        banks: f.banks.len(),
        view: (s.tab, s.search.clone(), s.search_focus, s.status, s.kind_filter, s.sort_col, s.sort_desc, s.selected.map(|id| (id, s.selected_checking))),
        recent_sort: ui.recent.sort,
    };
    if mem.drawn.as_ref() == Some(&key) {
        return;
    }
    mem.drawn = Some(key);
    for (action, mut bg) in ui.tabs.iter_mut() {
        if let UiAction::FinanceTab(i) = action {
            let active = matches!((i, ui.state.tab), (0, FinanceTab::Banks) | (1, FinanceTab::Charts) | (2, FinanceTab::Overview));
            let want = hex(if active { ACTIVE } else { CREAM });
            if bg.0 != want {
                bg.0 = want;
            }
        }
    }
    let content = f.clone();
    for entity in ui.content.iter() {
        commands.entity(entity).despawn_related::<Children>();
    }
    match ui.state.tab {
        FinanceTab::Charts => {
            // Chart images must be created here; the deferred closure gets the handles.
            let charts = cached_chart_images(f, &ui.state, &mut ui.images, &mut mem, ui.snapshot.day, ui.snapshot.commands_applied);
            let view = view_copy(&ui.state);
            for entity in ui.content.iter() {
                let f2 = content.clone();
                let v2 = view_copy(&view);
                let c2 = charts.clone();
                let recent = ui.recent.clone();
                commands.entity(entity).with_children(move |p| {
                    spawn_chart_view(p, &f2, &v2, c2, recent);
                });
            }
        }
        FinanceTab::Overview => {
            let charts = cached_market_charts(f, &mut ui.images, &mut mem, ui.snapshot.day, ui.snapshot.commands_applied);
            let view = view_copy(&ui.state);
            for entity in ui.content.iter() {
                let f2 = content.clone();
                let c2 = charts.clone();
                commands.entity(entity).with_children(move |p| {
                    spawn_overview(p, &f2, c2);
                });
            }
            let _ = view;
        }
        FinanceTab::Banks => {
            let view = view_copy(&ui.state);
            for entity in ui.content.iter() {
                let f2 = content.clone();
                let v2 = view_copy(&view);
                commands.entity(entity).with_children(move |p| {
                    if v2.tab == FinanceTab::Banks {
                        spawn_bank_list(p, &f2, &v2);
                        spawn_recent_loans(p, &f2);
                        spawn_controls(p, &f2, &v2);
                    } else {
                        spawn_overview(p, &f2, Vec::new());
                    }
                });
            }
        }
    }
}

/// # View Copy
///
/// Copies the Finance screen's view settings for a deferred draw command.
fn view_copy(s: &FinanceState) -> FinanceState {
    FinanceState {
        open: s.open,
        tab: s.tab,
        search: s.search.clone(),
        search_focus: s.search_focus,
        status: s.status,
        kind_filter: s.kind_filter,
        sort_col: s.sort_col,
        sort_desc: s.sort_desc,
        selected: s.selected,
        selected_checking: s.selected_checking,
        last_row_click: s.last_row_click,
    }
}

/// # Scroll Finance
///
/// Scrolls the Finance screen under the pointer with the mouse wheel, and
/// resets the scroll to the top when [state] changes to another view.
pub fn scroll_finance(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    state: Res<FinanceState>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut scrolls: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform, &mut ScrollPosition), (With<FinanceRoot>, Without<crate::finance_recent::RecentScroll>)>,
    mut last_tab: Local<Option<FinanceTab>>,
    mut tables: Query<(&crate::finance_recent::RecentScroll, &ComputedNode, &bevy::ui::UiGlobalTransform, &mut ScrollPosition)>,
    mut recent: ResMut<crate::finance_recent::RecentTableState>,
) {
    let mut dy = 0.0;
    for w in wheel.read() {
        dy += match w.unit {
            bevy::input::mouse::MouseScrollUnit::Line => w.y * 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => w.y,
        };
    }
    if !state.open {
        *last_tab = None;
        return;
    }
    let changed = last_tab.is_some_and(|t| t != state.tab);
    *last_tab = Some(state.tab);
    if changed {
        for (_, _, mut scroll) in scrolls.iter_mut() {
            scroll.0.y = 0.0;
        }
        return;
    }
    if dy == 0.0 {
        return;
    }
    let cursor = windows.single().ok().and_then(|w| w.cursor_position());
    for (node, tf, mut scroll) in scrolls.iter_mut() {
        let scale = if node.inverse_scale_factor > 0.0 { 1.0 / node.inverse_scale_factor } else { 1.0 };
        if cursor.is_some_and(|c| node.contains_point(*tf, c * scale)) {
            if cursor.is_some_and(|c| crate::finance_recent::scroll_table(0, c, dy, &mut tables, &mut recent)) {
                continue;
            }
            let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor).max(0.0);
            scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
        }
    }
}

/// Grid holding the charts of the current Finance view.
#[derive(Component)]
pub(crate) struct FinanceChartGrid(usize);

/// Panel containing one Finance chart, by its position in the grid.
#[derive(Component)]
pub(crate) struct FinanceChartPanel(usize);

/// Part of a Finance chart that follows the panel's height.
#[derive(Component, Clone, Copy)]
pub(crate) enum FinanceChartPart {
    Axis,
    Tick(usize),
    Image(usize),
}

/// # Chart Grid
///
/// Returns a two-column grid bundle for [count] charts that fills the
/// width of the Finance screen.
fn chart_grid(count: usize) -> impl Bundle {
    (
        FinanceChartGrid(count),
        Node {
            display: Display::Grid,
            grid_template_columns: vec![bevy::ui::RepeatedGridTrack::flex(2, 1.0)],
            column_gap: px(10),
            row_gap: px(6),
            width: Val::Percent(100.0),
            flex_shrink: 0.0,
            ..default()
        },
    )
}

/// # Tick Top
///
/// Position of vertical-axis label [k] on a chart image [height] pixels
/// tall, following the stretched image's gridlines.
fn tick_top(height: f32, k: usize) -> f32 {
    let inner = (height - 2.0).max(0.0);
    let fraction = (M.2 + (CHART_H as f32 - M.2 - M.3) * k as f32 / 4.0) / CHART_H as f32;
    1.0 + inner * fraction - 7.0
}

/// # Plot Height
///
/// Equal plot height that fits every row of charts into [available]
/// logical pixels after the row [overheads] and gaps. Small windows keep
/// a minimum readable height and scroll. The result stays within the
/// chart texture limits.
fn plot_height(available: f32, overheads: &[f32]) -> Option<f32> {
    if overheads.is_empty() || !available.is_finite() {
        return None;
    }
    let rows = overheads.len() as f32;
    let h = (available - overheads.iter().sum::<f32>() - 6.0 * (rows - 1.0)) / rows;
    if !h.is_finite() {
        return None;
    }
    Some(h.floor().clamp(120.0, crate::good_details::MAX_CHART_SIDE as f32))
}

/// # Resize Charts
///
/// Sizes the Finance chart plots so the chart grid fills the visible
/// Finance panel below its headings, and moves the axis labels with them.
pub(crate) fn resize_finance_charts(
    roots: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform, &ScrollPosition), With<FinanceRoot>>,
    grids: Query<(&FinanceChartGrid, &ComputedNode, &bevy::ui::UiGlobalTransform)>,
    panels: Query<(&FinanceChartPanel, &ComputedNode)>,
    mut parts: Query<(&FinanceChartPart, &ComputedNode, &mut Node)>,
    added: Query<(), Added<FinanceChartPart>>,
    mut last: Local<std::collections::HashMap<usize, f32>>,
) {
    let Ok((root, root_tf, scroll)) = roots.single() else { return };
    let Ok((grid, grid_node, grid_tf)) = grids.single() else { return };

    let mut measured = None;
    if !root.is_empty() && !grid_node.is_empty() {
        measured = measured_plot_height(root, root_tf, scroll, grid, grid_node, grid_tf, &panels, &parts);
    }
    if let Some(h) = measured {
        last.insert(grid.0, h);
    }
    // A redrawn screen starts at the previous height until its layout is measured.
    let height = match measured {
        Some(h) => h,
        None if !added.is_empty() => match last.get(&grid.0) {
            Some(h) => *h,
            None => return,
        },
        None => return,
    };
    for (part, _, mut node) in parts.iter_mut() {
        match *part {
            FinanceChartPart::Axis | FinanceChartPart::Image(_) => {
                let want = px(height);
                if node.height != want {
                    node.height = want;
                }
            }
            FinanceChartPart::Tick(k) => {
                let want = px(tick_top(height, k));
                if node.top != want {
                    node.top = want;
                }
            }
        }
    }
}

/// # Measured Plot Height
///
/// Returns the plot height that fits the laid-out chart grid into the
/// Finance root, or None before the first layout.
fn measured_plot_height(
    root: &ComputedNode,
    root_tf: &bevy::ui::UiGlobalTransform,
    scroll: &ScrollPosition,
    grid: &FinanceChartGrid,
    grid_node: &ComputedNode,
    grid_tf: &bevy::ui::UiGlobalTransform,
    panels: &Query<(&FinanceChartPanel, &ComputedNode)>,
    parts: &Query<(&FinanceChartPart, &ComputedNode, &mut Node)>,
) -> Option<f32> {
    let scale = root.inverse_scale_factor;
    let root_top = root_tf.affine().translation.y - root.size().y / 2.0;
    let grid_top = grid_tf.affine().translation.y - grid_node.size().y / 2.0;
    let offset = (grid_top - root_top) * scale + scroll.0.y;
    // Keep the root's bottom padding below the last row.
    let available = root.size().y * scale - offset - 10.0;

    let mut images: std::collections::HashMap<usize, f32> = std::collections::HashMap::new();
    for (part, computed, _) in parts.iter() {
        if let FinanceChartPart::Image(i) = part {
            images.insert(*i, computed.size().y * scale);
        }
    }
    let rows = grid.0.div_ceil(2);
    let mut overheads = vec![0.0f32; rows];
    for (panel, computed) in panels.iter() {
        let image = *images.get(&panel.0)?;
        if computed.is_empty() || image <= 0.0 {
            return None;
        }
        let row = panel.0 / 2;
        if let Some(o) = overheads.get_mut(row) {
            *o = o.max((computed.size().y * scale - image).max(0.0));
        }
    }
    plot_height(available, &overheads)
}

/// # Type Finance Search
///
/// Types into the Finance bank search box while it has focus. Backspace
/// deletes a character; Enter leaves the box. Escape is handled with the
/// other shortcuts.
pub fn type_finance_search(
    mut state: ResMut<FinanceState>,
    keys: Res<ButtonInput<KeyCode>>,
    mut typed: MessageReader<bevy::input::keyboard::KeyboardInput>,
) {
    if !state.open || !state.search_focus {
        typed.clear();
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
            for ch in text.chars() {
                if !ch.is_control() && state.search.len() < 40 {
                    state.search.push(ch);
                }
            }
        }
    }
    if keys.just_pressed(KeyCode::Backspace) {
        state.search.pop();
    }
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        state.search_focus = false;
    }
}

/// # Finance Tooltip
///
/// Shows the hover explanation of the bank list column header under the
/// pointer while the Finance screen is open.
pub fn finance_tooltip(
    mut commands: Commands,
    state: Res<FinanceState>,
    mode: Res<State<crate::AppMode>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    targets: Query<(&FinanceTip, &ComputedNode, &bevy::ui::UiGlobalTransform, Option<&bevy::ui::CalculatedClip>)>,
    mut tips: Query<(Entity, &mut Node, &ComputedNode, &Children), With<FinanceTooltip>>,
    mut texts: Query<&mut Text, (With<FinanceTooltipText>, Without<FinanceTooltip>)>,
) {
    if !state.open || *mode.get() != crate::AppMode::Playing {
        for (e, _, _, _) in tips.iter() {
            commands.entity(e).despawn();
        }
        return;
    }
    let window = windows.single().ok();
    let cursor = window.and_then(|w| w.cursor_position());
    let mut found = None;
    if let (Some(w), Some(c)) = (window, cursor) {
        for (tip, node, tf, clip) in targets.iter() {
            let scale = if node.inverse_scale_factor > 0.0 { 1.0 / node.inverse_scale_factor } else { w.scale_factor() };
            let point = c * scale;
            if node.size.x > 0.0 && node.contains_point(*tf, point) && clip.is_none_or(|cl| cl.contains_point(point)) {
                found = Some(tip.0);
                break;
            }
        }
    }
    let Ok((_, mut node, computed, children)) = tips.single_mut() else {
        commands
            .spawn((
                FinanceTooltip,
                crate::ModeRoot(crate::AppMode::Playing),
                GlobalZIndex(70),
                bevy::picking::Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    width: px(340),
                    padding: UiRect::all(px(8)),
                    border: UiRect::all(px(1)),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(hex(CREAM)),
                BorderColor::all(hex(INK)),
            ))
            .with_child((label("", 13.0, INK), FinanceTooltipText));
        return;
    };
    let (Some(tip), Some(c), Some(w)) = (found, cursor, window) else {
        if node.display != Display::None {
            node.display = Display::None;
        }
        return;
    };
    let text = BANK_COLUMNS.get(tip).map(|c| c.3).unwrap_or("");
    for child in children.iter() {
        if let Ok(mut t) = texts.get_mut(child) {
            if t.0 != text {
                t.0 = text.to_string();
            }
        }
    }
    let size = computed.size * computed.inverse_scale_factor;
    let width = if size.x > 0.0 { size.x } else { 340.0 };
    let height = if size.y > 0.0 { size.y } else { 100.0 };
    let mut x = c.x + 14.0;
    let mut y = c.y + 18.0;
    if x + width > w.width() - 8.0 {
        x = c.x - width - 14.0;
    }
    if y + height > w.height() - 8.0 {
        y = c.y - height - 14.0;
    }
    let left = px(x.max(8.0));
    let top = px(y.max(8.0));
    if node.left != left {
        node.left = left;
    }
    if node.top != top {
        node.top = top;
    }
    if node.display != Display::Flex {
        node.display = Display::Flex;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// # Row
    ///
    /// A bank list row for tests.
    fn row(firm: usize, name: &str, host: &str, cash: f64, condition: BankStatus) -> FinanceBankRow {
        FinanceBankRow { firm, name: name.into(), host: host.into(), cash, condition, ..Default::default() }
    }

    /// # Bank List Filters Searches And Sorts
    ///
    /// Checks numeric sorting in both directions, case-insensitive search,
    /// and status filters of the bank list.
    #[test]
    fn bank_list_filters_searches_and_sorts() {
        let rows = vec![
            row(1, "bank (#1)", "bank (#1)", 10.0, BankStatus::Healthy),
            row(2, "Bakery Savings Bank", "Bakery (#2)", 30.0, BankStatus::Troubled),
            row(3, "Mill Savings Bank", "Mill (#3)", 20.0, BankStatus::Closed),
        ];
        let mut state = FinanceState::default();
        state.toggle_sort(12);
        let ids: Vec<usize> = visible_banks(&rows, &state).iter().map(|r| r.firm).collect();
        assert_eq!(ids, [2, 3, 1]);
        state.toggle_sort(12);
        let ids: Vec<usize> = visible_banks(&rows, &state).iter().map(|r| r.firm).collect();
        assert_eq!(ids, [1, 3, 2]);
        state.search = "BAKERY".into();
        let ids: Vec<usize> = visible_banks(&rows, &state).iter().map(|r| r.firm).collect();
        assert_eq!(ids, [2]);
        state.status = Some(BankStatus::Healthy);
        assert!(visible_banks(&rows, &state).is_empty());
        state.search.clear();
        state.status = Some(BankStatus::Closed);
        let ids: Vec<usize> = visible_banks(&rows, &state).iter().map(|r| r.firm).collect();
        assert_eq!(ids, [3]);
    }

    /// # Chart Bounds Include Every Line
    ///
    /// Checks that a chart starts at zero and includes the highest value of
    /// every line.
    #[test]
    fn chart_bounds_include_every_line() {
        let series = vec![
            BankDaySample { day: 1, cash: 10.0, required_reserves: 5.0, ..Default::default() },
            BankDaySample { day: 2, cash: 20.0, required_reserves: 40.0, ..Default::default() },
        ];
        let lines: Vec<Series> = vec![("Cash", SLATE, |s| s.cash, false), ("Required", TERRACOTTA, |s| s.required_reserves, true)];
        let (_, bounds) = draw_chart(&series, &lines);
        assert_eq!(bounds.0, 0.0);
        assert!(bounds.1 >= 40.0);
    }

    /// # Bank List Type Filter And Type Sort
    ///
    /// Checks filtering between savings and checking banks and sorting by type.
    #[test]
    fn bank_list_type_filter_and_type_sort() {
        let mut s_row = row(1, "Alpha Savings Bank", "Alpha (#1)", 25.0, BankStatus::Healthy);
        s_row.bank_type = "Savings".into();
        s_row.is_checking = false;
        let mut c_row = row(2, "Beta Checking Bank", "Beta (#2)", 40.0, BankStatus::Healthy);
        c_row.bank_type = "Checking".into();
        c_row.is_checking = true;
        let rows = vec![s_row, c_row];
        let mut state = FinanceState::default();
        assert_eq!(visible_banks(&rows, &state).len(), 2);
        state.kind_filter = 2;
        let ids: Vec<usize> = visible_banks(&rows, &state).iter().map(|r| r.firm).collect();
        assert_eq!(ids, [2]);
        state.kind_filter = 1;
        let ids: Vec<usize> = visible_banks(&rows, &state).iter().map(|r| r.firm).collect();
        assert_eq!(ids, [1]);
        state.kind_filter = 0;
        state.search = "checking".into();
        let ids: Vec<usize> = visible_banks(&rows, &state).iter().map(|r| r.firm).collect();
        assert_eq!(ids, [2]);
    }

    /// # Plot Height Fills Available Space
    ///
    /// Checks that chart plots grow with the available panel height, keep
    /// a readable minimum, and stay within the texture limit.
    #[test]
    fn plot_height_fills_available_space() {
        assert_eq!(plot_height(706.0, &[50.0, 50.0]), Some(300.0));
        assert_eq!(plot_height(906.0, &[50.0, 50.0]), Some(400.0));
        assert_eq!(plot_height(100.0, &[50.0, 50.0]), Some(120.0));
        assert_eq!(plot_height(100_000.0, &[50.0]), Some(crate::good_details::MAX_CHART_SIDE as f32));
        assert_eq!(plot_height(500.0, &[]), None);
        assert_eq!(plot_height(f32::NAN, &[50.0]), None);
    }

}

#[cfg(test)]
mod closed_bank_tests {
    use super::*;
    use crate::finance_data::FinanceHistory;
    use simpler_economy::game::actor::Actor;
    use simpler_economy::game::econ_module::{Bank, EconomicModule, ProductionLine, CLOSED_BANK_GRACE_DAYS};
    use simpler_economy::game::firm::Firm;

    /// # Closed Fiduciary Banks Stay Visible In Finance
    ///
    /// Hosted, dropped and liquidated closed checking banks remain listed as
    /// Closed with their outstanding fiduciary credit after the grace period.
    /// Once that credit is zero, an expired hosted record leaves the list.
    #[test]
    fn closed_checking_banks_with_fiduciary_credit_remain_visible_after_grace() {
        use simpler_economy::game::econ_module::{CheckingBank, EconomicModule, ProductionLine};
        use simpler_economy::game::firm::Firm;
        use crate::finance_data::FinanceHistory;
        for mode in 0..3 {
            let mut state = crate::scenario::load_example(0).expect("load example");
            let coin = state.market.principal().expect("coin");
            state.actors.firms.clear();
            state.market.player_banking.preferred_bank = None;
            let mut f = Firm::new(9001, "Test 9001".into());
            f.receive_good(coin, 10.0);
            let mut b = CheckingBank::new();
            assert!(b.set_fiduciary_enabled(true));
            // An already closed record that still carries fiduciary credit.
            b.fiduciary_outstanding = 40.0;
            b.closed_on = Some(state.turn);
            b.enabled = false;
            b.drop_requested = mode == 1;
            f.econ_modules.push(EconomicModule::CheckingBank(b));
            if mode < 2 {
                f.add_production_line(ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
            }
            state.actors.firms.insert(9001, f);
            let mut history = FinanceHistory::default();
            history.record(&state);

            state.turn += 1;
            simpler_economy::game::econ_module::run_bank_closure(
                &state.market, state.turn, &state.factuals, &mut state.actors.pops,
                &mut state.actors.firms, &mut state.actors.institutions, &mut state.actors.nations,
            );
            if mode == 2 {
                let liquidated = state.actors.firms.remove(&9001).expect("dedicated bank");
                state.market.keep_liquidated_checking_bank(&liquidated, state.turn);
            }
            history.record(&state);

            state.turn += simpler_economy::game::econ_module::CLOSED_BANK_GRACE_DAYS + 5;
            simpler_economy::game::econ_module::run_bank_closure(
                &state.market, state.turn, &state.factuals, &mut state.actors.pops,
                &mut state.actors.firms, &mut state.actors.institutions, &mut state.actors.nations,
            );
            history.record(&state);
            let screen = history.screen(&state);
            let rows: Vec<_> = screen.banks.iter().filter(|b| b.firm == 9001 && b.is_checking).collect();
            assert_eq!(rows.len(), 1, "mode {mode}");
            assert_eq!(rows[0].condition, BankStatus::Closed, "mode {mode}");
            assert!(rows[0].status.starts_with("Closed"), "mode {mode}: {}", rows[0].status);
            assert!((rows[0].fiduciary_outstanding - 40.0).abs() < 1e-9, "mode {mode}");
            assert!((screen.fiduciary_created - 40.0).abs() < 1e-9, "mode {mode}");

            if mode < 2 {
                state.actors.firms.get_mut(&9001).unwrap().checking_bank_mut().unwrap().fiduciary_outstanding = 0.0;
                let screen = history.screen(&state);
                assert!(!screen.banks.iter().any(|b| b.firm == 9001 && b.is_checking), "expired row hidden at zero, mode {mode}");
            }
        }
    }

    /// # Closed Banks Expire From Finance
    ///
    /// Hosted, dropped and liquidated banks remain visible as empty closed
    /// rows for 30 days. Market charts stop adding them after closure while
    /// keeping earlier days, and a removed selected bank closes its chart view.
    #[test]
    fn closed_banks_expire_after_thirty_days_and_clear_chart_selection() {
        for mode in 0..3 {
            let mut state = crate::scenario::load_example(0).expect("load example");
            let coin = state.market.principal().expect("coin");
            let depositor = *state.actors.pops.keys().next().expect("pop");
            state.actors.firms.clear();
            state.market.player_banking.preferred_bank = None;
            for (id, cash) in [(9001usize, 100.0), (9002, 30.0)] {
                let mut f = Firm::new(id, format!("Test {id}"));
                f.receive_good(coin, cash);
                f.econ_modules.push(EconomicModule::Bank(Bank::new()));
                if mode < 2 {
                    f.add_production_line(ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
                }
                state.actors.firms.insert(id, f);
            }
            let start = state.turn;
            let mut history = FinanceHistory::default();
            history.record(&state);
            assert_eq!(history.screen(&state).bank_history.market_series().last().unwrap().cash, 130.0);

            state.turn = start + 1;
            let closed = state.turn;
            {
                let b = state.actors.firms.get_mut(&9001).unwrap().bank_mut().unwrap();
                b.deposits.insert(Actor::Pop(depositor), 10.0);
                b.closing = true;
                b.enabled = false;
                b.drop_requested = mode == 1;
            }
            simpler_economy::game::econ_module::run_bank_closure(
                &state.market, state.turn, &state.factuals, &mut state.actors.pops,
                &mut state.actors.firms, &mut state.actors.institutions, &mut state.actors.nations,
            );
            // Simulate removal of a dedicated firm by liquidation.
            if mode == 2 {
                assert!(state.actors.firms[&9001].is_dead());
                state.actors.firms.remove(&9001);
            }
            let same_day = history.screen(&state);
            let same = same_day.banks.iter().find(|b| b.firm == 9001);
            if mode < 2 {
                assert_eq!(same.expect("same-day closed row").condition, BankStatus::Closed);
                assert_eq!(same.unwrap().cash, 0.0);
            }

            history.record(&state);
            let screen = history.screen(&state);
            let row = screen.banks.iter().find(|b| b.firm == 9001).expect("closed bank listed");
            assert_eq!(row.condition, BankStatus::Closed);
            assert_eq!((row.cash, row.deposits, row.loans, row.loan_count), (0.0, 0.0, 0.0, 0));
            let market = screen.bank_history.market_series();
            assert_eq!(market[0].cash, 130.0, "earlier market history is kept");
            assert_eq!(market.last().unwrap().cash, 30.0, "closed bank no longer counts");

            let mut ui = FinanceState::default();
            ui.selected = Some(9001);
            ui.tab = FinanceTab::Charts;
            forget_removed_selection(&mut ui, &screen);
            assert_eq!(ui.selected, Some(9001), "closed bank can still be viewed during grace");

            state.turn = closed + CLOSED_BANK_GRACE_DAYS - 1;
            history.record(&state);
            assert!(history.screen(&state).banks.iter().any(|b| b.firm == 9001));

            // Removing the list entry does not depend on a new daily capture.
            state.turn = closed + CLOSED_BANK_GRACE_DAYS;
            if mode == 0 {
                simpler_economy::game::econ_module::run_bank_closure(
                    &state.market, state.turn, &state.factuals, &mut state.actors.pops,
                    &mut state.actors.firms, &mut state.actors.institutions, &mut state.actors.nations,
                );
                assert!(state.actors.firms[&9001].bank().is_none());
            }
            history.record(&state);
            let screen = history.screen(&state);
            assert!(!screen.banks.iter().any(|b| b.firm == 9001));
            assert!(!screen.recent_accounts.contains_key(&9001));
            assert!(screen.banks.iter().any(|b| b.firm == 9002));
            let market = screen.bank_history.market_series();
            assert_eq!(market[0].cash, 130.0);
            assert_eq!(market.last().unwrap().cash, 30.0);
            assert_eq!(market.last().unwrap().closed_banks, 0);

            forget_removed_selection(&mut ui, &screen);
            assert_eq!(ui.selected, None);
            assert_eq!(ui.tab, FinanceTab::Banks);

            // Even a stale selection renders without panicking, with or without other banks.
            let mut stale = FinanceState::default();
            stale.selected = Some(9001);
            stale.tab = FinanceTab::Charts;
            let mut images = Assets::<Image>::default();
            assert_eq!(selected_bank(&screen, &stale).unwrap().firm, 9002);
            let _ = render_chart_images(&screen, &stale, &mut images);
            state.actors.firms.clear();
            state.turn += 1;
            history.record(&state);
            state.turn += CLOSED_BANK_GRACE_DAYS;
            history.record(&state);
            let empty = history.screen(&state);
            assert!(empty.banks.is_empty());
            assert!(render_chart_images(&empty, &stale, &mut images).is_empty());
            forget_removed_selection(&mut stale, &empty);
            assert_eq!(stale.selected, None);
            assert_eq!(stale.tab, FinanceTab::Banks);
        }
    }
}

#[cfg(test)]
mod closed_checking_bank_tests {
    use super::*;
    use crate::finance_data::FinanceHistory;
    use simpler_economy::game::actor::Actor;
    use simpler_economy::game::econ_module::{Bank, CheckingBank, EconomicModule, Loan, ProductionLine, CLOSED_BANK_GRACE_DAYS};
    use simpler_economy::game::firm::Firm;

    /// # Closed Banks Expire From Finance
    ///
    /// Hosted, dropped and liquidated banks remain visible as empty closed
    /// rows for 30 days. Market charts stop adding them after closure while
    /// keeping earlier days, and a removed selected bank closes its chart view.
    #[test]
    fn closed_checking_banks_expire_after_thirty_days_and_clear_chart_selection() {
        for mode in 0..3 {
            let mut state = crate::scenario::load_example(0).expect("load example");
            let coin = state.market.principal().expect("coin");
            let depositor = *state.actors.pops.keys().next().expect("pop");
            state.actors.firms.clear();
            state.market.player_banking.preferred_bank = None;
            for (id, cash) in [(9001usize, 100.0), (9002, 30.0)] {
                let mut f = Firm::new(id, format!("Test {id}"));
                f.receive_good(coin, cash);
                f.econ_modules.push(EconomicModule::CheckingBank(CheckingBank::new()));
                if mode < 2 {
                    f.add_production_line(ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
                }
                state.actors.firms.insert(id, f);
            }
            let start = state.turn;
            let mut history = FinanceHistory::default();
            history.record(&state);
            assert_eq!(history.screen(&state).bank_history.market_series().last().unwrap().cash, 130.0);

            state.turn = start + 1;
            let closed = state.turn;
            {
                let b = state.actors.firms.get_mut(&9001).unwrap().checking_bank_mut().unwrap();
                b.deposits.insert(Actor::Pop(depositor), 10.0);
                b.closing = true;
                b.enabled = false;
                b.drop_requested = mode == 1;
            }
            simpler_economy::game::econ_module::run_bank_closure(
                &state.market, state.turn, &state.factuals, &mut state.actors.pops,
                &mut state.actors.firms, &mut state.actors.institutions, &mut state.actors.nations,
            );
            // Simulate removal of a dedicated firm by liquidation.
            if mode == 2 {
                assert!(state.actors.firms[&9001].is_dead());
                state.actors.firms.remove(&9001);
            }
            let same_day = history.screen(&state);
            let same = same_day.banks.iter().find(|b| b.firm == 9001);
            if mode < 2 {
                assert_eq!(same.expect("same-day closed row").condition, BankStatus::Closed);
                assert_eq!(same.unwrap().cash, 0.0);
            }

            history.record(&state);
            let screen = history.screen(&state);
            let row = screen.banks.iter().find(|b| b.firm == 9001).expect("closed bank listed");
            assert_eq!(row.condition, BankStatus::Closed);
            assert_eq!((row.cash, row.deposits, row.loans, row.loan_count), (0.0, 0.0, 0.0, 0));
            let market = screen.bank_history.market_series();
            assert_eq!(market[0].cash, 130.0, "earlier market history is kept");
            assert_eq!(market.last().unwrap().cash, 30.0, "closed bank no longer counts");

            let mut ui = FinanceState::default();
            ui.selected = Some(9001);
            ui.selected_checking = true;
            ui.tab = FinanceTab::Charts;
            forget_removed_selection(&mut ui, &screen);
            assert_eq!(ui.selected, Some(9001), "closed bank can still be viewed during grace");

            state.turn = closed + CLOSED_BANK_GRACE_DAYS - 1;
            history.record(&state);
            assert!(history.screen(&state).banks.iter().any(|b| b.firm == 9001));

            // Removing the list entry does not depend on a new daily capture.
            state.turn = closed + CLOSED_BANK_GRACE_DAYS;
            if mode == 0 {
                simpler_economy::game::econ_module::run_bank_closure(
                    &state.market, state.turn, &state.factuals, &mut state.actors.pops,
                    &mut state.actors.firms, &mut state.actors.institutions, &mut state.actors.nations,
                );
                assert!(state.actors.firms[&9001].checking_bank().is_none());
            }
            history.record(&state);
            let screen = history.screen(&state);
            assert!(!screen.banks.iter().any(|b| b.firm == 9001));
            assert!(!screen.recent_checking_accounts.contains_key(&9001));
            assert!(screen.banks.iter().any(|b| b.firm == 9002));
            let market = screen.bank_history.market_series();
            assert_eq!(market[0].cash, 130.0);
            assert_eq!(market.last().unwrap().cash, 30.0);
            assert_eq!(market.last().unwrap().closed_banks, 0);

            forget_removed_selection(&mut ui, &screen);
            assert_eq!(ui.selected, None);
            assert_eq!(ui.tab, FinanceTab::Banks);

            // Even a stale selection renders without panicking, with or without other banks.
            let mut stale = FinanceState::default();
            stale.selected = Some(9001);
            stale.selected_checking = true;
            stale.tab = FinanceTab::Charts;
            let mut images = Assets::<Image>::default();
            assert_eq!(selected_bank(&screen, &stale).unwrap().firm, 9002);
            let _ = render_chart_images(&screen, &stale, &mut images);
            state.actors.firms.clear();
            state.turn += 1;
            history.record(&state);
            state.turn += CLOSED_BANK_GRACE_DAYS;
            history.record(&state);
            let empty = history.screen(&state);
            assert!(empty.banks.is_empty());
            assert!(render_chart_images(&empty, &stale, &mut images).is_empty());
            forget_removed_selection(&mut stale, &empty);
            assert_eq!(stale.selected, None);
            assert_eq!(stale.tab, FinanceTab::Banks);
        }
    }

    /// # Checking View Shows Its Own Recent Accounts
    ///
    /// A firm with both bank kinds shows only the checking bank's recent
    /// loans and deposits when that checking bank is selected.
    #[test]
    fn checking_view_uses_separate_recent_accounts() {
        let mut state = crate::scenario::load_example(0).expect("load example");
        let coin = state.market.principal().expect("coin");
        let depositor = *state.actors.pops.keys().next().expect("pop");
        state.actors.firms.clear();
        let mut f = Firm::new(9100, "Dual".into());
        f.receive_good(coin, 300.0);
        let mut savings = Bank::new();
        savings.deposits.insert(Actor::Pop(depositor), 70.0);
        f.econ_modules.push(EconomicModule::Bank(savings));
        f.econ_modules.push(EconomicModule::CheckingBank(CheckingBank::new()));
        f.add_production_line(ProductionLine { process: 4, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        state.actors.firms.insert(9100, f);
        let mut history = FinanceHistory::default();
        history.record(&state);

        state.turn += 1;
        {
            let cb = state.actors.firms.get_mut(&9100).unwrap().checking_bank_mut().unwrap();
            cb.deposits.insert(Actor::Pop(depositor), 20.0);
            cb.loans.push(Loan::new(Actor::Pop(depositor), 12.0, 0.001, 30));
            let mut old = Loan::new(Actor::Pop(depositor), 9.0, 0.001, 90);
            old.age = crate::finance_bank_data::RECENT_DAYS as u32;
            cb.loans.push(old);
        }
        history.record(&state);
        let screen = history.screen(&state);
        let mut ui = FinanceState::default();
        ui.kind_filter = 2;
        ui.selected = Some(9100);
        ui.selected_checking = true;
        ui.tab = FinanceTab::Charts;
        let selected = selected_bank(&screen, &ui).unwrap();
        assert!(selected.is_checking);
        let visible = visible_banks(&screen.banks, &ui);
        assert_eq!(visible.len(), 1);
        assert!(visible[0].is_checking);
        let recent = &screen.recent_checking_accounts[&9100];
        assert_eq!(recent.loans.len(), 1);
        assert_eq!(recent.loans[0].amount, 12.0);
        assert_eq!(recent.deposits.len(), 1);
        assert_eq!(recent.deposits[0].amount, 20.0);
        assert_eq!(screen.recent_accounts[&9100].deposits[0].amount, 70.0);
        assert!(screen.bank_history.series_for(9100, true).iter().all(|d| d.is_checking));
        let mut images = Assets::<Image>::default();
        assert!(!render_chart_images(&screen, &ui, &mut images).is_empty());

        // Dropping the checking bank leaves a closed checking row beside the savings bank.
        state.turn += 1;
        {
            let f = state.actors.firms.get_mut(&9100).unwrap();
            f.econ_modules.retain(|m| !matches!(m, EconomicModule::CheckingBank(_)));
        }
        history.record(&state);
        let screen = history.screen(&state);
        let closed = screen.banks.iter().find(|b| b.firm == 9100 && b.is_checking).expect("closed checking row");
        assert_eq!(closed.condition, BankStatus::Closed);
        assert_eq!(closed.cash, 0.0);
        assert_eq!(closed.bank_type, simpler_economy::game::econ_module::EconomicModuleKind::CheckingBank.name());

        state.turn += CLOSED_BANK_GRACE_DAYS;
        history.record(&state);
        let screen = history.screen(&state);
        assert!(!screen.banks.iter().any(|b| b.firm == 9100 && b.is_checking));
        assert!(screen.banks.iter().any(|b| b.firm == 9100 && !b.is_checking));
        forget_removed_selection(&mut ui, &screen);
        assert_eq!(ui.selected, None);
        assert_eq!(ui.tab, FinanceTab::Banks);
    }
}
