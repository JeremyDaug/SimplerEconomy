//! # Foreign Exchange
//!
//! Data screen for trade across the border: a sortable table of every
//! externally traded good (global and local price, the gap, imports,
//! exports, and the price band's import cost and export return), a side
//! panel with the border totals, and, for a selected good, charts of its
//! global and local price and its trade flows.
//!
//! The screen opens from the Global Harbor on the Home Hex (click it once
//! to select it, again to open it) or from the Foreign Exchange button in
//! the navigation row. Back and Escape return to the view under it.
//!
//! The screen's UI exists only while it is open. Its skeleton is built
//! once on opening; new days, sorting, and selection rewrite text and
//! redraw the chart images in place.

use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::foreign_data::{ForeignDaySample, ForeignGoodRow, ForeignGoodSample, ForeignScreenSnapshot};
use crate::good_details::{nice_bounds, slot_center, value_y, Canvas};
use crate::palette::{hex, CREAM, INK, OCHRE, PAPER_SHADE, SAGE, SLATE, TERRACOTTA};
use crate::sim_bridge::{SimCommand, SimSnapshot};
use crate::UiAction;

const MUTED: u32 = 0x5E5952;
const ROW_ALT: u32 = 0xEFE8D8;
const ACTIVE: u32 = 0xF1DFA8;
const SELECTED: u32 = 0xE3D3A8;

/// Rows kept in the table pool.
pub const ROW_POOL: usize = 64;
/// Chart image size in pixels.
pub const CHART_W: usize = 400;
pub const CHART_H: usize = 132;
/// Plot margins inside a chart image: left, right, top, bottom.
const M: (f32, f32, f32, f32) = (6.0, 6.0, 8.0, 8.0);
/// Longest gap between two clicks on the same row that counts as a double-click.
pub const DOUBLE_CLICK_SECS: f64 = 0.4;

/// # Foreign Sort Column
///
/// A column of the Foreign Exchange table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ForeignSortCol {
    #[default]
    Name,
    Global,
    Local,
    Gap,
    Imports,
    Exports,
    /// Imports plus exports across the border.
    Volume,
    ImportCost,
    ExportReturn,
}

/// Column titles, sort keys, widths, and alignment.
const COLUMNS: [(&str, ForeignSortCol, f32, bool); 9] = [
    ("Good", ForeignSortCol::Name, 132.0, false),
    ("Global", ForeignSortCol::Global, 70.0, true),
    ("Local", ForeignSortCol::Local, 68.0, true),
    ("Gap", ForeignSortCol::Gap, 66.0, true),
    ("Imports", ForeignSortCol::Imports, 76.0, true),
    ("Exports", ForeignSortCol::Exports, 76.0, true),
    ("Volume", ForeignSortCol::Volume, 74.0, true),
    ("Import cost", ForeignSortCol::ImportCost, 88.0, true),
    ("Export return", ForeignSortCol::ExportReturn, 92.0, true),
];

/// # Foreign Exchange State
///
/// Whether the Foreign Exchange screen is open, and its table and
/// selection state.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct ForeignExchangeState {
    pub open: bool,
    /// Good selected in the table, if any.
    pub selected: Option<usize>,
    pub sort_col: ForeignSortCol,
    pub sort_asc: bool,
    /// False = 10-day averages; true = today's values.
    pub use_daily: bool,
    /// Last row click: good and time, for double-click detection.
    last_click: Option<(usize, f64)>,
    /// Search text and filters of the table.
    pub filter: crate::stock_data::ForeignFilter,
    volume_step: usize,
}

impl Default for ForeignExchangeState {
    fn default() -> Self {
        Self { open: false, selected: None, sort_col: ForeignSortCol::Name, sort_asc: true, use_daily: false, last_click: None, filter: Default::default(), volume_step: 0 }
    }
}

impl ForeignExchangeState {
    /// # Open
    ///
    /// Opens the screen with no selection.
    pub fn open_screen(&mut self) {
        self.open = true;
        self.selected = None;
        self.last_click = None;
    }

    /// # Close
    ///
    /// Closes the screen.
    pub fn close(&mut self) {
        self.open = false;
        self.last_click = None;
    }

    /// # Toggle Sort
    ///
    /// Header click on [col]: flips direction when already sorted by it,
    /// otherwise sorts by name ascending or by a number descending.
    pub fn toggle_sort(&mut self, col: ForeignSortCol) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = col;
            self.sort_asc = col == ForeignSortCol::Name;
        }
    }

    /// # Click Row
    ///
    /// Selects [good]. Returns true when this click is a double-click on
    /// the same row, which opens its Expanded Good Details.
    pub fn click_row(&mut self, good: usize, now: f64) -> bool {
        let double = self.last_click.is_some_and(|(g, t)| g == good && now - t <= DOUBLE_CLICK_SECS);
        self.selected = Some(good);
        self.last_click = if double { None } else { Some((good, now)) };
        double
    }
}

/// Minimum border volume steps the Foreign Exchange filter cycles through.
pub const FOREIGN_VOLUME_STEPS: [f64; 4] = [0.0, 1.0, 10.0, 50.0];

impl ForeignExchangeState {
    /// # Cycle Volume
    ///
    /// Steps the minimum border volume filter through
    /// [FOREIGN_VOLUME_STEPS].
    pub fn cycle_volume(&mut self) {
        self.volume_step = (self.volume_step + 1) % FOREIGN_VOLUME_STEPS.len();
        self.filter.min_volume = FOREIGN_VOLUME_STEPS[self.volume_step];
    }

    /// # Clear Filters
    ///
    /// Clears the search text and every filter.
    pub fn clear_filters(&mut self) {
        self.filter = Default::default();
        self.volume_step = 0;
    }
}

/// # Sample Of
///
/// The values a row shows: today's or the rolling averages.
pub fn sample_of(row: &ForeignGoodRow, daily: bool) -> &ForeignGoodSample {
    if daily { &row.today } else { &row.avg }
}

/// # Sorted Rows
///
/// [rows] sorted by the state's column and direction, ties by name.
pub fn sorted_rows<'a>(rows: &'a [ForeignGoodRow], state: &ForeignExchangeState) -> Vec<&'a ForeignGoodRow> {
    let value = |r: &ForeignGoodRow| -> f64 {
        let s = sample_of(r, state.use_daily);
        match state.sort_col {
            ForeignSortCol::Name => 0.0,
            ForeignSortCol::Global => s.global_price,
            ForeignSortCol::Local => s.local_price,
            ForeignSortCol::Gap => s.gap(),
            ForeignSortCol::Imports => s.import_units,
            ForeignSortCol::Exports => s.export_units,
            ForeignSortCol::Volume => s.import_units + s.export_units,
            ForeignSortCol::ImportCost => s.import_cost,
            ForeignSortCol::ExportReturn => s.export_net,
        }
    };
    let name = |r: &ForeignGoodRow| r.name.to_lowercase();
    let mut out: Vec<&ForeignGoodRow> = rows
        .iter()
        .filter(|r| crate::stock_data::matches_foreign_filter(r, &state.filter, state.use_daily))
        .collect();
    out.sort_by(|a, b| {
        let ord = if state.sort_col == ForeignSortCol::Name { name(a).cmp(&name(b)) } else { value(a).total_cmp(&value(b)) };
        let directed = if state.sort_asc { ord } else { ord.reverse() };
        directed.then_with(|| name(a).cmp(&name(b))).then_with(|| a.good.cmp(&b.good))
    });
    out
}

/// # Side Values
///
/// The border totals the side panel shows: today's or the averages.
pub fn side_values(f: &ForeignScreenSnapshot, daily: bool) -> &ForeignDaySample {
    if daily { &f.today } else { &f.avg }
}

/// # Format Price
///
/// A price with four significant digits under 1, two decimals otherwise.
pub fn fmt_price(v: f64) -> String {
    if !v.is_finite() {
        "-".into()
    } else if v != 0.0 && v.abs() < 1.0 {
        format!("{v:.4}")
    } else {
        format!("{v:.2}")
    }
}

/// # Format Units
///
/// Units, whole when large.
pub fn fmt_units(v: f64) -> String {
    if v.abs() >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") }
}

/// Marks the Foreign Exchange screen root.
#[derive(Component)]
pub struct ForeignRoot;
/// Marks the table's scrolling area.
#[derive(Component)]
pub struct ForeignScroll;
/// Marks the side panel's scrolling area.
#[derive(Component)]
pub struct ForeignSideScroll;

/// Live text on the screen, updated in place.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignText {
    Mode,
    Search,
    Filter(usize),
    Header(usize),
    Cell(usize, usize),
    Empty,
    SideTitle,
    Side(usize),
    PriceTitle,
    FlowTitle,
    PriceY(usize),
    FlowY(usize),
    PriceX(usize),
    FlowX(usize),
    ChartEmpty,
}

/// A pooled table row.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForeignRow(pub usize);

/// Chart images kept across openings.
#[derive(Resource, Clone)]
pub struct ForeignCharts {
    pub price: Handle<Image>,
    pub flow: Handle<Image>,
}

/// Remembers what the screen shows, so unchanged frames do no work.
#[derive(Resource, Default)]
pub struct ForeignMemory {
    watching: bool,
    drawn: Option<DrawnKey>,
}

#[derive(Clone, Debug, PartialEq)]
struct DrawnKey {
    day: u64,
    selected: Option<usize>,
    daily: bool,
    sort: (ForeignSortCol, bool),
    filter: crate::stock_data::ForeignFilter,
    focus: crate::stock_market::SearchTarget,
    rows: usize,
    commands: u64,
}

/// # Setup Foreign Exchange
///
/// Creates the chart images once. The screen itself is spawned only while
/// it is open.
pub fn setup_foreign_exchange(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let price = images.add(Canvas::new(CHART_W, CHART_H, CREAM).image());
    let flow = images.add(Canvas::new(CHART_W, CHART_H, CREAM).image());
    commands.insert_resource(ForeignCharts { price, flow });
    commands.init_resource::<ForeignExchangeState>();
    commands.init_resource::<ForeignMemory>();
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

fn filter_button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, width: f32, mark: ForeignText) {
    p.spawn((
        Button,
        action,
        Node {
            min_width: px(width),
            height: px(26),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(6)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(CREAM)),
    ))
    .with_child((label(text, 12.0, INK), mark));
}

fn legend(p: &mut ChildSpawnerCommands, color: u32, text: &str) {
    p.spawn(Node { align_items: AlignItems::Center, column_gap: px(4), ..default() }).with_children(|r| {
        r.spawn((Node { width: px(12), height: px(4), ..default() }, BackgroundColor(hex(color)), bevy::picking::Pickable::IGNORE));
        r.spawn(label(text, 12.0, MUTED));
    });
}

/// Side panel lines, in order.
const SIDE_LINES: [&str; 15] = [
    "Import value",
    "Export value",
    "Net (exports - imports)",
    "Import tariffs",
    "Export tariffs",
    "Import subsidies",
    "Export subsidies",
    "Coin in over the border",
    "Coin out over the border",
    "Local merchant units",
    "Foreign trader units",
    "Foreign share",
    "Port handling units",
    "Port handling paid",
    "Crew wages",
];

/// # Side Line Values
///
/// The side panel's values for [d], formatted, in side line order.
pub fn side_line_values(d: &ForeignDaySample) -> Vec<String> {
    let traded = d.local_units + d.foreign_units;
    let share = if traded > 0.0 { format!("{:.1}%", d.foreign_units / traded * 100.0) } else { "-".into() };
    vec![
        fmt_price(d.import_value),
        fmt_price(d.export_value),
        fmt_price(d.net_value()),
        fmt_price(d.import_tariffs),
        fmt_price(d.export_tariffs),
        fmt_price(d.import_subventions),
        fmt_price(d.export_subventions),
        fmt_price(d.border_in),
        fmt_price(d.border_out),
        fmt_units(d.local_units),
        fmt_units(d.foreign_units),
        share,
        fmt_units(d.handling_units),
        fmt_price(d.handling_paid),
        fmt_price(d.crew_wages),
    ]
}

/// # Spawn Screen
///
/// Spawns the Foreign Exchange screen skeleton.
fn spawn_screen(commands: &mut Commands, charts: &ForeignCharts) {
    commands
        .spawn((
            crate::ModeRoot(crate::AppMode::Playing),
            ForeignRoot,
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
                row_gap: px(8),
                border: UiRect::right(px(2)),
                ..default()
            },
            BackgroundColor(hex(CREAM)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|root| {
            // Header.
            root.spawn(Node { align_items: AlignItems::Center, column_gap: px(10), flex_shrink: 0.0, ..default() })
                .with_children(|h| {
                    button(h, "< Back", UiAction::CloseForeign, 80.0);
                    h.spawn(label("Foreign Exchange", 22.0, INK));
                    h.spawn(Node { flex_grow: 1.0, ..default() });
                    h.spawn((
                        Button,
                        UiAction::ForeignToggleMode,
                        Node {
                            min_width: px(130),
                            height: px(28),
                            border: UiRect::all(px(1)),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            padding: UiRect::horizontal(px(8)),
                            ..default()
                        },
                        BorderColor::all(hex(INK)),
                        BackgroundColor(hex(CREAM)),
                    ))
                    .with_child((label("Mode: Avg (10d)", 13.0, INK), ForeignText::Mode));
                });
            // Body: table and side panel.
            root.spawn(Node { flex_grow: 1.0, min_height: px(0), column_gap: px(14), ..default() }).with_children(|body| {
                body.spawn(Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, min_width: px(0), ..default() })
                    .with_children(|left| {
                        left.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), margin: UiRect::bottom(px(4)), flex_shrink: 0.0, ..default() })
                            .with_children(|f| {
                                f.spawn(label("Search:", 12.0, MUTED));
                                filter_button(f, "click to type a good name", UiAction::ForeignSearchFocus, 200.0, ForeignText::Search);
                                filter_button(f, "Imported", UiAction::ForeignToggleImported, 100.0, ForeignText::Filter(0));
                                filter_button(f, "Exported", UiAction::ForeignToggleExported, 100.0, ForeignText::Filter(1));
                                filter_button(f, "Min volume: any", UiAction::ForeignCycleVolume, 120.0, ForeignText::Filter(2));
                                filter_button(f, "Clear", UiAction::ForeignClearFilters, 56.0, ForeignText::Filter(3));
                            });
                        left.spawn(label("Click a row to select a good; double-click opens its Expanded Good Details. Gap is local less global. Import cost and export return include transport, tariffs, subsidies, and port handling.", 12.0, MUTED));
                        // Header row.
                        left.spawn((
                            Node { align_items: AlignItems::FlexEnd, padding: UiRect::vertical(px(2)), border: UiRect::bottom(px(1)), flex_shrink: 0.0, ..default() },
                            BorderColor::all(hex(INK)),
                        ))
                        .with_children(|hdr| {
                            for (i, (title, col, w, numeric)) in COLUMNS.iter().enumerate() {
                                hdr.spawn((
                                    Button,
                                    UiAction::ForeignSort(*col),
                                    ForeignTip::Column(i),
                                    Node {
                                        width: px(*w),
                                        height: px(36),
                                        flex_shrink: 0.0,
                                        justify_content: if *numeric { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
                                        align_items: AlignItems::Center,
                                        padding: UiRect::horizontal(px(4)),
                                        ..default()
                                    },
                                    BackgroundColor(hex(CREAM)),
                                ))
                                .with_child((label(title.replace(' ', "\n"), 12.0, INK), ForeignText::Header(i), TextLayout::new(if *numeric { Justify::Right } else { Justify::Left }, LineBreak::NoWrap)));
                            }
                        });
                        left.spawn((label("", 13.0, MUTED), ForeignText::Empty, Node { margin: UiRect::top(px(6)), ..default() }));
                        // Scrolling rows.
                        left.spawn((
                            ForeignScroll,
                            Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, min_height: px(0), overflow: Overflow::scroll_y(), ..default() },
                            ScrollPosition::default(),
                        ))
                        .with_children(|list| {
                            for i in 0..ROW_POOL {
                                let bg = if i % 2 == 0 { CREAM } else { ROW_ALT };
                                list.spawn((
                                    Button,
                                    ForeignRow(i),
                                    UiAction::ForeignRow(i),
                                    Node { display: Display::None, align_items: AlignItems::Center, padding: UiRect::vertical(px(2)), flex_shrink: 0.0, ..default() },
                                    BackgroundColor(hex(bg)),
                                ))
                                .with_children(|row| {
                                    for (c, (_, _, w, numeric)) in COLUMNS.iter().enumerate() {
                                        row.spawn((
                                            Node {
                                                width: px(*w),
                                                flex_shrink: 0.0,
                                                justify_content: if *numeric { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
                                                padding: UiRect::horizontal(px(4)),
                                                overflow: Overflow::clip(),
                                                ..default()
                                            },
                                            bevy::picking::Pickable::IGNORE,
                                        ))
                                        .with_child((label("", 12.0, INK), ForeignText::Cell(i, c), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
                                    }
                                });
                            }
                        });
                    });
                // Side panel.
                body.spawn((
                    ForeignSideScroll,
                    Node {
                        width: px(470),
                        flex_shrink: 0.0,
                        flex_direction: FlexDirection::Column,
                        overflow: Overflow::scroll_y(),
                        padding: UiRect::left(px(12)),
                        border: UiRect::left(px(1)),
                        row_gap: px(3),
                        ..default()
                    },
                    BorderColor::all(hex(PAPER_SHADE)),
                    ScrollPosition::default(),
                ))
                .with_children(|side| {
                    side.spawn((label("Border totals", 16.0, INK), ForeignText::SideTitle, ForeignTip::Period));
                    for (i, name) in SIDE_LINES.iter().enumerate() {
                        side.spawn((
                            ForeignTip::Side(i),
                            Node { justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Center, padding: UiRect::axes(px(4), px(1)), flex_shrink: 0.0, ..default() },
                            BackgroundColor(hex(if i % 2 == 0 { CREAM } else { ROW_ALT })),
                        ))
                        .with_children(|r| {
                            r.spawn(label(*name, 12.0, MUTED));
                            r.spawn((label("", 12.0, INK), ForeignText::Side(i)));
                        });
                    }
                    side.spawn((label("", 12.0, MUTED), ForeignText::ChartEmpty, Node { margin: UiRect::top(px(8)), flex_shrink: 0.0, ..default() }));
                    chart_block(side, ForeignText::PriceTitle, charts.price.clone(), ForeignText::PriceY, ForeignText::PriceX, &[(SLATE, "Global price"), (TERRACOTTA, "Local price")]);
                    chart_block(side, ForeignText::FlowTitle, charts.flow.clone(), ForeignText::FlowY, ForeignText::FlowX, &[(SAGE, "Imports"), (OCHRE, "Exports")]);
                });
            });
        });
}

fn chart_block(
    p: &mut ChildSpawnerCommands,
    title: ForeignText,
    image: Handle<Image>,
    y: fn(usize) -> ForeignText,
    x: fn(usize) -> ForeignText,
    keys: &[(u32, &str)],
) {
    p.spawn(Node { align_items: AlignItems::Center, column_gap: px(10), margin: UiRect::top(px(6)), flex_shrink: 0.0, ..default() })
        .with_children(|r| {
            r.spawn((label("", 14.0, INK), title));
            for (c, t) in keys {
                legend(r, *c, t);
            }
        });
    p.spawn(Node { column_gap: px(4), flex_shrink: 0.0, ..default() }).with_children(|row| {
        row.spawn(Node { width: px(52), height: px(CHART_H as f32), position_type: PositionType::Relative, flex_shrink: 0.0, ..default() })
            .with_children(|axis| {
                for k in 0..5 {
                    let top = M.2 + (CHART_H as f32 - M.2 - M.3) * k as f32 / 4.0 - 7.0;
                    axis.spawn((label("", 10.0, INK), y(k), Node { position_type: PositionType::Absolute, right: px(2), top: px(top), ..default() }));
                }
            });
        row.spawn(Node { flex_direction: FlexDirection::Column, ..default() }).with_children(|col| {
            col.spawn((
                ImageNode::new(image),
                Node { width: px(CHART_W as f32), height: px(CHART_H as f32), border: UiRect::all(px(1)), ..default() },
                BorderColor::all(hex(INK)),
            ));
            col.spawn(Node { width: px(CHART_W as f32), height: px(14), position_type: PositionType::Relative, ..default() })
                .with_children(|axis| {
                    for k in 0..3 {
                        axis.spawn((label("", 10.0, INK), x(k), Node { position_type: PositionType::Absolute, left: px(0), top: px(0), ..default() }));
                    }
                });
        });
    });
}

fn plot_frame(c: &mut Canvas) {
    let (l, r, t, b) = M;
    let (w, h) = (c.w as f32, c.h as f32);
    for k in 0..=4 {
        let y = t + (h - t - b) * k as f32 / 4.0;
        let ink = if k == 4 { INK } else { 0xCFC4AC };
        c.line(l, y, w - r, y, if k == 4 { 1.4 } else { 1.0 }, ink, 1.0);
    }
    c.line(l, t, l, h - b, 1.4, INK, 1.0);
}

/// # Draw Price Lines
///
/// Global and local price lines of one good. Returns the chart and its
/// value bounds.
pub fn draw_price_lines(series: &[ForeignGoodSample]) -> (Canvas, (f64, f64)) {
    let mut c = Canvas::new(CHART_W, CHART_H, CREAM);
    plot_frame(&mut c);
    let (l, r, t, b) = M;
    let (w, h) = (CHART_W as f32, CHART_H as f32);
    let (left, right, top, bottom) = (l + 4.0, w - r - 4.0, t + 4.0, h - b);
    let n = series.len();
    if n == 0 {
        return (c, (0.0, 1.0));
    }
    let lo = series.iter().map(|s| s.global_price.min(s.local_price)).fold(f64::INFINITY, f64::min);
    let hi = series.iter().map(|s| s.global_price.max(s.local_price)).fold(f64::NEG_INFINITY, f64::max);
    let bounds = nice_bounds(lo, hi, false);
    for (color, pick) in [(SLATE, 0), (TERRACOTTA, 1)] {
        let pts: Vec<(f32, f32)> = series
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let v = if pick == 0 { s.global_price } else { s.local_price };
                (slot_center(i, n, left, right), value_y(v, bounds.0, bounds.1, top, bottom))
            })
            .collect();
        for i in 0..n.saturating_sub(1) {
            c.line(pts[i].0, pts[i].1, pts[i + 1].0, pts[i + 1].1, 2.0, color, 1.0);
        }
        let (x, y) = pts[n - 1];
        c.dot(x, y, 3.0, color);
    }
    (c, bounds)
}

/// # Draw Flows
///
/// Daily import bars (left half of each day slot) and export bars (right
/// half). Returns the chart and its value bounds.
pub fn draw_flows(series: &[ForeignGoodSample]) -> (Canvas, (f64, f64)) {
    let mut c = Canvas::new(CHART_W, CHART_H, CREAM);
    plot_frame(&mut c);
    let (l, r, t, b) = M;
    let (w, h) = (CHART_W as f32, CHART_H as f32);
    let (left, right, top, bottom) = (l + 4.0, w - r - 4.0, t + 4.0, h - b);
    let n = series.len();
    let hi = series.iter().map(|s| s.import_units.max(s.export_units)).fold(0.0, f64::max);
    let bounds = nice_bounds(0.0, hi.max(1.0), true);
    if n == 0 {
        return (c, bounds);
    }
    let slot = (right - left) / n as f32;
    let bw = (slot * 0.42).max(1.0);
    for (i, s) in series.iter().enumerate() {
        let cx = slot_center(i, n, left, right);
        let yi = value_y(s.import_units, bounds.0, bounds.1, top, bottom);
        let ye = value_y(s.export_units, bounds.0, bounds.1, top, bottom);
        c.fill_rect(cx - bw, yi, cx, bottom, SAGE, 0.9);
        c.fill_rect(cx, ye, cx + bw, bottom, OCHRE, 0.9);
    }
    (c, bounds)
}

fn set_text(t: &mut Text, s: &str) {
    if t.0 != s {
        t.0 = s.to_string();
    }
}

fn sort_indicator(active: bool, asc: bool) -> &'static str {
    if !active { "" } else if asc { " ^" } else { " v" }
}

/// Queries and resources [refresh_foreign_exchange] uses.
#[derive(bevy::ecs::system::SystemParam)]
pub struct ForeignUi<'w, 's> {
    snapshot: Res<'w, SimSnapshot>,
    state: ResMut<'w, ForeignExchangeState>,
    focus: Res<'w, crate::stock_market::SearchFocus>,
    mode: Res<'w, State<crate::AppMode>>,
    charts: Option<Res<'w, ForeignCharts>>,
    images: ResMut<'w, Assets<Image>>,
    bridge: ResMut<'w, crate::sim_bridge::ThreadedSim>,
    roots: Query<'w, 's, Entity, With<ForeignRoot>>,
    texts: Query<'w, 's, (&'static ForeignText, &'static mut Text, &'static mut Node)>,
    rows: Query<'w, 's, (&'static ForeignRow, &'static mut Node, &'static mut BackgroundColor, &'static mut UiAction), Without<ForeignText>>,
    headers: Query<'w, 's, (&'static UiAction, &'static mut BackgroundColor), (Without<ForeignRow>, Without<ForeignText>)>,
    crumbs: Query<'w, 's, &'static mut Visibility, With<crate::CrumbBar>>,
    detail_bar: Query<'w, 's, &'static mut Visibility, (With<crate::DetailBar>, Without<crate::CrumbBar>)>,
}

/// # Refresh Foreign Exchange
///
/// Tells the sim thread whether the screen is watching, spawns the screen
/// while it is open and despawns it when it closes, and updates its text,
/// rows, and charts in place when the day, sorting, mode, or selection
/// changes.
pub fn refresh_foreign_exchange(mut commands: Commands, mut ui: ForeignUi, mut mem: ResMut<ForeignMemory>) {
    let playing = *ui.mode.get() == crate::AppMode::Playing;
    if !playing && ui.state.open {
        ui.state.close();
    }
    let open = ui.state.open && playing;
    // The dedicated navigation bar is shown in every screen of a running game.
    for mut vis in ui.crumbs.iter_mut() {
        let want = if playing { Visibility::Inherited } else { Visibility::Hidden };
        if *vis != want {
            *vis = want;
        }
    }
    // A selected good's detail bar would cover the table, so hide it while this screen is open.
    if open {
        for mut vis in ui.detail_bar.iter_mut() {
            if *vis != Visibility::Hidden {
                *vis = Visibility::Hidden;
            }
        }
    }
    if open != mem.watching {
        ui.bridge.send(SimCommand::WatchForeign(open));
        mem.watching = open;
    }
    if !open {
        for root in ui.roots.iter() {
            commands.entity(root).despawn();
        }
        mem.drawn = None;
        return;
    }
    let Some(charts) = ui.charts.as_deref().cloned() else { return };
    if ui.roots.is_empty() {
        spawn_screen(&mut commands, &charts);
        mem.drawn = None;
        return;
    }
    let Some(f) = ui.snapshot.foreign.as_ref() else { return };
    let key = DrawnKey {
        day: ui.snapshot.day,
        selected: ui.state.selected,
        daily: ui.state.use_daily,
        sort: (ui.state.sort_col, ui.state.sort_asc),
        filter: ui.state.filter.clone(),
        focus: ui.focus.0,
        rows: f.rows.len(),
        commands: ui.snapshot.commands_applied,
    };
    if mem.drawn.as_ref() == Some(&key) {
        return;
    }
    mem.drawn = Some(key);

    let rows = sorted_rows(&f.rows, &ui.state);
    let daily = ui.state.use_daily;
    let selected = ui.state.selected.filter(|g| f.rows.iter().any(|r| r.good == *g));

    // Row pool: show the sorted rows, hide the rest.
    for (row, mut node, mut bg, mut action) in ui.rows.iter_mut() {
        let i = row.0;
        match rows.get(i) {
            Some(r) if f.enabled => {
                node.display = Display::Flex;
                let want = hex(if selected == Some(r.good) { SELECTED } else if i % 2 == 0 { CREAM } else { ROW_ALT });
                if bg.0 != want {
                    bg.0 = want;
                }
                let want_action = UiAction::ForeignGood(r.good);
                if *action != want_action {
                    *action = want_action;
                }
            }
            _ => {
                node.display = Display::None;
            }
        }
    }

    let selected_name = selected.and_then(|g| f.rows.iter().find(|r| r.good == g)).map(|r| r.name.clone());
    let series: Vec<ForeignGoodSample> = selected.and_then(|g| f.goods.get(&g).cloned()).unwrap_or_default();
    let (price_chart, price_bounds) = draw_price_lines(&series);
    let (flow_chart, flow_bounds) = draw_flows(&series);
    if let Some(mut img) = ui.images.get_mut(&charts.price) {
        *img = price_chart.image();
    }
    if let Some(mut img) = ui.images.get_mut(&charts.flow) {
        *img = flow_chart.image();
    }

    let side = side_line_values(side_values(f, daily));
    for (kind, mut text, mut node) in ui.texts.iter_mut() {
        let s: String = match *kind {
            ForeignText::Search => {
                let focused = ui.focus.0 == crate::stock_market::SearchTarget::Foreign;
                crate::stock_market::search_text(&ui.state.filter.search, focused, "click to type a good name")
            }
            ForeignText::Filter(i) => {
                let f = &ui.state.filter;
                match i {
                    0 => if f.imported { "[x] Imported".into() } else { "[ ] Imported".into() },
                    1 => if f.exported { "[x] Exported".into() } else { "[ ] Exported".into() },
                    _ => if f.min_volume > 0.0 { format!("Min volume: {}", fmt_units(f.min_volume)) } else { "Min volume: any".into() },
                }
            }
            ForeignText::Mode => if daily { "Mode: Daily".into() } else { "Mode: Avg (10d)".into() },
            ForeignText::Header(i) => {
                let (title, col, _, _) = COLUMNS[i];
                // The two long price titles take two lines to leave room between columns.
                let title = title.replace(' ', "\n");
                format!("{title}{}", sort_indicator(ui.state.sort_col == col, ui.state.sort_asc))
            }
            ForeignText::Cell(i, c) => match rows.get(i) {
                Some(r) => {
                    let s = sample_of(r, daily);
                    match c {
                        0 => r.name.clone(),
                        1 => fmt_price(s.global_price),
                        2 => fmt_price(s.local_price),
                        3 => fmt_price(s.gap()),
                        4 => fmt_units(s.import_units),
                        5 => fmt_units(s.export_units),
                        6 => fmt_units(s.import_units + s.export_units),
                        7 => fmt_price(s.import_cost),
                        _ => fmt_price(s.export_net),
                    }
                }
                None => String::new(),
            },
            ForeignText::Empty => {
                if !f.enabled {
                    "This world has no external market, so nothing is traded across the border.".into()
                } else if f.rows.is_empty() {
                    "No goods are traded externally in this world.".into()
                } else if rows.is_empty() {
                    "No goods match the search and filters.".into()
                } else {
                    String::new()
                }
            }
            ForeignText::SideTitle => if daily { "Border totals (today)".into() } else { "Border totals (10-day avg)".into() },
            ForeignText::Side(i) => if f.enabled { side[i].clone() } else { "-".into() },
            ForeignText::ChartEmpty => match (&selected_name, f.enabled) {
                (_, false) => String::new(),
                (Some(name), _) => format!("{name}: history over {} days", series.len()),
                (None, _) => "Select a good to see its global and local price and its trade flows.".into(),
            },
            ForeignText::PriceTitle => selected_name.as_ref().map(|n| format!("{n}: prices")).unwrap_or_else(|| "Prices".into()),
            ForeignText::FlowTitle => selected_name.as_ref().map(|n| format!("{n}: trade flows")).unwrap_or_else(|| "Trade flows".into()),
            ForeignText::PriceY(k) => fmt_price(price_bounds.1 - (price_bounds.1 - price_bounds.0) * k as f64 / 4.0),
            ForeignText::FlowY(k) => fmt_units(flow_bounds.1 - (flow_bounds.1 - flow_bounds.0) * k as f64 / 4.0),
            ForeignText::PriceX(k) | ForeignText::FlowX(k) => {
                if series.is_empty() {
                    String::new()
                } else {
                    let n = series.len();
                    let i = match k { 0 => 0, 1 => (n - 1) / 2, _ => n - 1 };
                    let s = format!("Day {}", series[i].day);
                    let (l, r, _, _) = M;
                    let left = l + 4.0;
                    let right = CHART_W as f32 - r - 4.0;
                    let x = slot_center(i, n, left, right);
                    let approx_w = s.len() as f32 * 6.2;
                    let lx = if n == 1 {
                        x - approx_w / 2.0
                    } else if k == 0 {
                        x - 4.0
                    } else if i == n - 1 {
                        x - approx_w + 4.0
                    } else {
                        x - approx_w / 2.0
                    };
                    node.left = px(lx.clamp(0.0, CHART_W as f32 - approx_w));
                    s
                }
            }
        };
        set_text(&mut text, &s);
    }
    // Highlight the active sort header.
    for (action, mut bg) in ui.headers.iter_mut() {
        if let UiAction::ForeignSort(col) = *action {
            let want = hex(if ui.state.sort_col == col { ACTIVE } else { CREAM });
            if bg.0 != want {
                bg.0 = want;
            }
        }
    }
}

/// # Scroll Foreign Exchange
///
/// Scrolls the table or the side panel under the pointer with the wheel.
pub fn scroll_foreign_exchange(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    state: Res<ForeignExchangeState>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut scrolls: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform, &mut ScrollPosition), Or<(With<ForeignScroll>, With<ForeignSideScroll>)>>,
) {
    let mut dy = 0.0;
    for w in wheel.read() {
        dy += match w.unit {
            bevy::input::mouse::MouseScrollUnit::Line => w.y * 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => w.y,
        };
    }
    if dy == 0.0 || !state.open {
        return;
    }
    let cursor = windows.single().ok().and_then(|w| w.cursor_position());
    let mut target = None;
    for (i, (node, tf, _)) in scrolls.iter().enumerate() {
        if cursor.is_some_and(|c| node.contains_point(*tf, c * node.inverse_scale_factor)) {
            target = Some(i);
        }
    }
    for (i, (node, _, mut scroll)) in scrolls.iter_mut().enumerate() {
        if target.is_some_and(|t| t != i) {
            continue;
        }
        let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
        scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
        if target.is_none() {
            break;
        }
    }
}

/// Descriptions of the table columns, in [COLUMNS] order.
const COLUMN_TIPS: [&str; 9] = [
    "The good listed on the external market.",
    "Global price: the price of one unit on the external market.",
    "Local price: the price of one unit on the home market.",
    "Gap: local price minus global price. Positive means the good is pricier at home; negative means it is cheaper at home.",
    "Imports: units of this good brought into the country across the border.",
    "Exports: units of this good sent out of the country across the border.",
    "Volume: total units of this good traded across the border, imports plus exports.",
    "Import cost: what it costs to bring one unit in. It is the global price plus transport, plus the import tariff, minus any import subsidy, plus port handling. Importing can pay when the local price is above this cost.",
    "Export return: what an exporter receives for one unit. It is the global price minus transport and the export tariff, plus any export subsidy, minus port handling. Exporting can pay when the local price is below this return.",
];

/// Descriptions of the side panel totals, in [SIDE_LINES] order.
const SIDE_TIPS: [&str; 15] = [
    "Import value: all imported units valued at their global prices, before transport and tariffs.",
    "Export value: all exported units valued at their global prices, before transport and tariffs.",
    "Net trade balance: export value minus import value. Positive means exports were worth more than imports.",
    "Import tariffs: coin the nation collected as tariffs on imported goods.",
    "Export tariffs: coin the nation collected as tariffs on exported goods.",
    "Import subsidies: coin the nation paid to traders to subsidize imports.",
    "Export subsidies: coin the nation paid to traders to subsidize exports.",
    "Coin in over the border: all coin that entered the country across the border, over every currency.",
    "Coin out over the border: all coin that left the country across the border, over every currency.",
    "Local merchant units: units imported or exported by local merchants.",
    "Foreign trader units: units imported or exported by foreign traders.",
    "Foreign share: foreign trader units as a percentage of all units traded by local merchants and foreign traders.",
    "Port handling units: units of port handling bought for cross-border trade.",
    "Port handling paid: coin paid to docks for port handling.",
    "Crew wages: coin that local merchants paid to local crews.",
];

/// An element of the Foreign Exchange screen with a hover explanation.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignTip {
    Column(usize),
    Side(usize),
    Period,
}

/// Marks the Foreign Exchange hover tooltip.
#[derive(Component)]
pub struct ForeignTooltip;

/// Marks the text inside [ForeignTooltip].
#[derive(Component)]
pub struct ForeignTooltipText;

impl ForeignTip {
    /// # Text
    ///
    /// The explanation shown for this element. [daily] tells whether the
    /// screen shows today or the rolling average.
    pub fn text(&self, daily: bool) -> String {
        let period = if daily {
            "Daily shows today's values.".to_string()
        } else {
            format!("Avg shows the average per day over the last {} recorded days.", crate::sim_bridge::ROLLING_WINDOW_DAYS)
        };
        match *self {
            ForeignTip::Column(0) => format!("{} Click a column header to sort; click again to reverse the order.", COLUMN_TIPS[0]),
            ForeignTip::Column(i) => format!("{} {} Click to sort; click again to reverse the order.", COLUMN_TIPS[i], period),
            ForeignTip::Side(i) => format!("{} {}", SIDE_TIPS[i], period),
            ForeignTip::Period => format!("Totals across every externally traded good. {}", period),
        }
    }
}

/// # Foreign Tooltip
///
/// Shows an explanation near the pointer while it rests over a Foreign
/// Exchange column header or side panel total. The tooltip is removed
/// when the screen closes.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn foreign_tooltip(
    mut commands: Commands,
    state: Res<ForeignExchangeState>,
    mode: Res<State<crate::AppMode>>,
    expanded: Res<crate::good_details::ExpandedDetails>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    targets: Query<(&ForeignTip, &ComputedNode, &bevy::ui::UiGlobalTransform, Option<&bevy::ui::CalculatedClip>)>,
    roots: Query<(), With<ForeignRoot>>,
    mut tips: Query<(Entity, &mut Node, &ComputedNode, &Children), (With<ForeignTooltip>, Without<ForeignTip>)>,
    mut texts: Query<&mut Text, With<ForeignTooltipText>>,
) {
    let active = state.open && *mode.get() == crate::AppMode::Playing && !roots.is_empty();
    if !active {
        for (e, _, _, _) in tips.iter() {
            commands.entity(e).despawn();
        }
        return;
    }
    let window = windows.single().ok();
    let cursor = window.and_then(|w| w.cursor_position());
    let mut found = None;
    if !expanded.is_open() {
        if let (Some(w), Some(c)) = (window, cursor) {
            for (tip, node, tf, clip) in targets.iter() {
                // UI geometry is physical; convert the cursor with the node's scale.
                let scale = if node.inverse_scale_factor > 0.0 { 1.0 / node.inverse_scale_factor } else { w.scale_factor() };
                let point = c * scale;
                if node.size.x > 0.0 && node.contains_point(*tf, point) && clip.is_none_or(|cl| cl.contains_point(point)) {
                    found = Some(*tip);
                    break;
                }
            }
        }
    }
    let Ok((_, mut node, computed, children)) = tips.single_mut() else {
        commands
            .spawn((
                ForeignTooltip,
                crate::ModeRoot(crate::AppMode::Playing),
                GlobalZIndex(70),
                bevy::picking::Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    width: px(320),
                    padding: UiRect::all(px(8)),
                    border: UiRect::all(px(1)),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(hex(CREAM)),
                BorderColor::all(hex(INK)),
            ))
            .with_child((label("", 13.0, INK), ForeignTooltipText));
        return;
    };
    let (Some(tip), Some(c), Some(w)) = (found, cursor, window) else {
        if node.display != Display::None {
            node.display = Display::None;
        }
        return;
    };
    let text = tip.text(state.use_daily);
    for child in children.iter() {
        if let Ok(mut t) = texts.get_mut(child) {
            set_text(&mut t, &text);
        }
    }
    let size = computed.size * computed.inverse_scale_factor;
    let width = if size.x > 0.0 { size.x } else { 320.0 };
    let height = if size.y > 0.0 { size.y } else { 120.0 };
    let mut x = c.x + 14.0;
    let mut y = c.y + 18.0;
    if x + width > w.width() - 8.0 {
        x = c.x - width - 14.0;
    }
    if y + height > w.height() - 8.0 {
        y = c.y - height - 14.0;
    }
    node.left = px(x.max(8.0));
    node.top = px(y.max(8.0));
    node.display = Display::Flex;
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;
    use super::*;
    use crate::sim_bridge::{SimSnapshot, ThreadedSim};

    fn lifecycle_world() -> World {
        let mut world = World::new();
        world.insert_resource(SimSnapshot::default());
        world.insert_resource(ForeignExchangeState::default());
        world.insert_resource(crate::stock_market::SearchFocus::default());
        world.insert_resource(ForeignMemory::default());
        world.insert_resource(State::new(crate::AppMode::Playing));
        world.insert_resource(Assets::<Image>::default());
        world.insert_resource(ThreadedSim::new(0, true));
        world.insert_resource(crate::View::HomeHex);
        world.insert_resource(crate::CameraBlend(0.0));
        world.insert_resource(crate::good_details::ExpandedDetails::default());
        world.insert_resource(crate::tech_tree::TechTreeState::default());
        world.insert_resource(crate::actor_summary::ActorSummaryState::default());
        world
            .run_system_once(setup_foreign_exchange)
            .unwrap();
        world.insert_resource(crate::scene::BoardCache {
            quad: default(),
            ground_mesh: default(),
            ground_mat: default(),
            base_mat: default(),
            plate_mats: vec![default(); 8],
            sail_mat: default(),
            ship_mat: default(),
            smoke_mat: default(),
            flow_mesh: default(),
            flow_mat: default(),
            ring_mesh: default(),
            ring_mat: default(),
            images: Vec::new(),
        });
        world.insert_resource(crate::lens::LensCache {
            backdrop_mesh: default(),
            backdrop_mat: default(),
            anchor_ring: default(),
            anchor_dot: default(),
            anchor_ink: default(),
            anchor_paper: default(),
        });
        world.insert_resource(crate::lens::ActorMeshes { meshes: default() });
        world
            .run_system_once(|mut commands: Commands, cache: Res<crate::scene::BoardCache>| {
                crate::scene::spawn_board_entities(&mut commands, &cache, false);
                crate::spawn_sector_labels(&mut commands, false);
            })
            .unwrap();
        world
    }

    fn count<C: Component>(world: &mut World) -> usize {
        world.query_filtered::<Entity, With<C>>().iter(world).count()
    }

    #[test]
    fn screen_spawns_while_open_and_unloads_when_closed() {
        let mut w = lifecycle_world();
        w.run_system_once(refresh_foreign_exchange).unwrap();
        assert_eq!(count::<ForeignRoot>(&mut w), 0, "closed screen is not spawned");

        w.resource_mut::<ForeignExchangeState>().open_screen();
        w.run_system_once(refresh_foreign_exchange).unwrap();
        assert_eq!(count::<ForeignRoot>(&mut w), 1, "opening spawns the screen");
        let rows = count::<ForeignRow>(&mut w);
        assert_eq!(rows, ROW_POOL);
        w.run_system_once(refresh_foreign_exchange).unwrap();
        assert_eq!(count::<ForeignRoot>(&mut w), 1, "an open screen is not rebuilt");
        assert_eq!(count::<ForeignRow>(&mut w), ROW_POOL);

        w.resource_mut::<ForeignExchangeState>().close();
        w.run_system_once(refresh_foreign_exchange).unwrap();
        assert_eq!(count::<ForeignRoot>(&mut w), 0, "closing unloads the screen");
        assert_eq!(count::<ForeignRow>(&mut w), 0);
    }

    #[test]
    fn opening_the_foreign_screen_unloads_the_home_hex_and_closing_restores_it() {
        let mut w = lifecycle_world();
        assert_eq!(count::<crate::scene::BoardRoot>(&mut w), 1);
        w.resource_mut::<ForeignExchangeState>().open_screen();
        w.run_system_once(crate::sync_view_lifecycle).unwrap();
        assert_eq!(count::<crate::scene::BoardRoot>(&mut w), 0, "Home Hex unloads under the Foreign Exchange");

        w.resource_mut::<ForeignExchangeState>().close();
        w.run_system_once(crate::sync_view_lifecycle).unwrap();
        assert_eq!(count::<crate::scene::BoardRoot>(&mut w), 1, "Home Hex returns");
    }

    #[test]
    fn double_click_on_a_row_is_detected_and_sort_toggles() {
        let mut state = ForeignExchangeState::default();
        assert!(!state.click_row(4, 1.0));
        assert_eq!(state.selected, Some(4));
        assert!(state.click_row(4, 1.2));
        assert!(!state.click_row(4, 2.0), "a later click starts a new pair");
        assert!(!state.click_row(5, 2.1), "a different row is not a double-click");

        state.toggle_sort(ForeignSortCol::Local);
        assert_eq!(state.sort_col, ForeignSortCol::Local);
        assert!(!state.sort_asc);
        state.toggle_sort(ForeignSortCol::Local);
        assert!(state.sort_asc);
        state.toggle_sort(ForeignSortCol::Name);
        assert!(state.sort_asc);
    }
}
