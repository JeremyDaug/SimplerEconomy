//! # Stock Market
//!
//! Read-only screen for firm shares: an index and volume strip, a sortable
//! listings table with favorite marks, search, and filters, a side panel
//! with the selected firm's price and volume charts, its order book depth
//! (not open yet), and its holders, and the player's portfolio at the
//! bottom.
//!
//! The screen opens from the Stock Market button in the navigation row.
//! Back and Escape return to the view under it.
//!
//! The screen's UI exists only while it is open. Its skeleton is built
//! once on opening; new days, sorting, filtering, and selection rewrite
//! text and redraw the chart images in place.

use std::collections::BTreeSet;

use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::good_details::{nice_bounds, slot_center, value_y, Canvas};
use crate::lens::GoodPrefs;
use crate::palette::{hex, CREAM, INK, OCHRE, PAPER_SHADE, SAGE, SLATE, TERRACOTTA};
use crate::sim_bridge::{SimCommand, SimSnapshot};
use crate::stock_data::{matches_stock_filter, StockFilter, StockRow};
use crate::UiAction;

#[path = "stock_overview.rs"]
pub mod overview;

const MUTED: u32 = 0x5E5952;
const ROW_ALT: u32 = 0xEFE8D8;
const ACTIVE: u32 = 0xF1DFA8;
const SELECTED: u32 = 0xE3D3A8;

/// Rows the listings pool starts with; it grows when more lines are shown.
pub const ROW_POOL: usize = 64;
/// Holder lines kept in the side panel pool.
pub const HOLDER_POOL: usize = 24;
/// Portfolio lines kept in the bottom pool.
pub const PORTFOLIO_POOL: usize = 12;
/// Chart image size in pixels.
pub const CHART_W: usize = 1100;
pub const CHART_H: usize = 136;
/// Plot margins inside a chart image: left, right, top, bottom.
const M: (f32, f32, f32, f32) = (6.0, 6.0, 8.0, 8.0);
/// Minimum market cap steps the filter button cycles through.
pub const CAP_STEPS: [f64; 4] = [0.0, 10.0, 50.0, 200.0];
/// Minimum dividend yield steps the filter button cycles through, as fractions.
pub const YIELD_STEPS: [f64; 4] = [0.0, 0.01, 0.03, 0.05];

/// # Stock Sort Column
///
/// A column of the Stock Market listings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StockSortCol {
    #[default]
    Name,
    Price,
    Change,
    Outstanding,
    MarketCap,
    Yield,
    Pe,
    Valuation,
    /// Pops holding shares.
    OwningPops,
    /// Rolling average volume.
    Volume,
    /// Share Registry retained-stake stage.
    Stage,
}

/// Column titles, sort keys, widths, and alignment.
const COLUMNS: [(&str, StockSortCol, f32, bool); 11] = [
    ("Firm", StockSortCol::Name, 120.0, false),
    ("Stage", StockSortCol::Stage, 44.0, true),
    ("Price", StockSortCol::Price, 54.0, true),
    ("Change", StockSortCol::Change, 54.0, true),
    ("Shares", StockSortCol::Outstanding, 46.0, true),
    ("Pops", StockSortCol::OwningPops, 38.0, true),
    ("Vol", StockSortCol::Volume, 78.0, true),
    ("Mkt cap", StockSortCol::MarketCap, 64.0, true),
    ("Yield", StockSortCol::Yield, 50.0, true),
    ("P/E", StockSortCol::Pe, 42.0, true),
    ("Value", StockSortCol::Valuation, 54.0, true),
];

/// Header hover explanations, in [COLUMNS] order.
const COLUMN_TIPS: [&str; 11] = [
    "Firm: the firm whose shares this row lists. Click a row to select it; click the mark at its left to pin or unpin it as a favorite.",
    "Stage: Share Registry retained-stake stage (80% or 60% capital drives, 40% or 20% publicly traded, 0% full public company, - unlisted).",
    "Price: the share's last auction or clearing price.",
    "Change: how far the price moved since the previous recorded day, as a percentage of that day's price.",
    "Shares: shares outstanding, the shares held outside the firm's own treasury. Treasury shares are shown in the holders table.",
    "Pops: owning pops, the number of pops that hold at least one share of this firm.",
    "Vol day/10d: shares traded today, then the average shares traded per day over the last 10 recorded days.",
    "Mkt cap: market capitalization, the price times the shares outstanding.",
    "Yield: dividend yield, the dividends per outstanding share paid over the last 30 recorded days, divided by the price.",
    "P/E: price to earnings. Market cap divided by the firm's earnings over the last 30 recorded days, scaled to a year. Blank when earnings are not positive. Earnings are sales plus dividends received, less inputs, rot, depreciation, owner wage, research, and tax.",
    "Value: the firm's current share valuation, a blend of 50% of 30 days of dividends per share, 30% of the firm's wealth per share, and 20% of the market price.",
];

/// # Listing Line
///
/// One line of the listings: a section heading or a firm row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ListingLine<'a> {
    /// A section heading and how many firms it holds.
    Section(&'static str, usize),
    Row(&'a StockRow),
}

/// # Holder Key
///
/// The Actor Summary key of holder [actor].
fn holder_key(actor: simpler_economy::game::actor::Actor) -> crate::sim_bridge::ActorKey {
    use simpler_economy::game::actor::Actor;
    match actor {
        Actor::Pop(id) => crate::sim_bridge::ActorKey::Pop(id),
        Actor::Firm(id) => crate::sim_bridge::ActorKey::Firm(id),
        Actor::Nation(id) => crate::sim_bridge::ActorKey::Government(id),
        Actor::Institution(id) => crate::sim_bridge::ActorKey::Institution(id),
    }
}

/// # Listing Lines
///
/// [rows] split into a Listed section and an Unlisted section, each sorted
/// as [visible_rows] sorts them. An empty section is left out. A collapsed
/// Unlisted section keeps only its heading.
pub fn listing_lines<'a>(rows: &'a [StockRow], state: &StockMarketState, favorites: &BTreeSet<usize>) -> Vec<ListingLine<'a>> {
    let visible = visible_rows(rows, state, favorites);
    let listed: Vec<&StockRow> = visible.iter().copied().filter(|r| r.listed).collect();
    let unlisted: Vec<&StockRow> = visible.iter().copied().filter(|r| !r.listed).collect();
    let mut out = Vec::new();
    if !listed.is_empty() {
        out.push(ListingLine::Section("Listed", listed.len()));
        out.extend(listed.into_iter().map(ListingLine::Row));
    }
    if !unlisted.is_empty() {
        out.push(ListingLine::Section("Unlisted", unlisted.len()));
        if state.unlisted_open {
            out.extend(unlisted.into_iter().map(ListingLine::Row));
        }
    }
    out
}

/// # Line Row
///
/// The firm row of a listing line, if it is one.
fn line_row<'a>(line: &ListingLine<'a>) -> Option<&'a StockRow> {
    match line {
        ListingLine::Row(r) => Some(*r),
        ListingLine::Section(_, _) => None,
    }
}

/// # Search Target
///
/// Which search box has keyboard focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchTarget {
    #[default]
    None,
    Stock,
    Foreign,
}

/// # Search Focus
///
/// The search box that takes typed keys, if any.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchFocus(pub SearchTarget);

/// # Stock Market State
///
/// Whether the Stock Market screen is open, and its table, filter, and
/// selection state.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct StockMarketState {
    pub open: bool,
    /// Firm selected in the listings, if any.
    pub selected: Option<usize>,
    pub sort_col: StockSortCol,
    pub sort_asc: bool,
    pub filter: StockFilter,
    /// Index of the owner type filter in the owner types seen, 0 = all.
    owner_step: usize,
    /// Index of the sector filter in the sectors seen, 0 = all.
    sector_step: usize,
    cap_step: usize,
    yield_step: usize,
    /// Whether the Unlisted section shows its firms. Starts collapsed and
    /// is kept while the app runs.
    pub unlisted_open: bool,
    /// Whether the Overview tab is shown instead of Listings.
    pub overview: bool,
}

impl Default for StockMarketState {
    fn default() -> Self {
        Self {
            open: false,
            selected: None,
            sort_col: StockSortCol::Name,
            sort_asc: true,
            filter: StockFilter::default(),
            owner_step: 0,
            sector_step: 0,
            cap_step: 0,
            yield_step: 0,
            unlisted_open: false,
            overview: false,
        }
    }
}

impl StockMarketState {
    /// # Open
    ///
    /// Opens the screen.
    pub fn open_screen(&mut self) {
        self.open = true;
    }

    /// # Close
    ///
    /// Closes the screen.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// # Select From Overview
    ///
    /// Switches to Listings and selects [row]'s firm. Clears filters that
    /// would hide it and opens the Unlisted section if the firm is unlisted.
    pub fn select_from_overview(&mut self, row: &StockRow, favorites: &BTreeSet<usize>) {
        if !matches_stock_filter(row, &self.filter, favorites.contains(&row.share_good)) {
            self.clear_filters();
        }
        if !row.listed {
            self.unlisted_open = true;
        }
        self.selected = Some(row.firm);
        self.overview = false;
    }

    /// # Toggle Sort
    ///
    /// Header click on [col]: flips direction when already sorted by it,
    /// otherwise sorts by name ascending or by a number descending.
    pub fn toggle_sort(&mut self, col: StockSortCol) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = col;
            self.sort_asc = col == StockSortCol::Name;
        }
    }

    /// # Cycle Owner Type
    ///
    /// Steps the owner type filter through all, then each of [types].
    pub fn cycle_owner_type(&mut self, types: &[String]) {
        self.owner_step = (self.owner_step + 1) % (types.len() + 1);
        self.filter.owner_type = self.owner_step.checked_sub(1).and_then(|i| types.get(i).cloned());
    }

    /// # Cycle Sector
    ///
    /// Steps the sector filter through all, then each of [sectors].
    pub fn cycle_sector(&mut self, sectors: &[String]) {
        self.sector_step = (self.sector_step + 1) % (sectors.len() + 1);
        self.filter.sector = self.sector_step.checked_sub(1).and_then(|i| sectors.get(i).cloned());
    }

    /// # Cycle Market Cap
    ///
    /// Steps the minimum market cap filter through [CAP_STEPS].
    pub fn cycle_cap(&mut self) {
        self.cap_step = (self.cap_step + 1) % CAP_STEPS.len();
        self.filter.min_market_cap = CAP_STEPS[self.cap_step];
    }

    /// # Cycle Yield
    ///
    /// Steps the minimum dividend yield filter through [YIELD_STEPS].
    pub fn cycle_yield(&mut self) {
        self.yield_step = (self.yield_step + 1) % YIELD_STEPS.len();
        self.filter.min_yield = YIELD_STEPS[self.yield_step];
    }

    /// # Clear Filters
    ///
    /// Clears the search text and every filter.
    pub fn clear_filters(&mut self) {
        self.filter = StockFilter::default();
        self.owner_step = 0;
        self.sector_step = 0;
        self.cap_step = 0;
        self.yield_step = 0;
    }
}

/// # Distinct Values
///
/// The distinct owner types and sectors of [rows], sorted.
pub fn distinct_values(rows: &[StockRow]) -> (Vec<String>, Vec<String>) {
    let owners: BTreeSet<String> = rows.iter().map(|r| r.owner_type.clone()).filter(|s| !s.is_empty()).collect();
    let sectors: BTreeSet<String> = rows.iter().map(|r| r.sector.clone()).filter(|s| !s.is_empty()).collect();
    (owners.into_iter().collect(), sectors.into_iter().collect())
}

/// # Visible Rows
///
/// [rows] that pass the state's filter, sorted by its column and
/// direction, ties by name. `favorites` holds the favorite share goods.
pub fn visible_rows<'a>(rows: &'a [StockRow], state: &StockMarketState, favorites: &BTreeSet<usize>) -> Vec<&'a StockRow> {
    let value = |r: &StockRow| -> f64 {
        match state.sort_col {
            StockSortCol::Name => 0.0,
            StockSortCol::Price => r.price,
            StockSortCol::Change => r.change.unwrap_or(f64::NEG_INFINITY),
            StockSortCol::Outstanding => r.shares_outstanding,
            StockSortCol::MarketCap => r.market_cap,
            StockSortCol::Yield => r.dividend_yield.unwrap_or(f64::NEG_INFINITY),
            StockSortCol::Pe => r.pe.unwrap_or(f64::INFINITY),
            StockSortCol::Valuation => r.valuation,
            StockSortCol::OwningPops => r.owning_pops as f64,
            StockSortCol::Volume => r.avg_volume,
            StockSortCol::Stage => r.stage.map_or(-1.0, |st| st.retained_percent()),
        }
    };
    let name = |r: &StockRow| r.name.to_lowercase();
    let mut out: Vec<&StockRow> = rows
        .iter()
        .filter(|r| matches_stock_filter(r, &state.filter, favorites.contains(&r.share_good)))
        .collect();
    out.sort_by(|a, b| {
        let ord = if state.sort_col == StockSortCol::Name { name(a).cmp(&name(b)) } else { value(a).total_cmp(&value(b)) };
        let directed = if state.sort_asc { ord } else { ord.reverse() };
        directed.then_with(|| name(a).cmp(&name(b))).then_with(|| a.firm.cmp(&b.firm))
    });
    out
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

/// # Format Change
///
/// A fractional change as a signed percentage, or "-" when unknown.
pub fn fmt_change(v: Option<f64>) -> String {
    match v {
        Some(c) if c.is_finite() => format!("{:+.1}%", c * 100.0),
        _ => "-".into(),
    }
}

/// # Format Percent
///
/// A fraction as a percentage, or "-" when unknown.
pub fn fmt_percent(v: Option<f64>) -> String {
    match v {
        Some(c) if c.is_finite() => format!("{:.1}%", c * 100.0),
        _ => "-".into(),
    }
}

/// Marks the Stock Market screen root.
#[derive(Component)]
pub struct StockRoot;
/// Marks a scrolling area of the Stock Market screen.
#[derive(Component)]
pub struct StockScroll;

/// Live text on the screen, updated in place.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum StockText {
    Strip(usize),
    Search,
    Filter(usize),
    Header(usize),
    Cell(usize, usize),
    Star(usize),
    Empty,
    SideTitle,
    Depth,
    HolderCell(usize, usize),
    ShareCheck,
    HolderEmpty,
    PriceTitle,
    VolumeTitle,
    PriceY(usize),
    VolumeY(usize),
    PriceX(usize),
    VolumeX(usize),
    PortfolioTitle,
    Portfolio(usize),
}

/// A pooled holders table row.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockHolderRow(pub usize);

/// Marks the holders table header.
#[derive(Component)]
pub struct StockHolderHeader;

/// A listings column header, by column index, with a hover explanation.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockTip(pub usize);

/// Marks the Stock Market hover tooltip.
#[derive(Component)]
pub struct StockTooltip;

/// Marks the text inside [StockTooltip].
#[derive(Component)]
pub struct StockTooltipText;

/// Holders table columns: title, width, numeric.
const HOLDER_COLUMNS: [(&str, f32, bool); 4] = [("Holder", 220.0, false), ("Type", 90.0, false), ("Shares", 70.0, true), ("% of shares", 90.0, true)];

/// A pooled listings row.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockRowMark(pub usize);

/// Chart images kept across openings.
#[derive(Resource, Clone)]
pub struct StockCharts {
    pub price: Handle<Image>,
    pub volume: Handle<Image>,
}

/// Remembers what the screen shows, so unchanged frames do no work.
#[derive(Resource, Default)]
pub struct StockMemory {
    watching: bool,
    drawn: Option<DrawnKey>,
}

#[derive(Clone, Debug, PartialEq)]
struct DrawnKey {
    day: u64,
    selected: Option<usize>,
    sort: (StockSortCol, bool),
    filter: StockFilter,
    focus: SearchTarget,
    favorites: BTreeSet<usize>,
    rows: usize,
    commands: u64,
    unlisted_open: bool,
    overview: bool,
}

/// # Setup Stock Market
///
/// Creates the chart images once. The screen itself is spawned only while
/// it is open.
pub fn setup_stock_market(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let price = images.add(Canvas::new(CHART_W, CHART_H, CREAM).image());
    let volume = images.add(Canvas::new(CHART_W, CHART_H, CREAM).image());
    commands.insert_resource(StockCharts { price, volume });
    commands.init_resource::<StockMarketState>();
    commands.init_resource::<StockMemory>();
    commands.init_resource::<SearchFocus>();
}

fn label(text: impl Into<String>, size: f32, color: u32) -> impl Bundle {
    (
        Text::new(text),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(hex(color)),
        bevy::picking::Pickable::IGNORE,
    )
}

fn button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, width: f32, mark: Option<StockText>) {
    let mut e = p.spawn((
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
    ));
    match mark {
        Some(m) => e.with_child((label(text, 12.0, INK), m)),
        None => e.with_child(label(text, 12.0, INK)),
    };
}

fn chart_block(
    p: &mut ChildSpawnerCommands,
    title: StockText,
    image: Handle<Image>,
    y: fn(usize) -> StockText,
    x: fn(usize) -> StockText,
) {
    p.spawn((label("", 14.0, INK), title, Node { margin: UiRect::top(px(4)), flex_shrink: 0.0, ..default() }));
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
                Node { width: px(CHART_W as f32), height: px(CHART_H as f32), flex_shrink: 0.0, border: UiRect::all(px(1)), ..default() },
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

/// Strip labels, in order.
const STRIP: [&str; 4] = ["Index (equal weight)", "Index change", "Volume today", "Listings"];

/// # Spawn Listing Row
///
/// Spawns pooled listings row [i] under [list].
fn spawn_listing_row(list: &mut ChildSpawnerCommands, i: usize) {
        let bg = if i % 2 == 0 { CREAM } else { ROW_ALT };
        list.spawn((
            Button,
            StockRowMark(i),
            UiAction::StockRow(i),
            Node { display: Display::None, align_items: AlignItems::Center, padding: UiRect::vertical(px(2)), flex_shrink: 0.0, ..default() },
            BackgroundColor(hex(bg)),
        ))
        .with_children(|row| {
            row.spawn((
                Button,
                UiAction::StockStarSlot(i),
                Node { width: px(26), height: px(18), justify_content: JustifyContent::Center, align_items: AlignItems::Center, flex_shrink: 0.0, ..default() },
            ))
            .with_child((label("", 13.0, OCHRE), StockText::Star(i)));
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
                .with_child((label("", 12.0, INK), StockText::Cell(i, c), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
            }
        });
}

/// # Spawn Screen
///
/// Spawns the Stock Market screen skeleton.
fn spawn_screen(commands: &mut Commands, charts: &StockCharts) {
    commands
        .spawn((
            crate::ModeRoot(crate::AppMode::Playing),
            StockRoot,
            GlobalZIndex(14),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(crate::FAVORITES_WIDTH),
                top: px(crate::framing::CONTENT_TOP),
                bottom: px(crate::frame::BOTTOM_BAR_HEIGHT),
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                padding: UiRect::axes(px(16), px(8)),
                row_gap: px(6),
                border: UiRect::right(px(2)),
                ..default()
            },
            BackgroundColor(hex(CREAM)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|root| {
            // Header and index strip.
            root.spawn(Node { align_items: AlignItems::Center, column_gap: px(10), flex_shrink: 0.0, ..default() })
                .with_children(|h| {
                    button(h, "< Back", UiAction::CloseStock, 80.0, None);
                    h.spawn(label("Stock Market", 22.0, INK));
                    h.spawn(Node { align_items: AlignItems::Center, column_gap: px(4), ..default() }).with_children(|tabs| {
                        button(tabs, "Listings", UiAction::StockTab(false), 70.0, None);
                        tabs.spawn(label("|", 14.0, MUTED));
                        button(tabs, "Overview", UiAction::StockTab(true), 76.0, None);
                    });
                    h.spawn(Node { flex_grow: 1.0, ..default() });
                    for (i, name) in STRIP.iter().enumerate() {
                        // The Overview has its own summary, limited to listed firms.
                        h.spawn((
                            overview::StockListingsView,
                            Node {
                                flex_direction: FlexDirection::Column,
                                align_items: AlignItems::FlexEnd,
                                padding: UiRect::axes(px(8), px(2)),
                                border: UiRect::all(px(1)),
                                min_width: px(110),
                                ..default()
                            },
                            BorderColor::all(hex(PAPER_SHADE)),
                        ))
                        .with_children(|c| {
                            c.spawn(label(*name, 11.0, MUTED));
                            c.spawn((label("", 16.0, INK), StockText::Strip(i)));
                        });
                    }
                });
            // Body: listings and holders on top, charts across the bottom.
            root.spawn((overview::StockListingsView, Node { flex_grow: 1.0, min_height: px(0), flex_direction: FlexDirection::Column, row_gap: px(6), ..default() })).with_children(|body| {
                body.spawn(Node { flex_grow: 1.0, min_height: px(0), column_gap: px(12), ..default() }).with_children(|body| {
                body.spawn(Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, min_width: px(0), row_gap: px(4), ..default() })
                    .with_children(|left| {
                        // Search and filters.
                        left.spawn(Node { align_items: AlignItems::Center, column_gap: px(6), flex_wrap: FlexWrap::Wrap, row_gap: px(4), flex_shrink: 0.0, ..default() })
                            .with_children(|f| {
                                f.spawn(label("Search:", 12.0, MUTED));
                                button(f, "click to type a firm name", UiAction::StockSearchFocus, 200.0, Some(StockText::Search));
                                button(f, "Held by me", UiAction::StockToggleMine, 90.0, Some(StockText::Filter(0)));
                                button(f, "Favorites", UiAction::StockToggleFavorites, 84.0, Some(StockText::Filter(1)));
                                button(f, "Owner: all", UiAction::StockCycleOwner, 130.0, Some(StockText::Filter(2)));
                                button(f, "Sector: all", UiAction::StockCycleSector, 130.0, Some(StockText::Filter(3)));
                                button(f, "Min cap: any", UiAction::StockCycleCap, 100.0, Some(StockText::Filter(4)));
                                button(f, "Min yield: any", UiAction::StockCycleYield, 110.0, Some(StockText::Filter(5)));
                                button(f, "Clear", UiAction::StockClearFilters, 56.0, None);
                            });
                        // Header row.
                        left.spawn((
                            Node { align_items: AlignItems::FlexEnd, padding: UiRect::vertical(px(2)), border: UiRect::bottom(px(1)), flex_shrink: 0.0, ..default() },
                            BorderColor::all(hex(INK)),
                        ))
                        .with_children(|hdr| {
                            hdr.spawn(Node { width: px(26), flex_shrink: 0.0, ..default() });
                            for (i, (title, col, w, numeric)) in COLUMNS.iter().enumerate() {
                                hdr.spawn((
                                    Button,
                                    UiAction::StockSort(*col),
                                    Node {
                                        width: px(*w),
                                        height: px(24),
                                        flex_shrink: 0.0,
                                        justify_content: if *numeric { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
                                        align_items: AlignItems::Center,
                                        padding: UiRect::horizontal(px(4)),
                                        overflow: Overflow::clip(),
                                        ..default()
                                    },
                                    BackgroundColor(hex(CREAM)),
                                    StockTip(i),
                                ))
                                .with_child((label(*title, 12.0, INK), StockText::Header(i), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
                            }
                        });
                        left.spawn((label("", 13.0, MUTED), StockText::Empty, Node { margin: UiRect::top(px(4)), ..default() }));
                        left.spawn((
                            StockScroll,
                            Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, min_height: px(0), overflow: Overflow::scroll_y(), ..default() },
                            ScrollPosition::default(),
                        ))
                        .with_children(|list| {
                            for i in 0..ROW_POOL {
                                spawn_listing_row(list, i);
                            }
                        });
                    });
                // Holders panel, beside the listings.
                body.spawn((
                    StockScroll,
                    Node {
                        width: px(500),
                        flex_shrink: 0.0,
                        flex_direction: FlexDirection::Column,
                        overflow: Overflow::scroll_y(),
                        padding: UiRect::left(px(12)),
                        border: UiRect::left(px(1)),
                        row_gap: px(2),
                        ..default()
                    },
                    BorderColor::all(hex(PAPER_SHADE)),
                    ScrollPosition::default(),
                ))
                .with_children(|side| {
                    side.spawn((label("Select a firm", 16.0, INK), StockText::SideTitle));
                    side.spawn((label("Order book depth", 14.0, INK), Node { margin: UiRect::top(px(6)), ..default() }));
                    side.spawn((label("", 12.0, MUTED), StockText::Depth));
                    side.spawn((label("Holders", 14.0, INK), Node { margin: UiRect::top(px(6)), ..default() }));
                    side.spawn((label("", 12.0, MUTED), StockText::HolderEmpty));
                    side.spawn((
                        StockHolderHeader,
                        Node { display: Display::None, align_items: AlignItems::Center, padding: UiRect::vertical(px(2)), border: UiRect::bottom(px(1)), flex_shrink: 0.0, ..default() },
                        BorderColor::all(hex(INK)),
                    ))
                    .with_children(|h| {
                        for (title, w, numeric) in HOLDER_COLUMNS {
                            h.spawn((Node { width: px(w), flex_shrink: 0.0, justify_content: if numeric { JustifyContent::FlexEnd } else { JustifyContent::FlexStart }, padding: UiRect::horizontal(px(4)), ..default() }, bevy::picking::Pickable::IGNORE))
                                .with_child(label(title, 12.0, INK));
                        }
                    });
                    for i in 0..HOLDER_POOL {
                        side.spawn((
                            Button,
                            UiAction::StockHolderSlot(i),
                            StockHolderRow(i),
                            Node { display: Display::None, align_items: AlignItems::Center, padding: UiRect::vertical(px(1)), flex_shrink: 0.0, ..default() },
                            BackgroundColor(hex(if i % 2 == 0 { CREAM } else { ROW_ALT })),
                        ))
                        .with_children(|row| {
                            for (c, (_, w, numeric)) in HOLDER_COLUMNS.iter().enumerate() {
                                row.spawn((
                                    Node { width: px(*w), flex_shrink: 0.0, justify_content: if *numeric { JustifyContent::FlexEnd } else { JustifyContent::FlexStart }, padding: UiRect::horizontal(px(4)), overflow: Overflow::clip(), ..default() },
                                    bevy::picking::Pickable::IGNORE,
                                ))
                                .with_child((label("", 12.0, INK), StockText::HolderCell(i, c), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
                            }
                        });
                    }
                    side.spawn((label("", 11.0, MUTED), StockText::ShareCheck, Node { margin: UiRect::top(px(2)), ..default() }));
                });
                });
                // Charts, full width under the listings and holders.
                body.spawn(Node { flex_direction: FlexDirection::Column, flex_shrink: 0.0, border: UiRect::top(px(1)), padding: UiRect::top(px(2)), ..default() })
                    .with_children(|charts_row| {
                        chart_block(charts_row, StockText::PriceTitle, charts.price.clone(), StockText::PriceY, StockText::PriceX);
                        chart_block(charts_row, StockText::VolumeTitle, charts.volume.clone(), StockText::VolumeY, StockText::VolumeX);
                    });
            });
            // Portfolio.
            root.spawn((
                overview::StockListingsView,
                Node {
                    flex_direction: FlexDirection::Column,
                    flex_shrink: 0.0,
                    max_height: px(120),
                    overflow: Overflow::scroll_y(),
                    border: UiRect::top(px(1)),
                    padding: UiRect::top(px(4)),
                    ..default()
                },
                BorderColor::all(hex(INK)),
                StockScroll,
                ScrollPosition::default(),
            ))
            .with_children(|pf| {
                pf.spawn((label("Your portfolio", 14.0, INK), StockText::PortfolioTitle));
                for i in 0..PORTFOLIO_POOL {
                    pf.spawn((label("", 12.0, INK), StockText::Portfolio(i), Node { display: Display::None, ..default() }));
                }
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

/// # Draw Price
///
/// The share price line of one firm. Returns the chart and its value
/// bounds.
pub fn draw_price(series: &[crate::stock_data::StockDaySample]) -> (Canvas, (f64, f64)) {
    let mut c = Canvas::new(CHART_W, CHART_H, CREAM);
    plot_frame(&mut c);
    let (l, r, t, b) = M;
    let (w, h) = (CHART_W as f32, CHART_H as f32);
    let (left, right, top, bottom) = (l + 4.0, w - r - 4.0, t + 4.0, h - b);
    let n = series.len();
    if n == 0 {
        return (c, (0.0, 1.0));
    }
    let lo = series.iter().map(|s| s.price).fold(f64::INFINITY, f64::min);
    let hi = series.iter().map(|s| s.price).fold(f64::NEG_INFINITY, f64::max);
    let bounds = nice_bounds(lo, hi, false);
    // Share prices are never negative, so the axis does not go below 0.
    let bounds = (bounds.0.max(0.0), bounds.1);
    let pts: Vec<(f32, f32)> = series
        .iter()
        .enumerate()
        .map(|(i, s)| (slot_center(i, n, left, right), value_y(s.price, bounds.0, bounds.1, top, bottom)))
        .collect();
    for i in 0..n.saturating_sub(1) {
        c.line(pts[i].0, pts[i].1, pts[i + 1].0, pts[i + 1].1, 2.0, SLATE, 1.0);
    }
    let (x, y) = pts[n - 1];
    c.dot(x, y, 3.0, TERRACOTTA);
    (c, bounds)
}

/// # Draw Volume
///
/// Daily traded share bars of one firm. Returns the chart and its value
/// bounds.
pub fn draw_volume(series: &[crate::stock_data::StockDaySample]) -> (Canvas, (f64, f64)) {
    let mut c = Canvas::new(CHART_W, CHART_H, CREAM);
    plot_frame(&mut c);
    let (l, r, t, b) = M;
    let (w, h) = (CHART_W as f32, CHART_H as f32);
    let (left, right, top, bottom) = (l + 4.0, w - r - 4.0, t + 4.0, h - b);
    let n = series.len();
    let hi = series.iter().map(|s| s.volume).fold(0.0, f64::max);
    let bounds = nice_bounds(0.0, hi.max(1.0), true);
    if n == 0 {
        return (c, bounds);
    }
    let slot = (right - left) / n as f32;
    let bw = (slot * 0.4).max(1.0);
    for (i, s) in series.iter().enumerate() {
        let cx = slot_center(i, n, left, right);
        let y = value_y(s.volume, bounds.0, bounds.1, top, bottom);
        c.fill_rect(cx - bw, y, cx + bw, bottom, SAGE, 0.9);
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

/// # Search Text
///
/// The text a search box shows for [query], with a caret while focused.
pub fn search_text(query: &str, focused: bool, placeholder: &str) -> String {
    if query.is_empty() {
        if focused { "|".into() } else { placeholder.into() }
    } else if focused {
        format!("{query}|")
    } else {
        query.to_string()
    }
}

/// Queries and resources [refresh_stock_market] uses.
#[derive(bevy::ecs::system::SystemParam)]
pub struct StockUi<'w, 's> {
    snapshot: Res<'w, SimSnapshot>,
    state: ResMut<'w, StockMarketState>,
    focus: Res<'w, SearchFocus>,
    prefs: Res<'w, GoodPrefs>,
    mode: Res<'w, State<crate::AppMode>>,
    charts: Option<Res<'w, StockCharts>>,
    images: ResMut<'w, Assets<Image>>,
    bridge: ResMut<'w, crate::sim_bridge::ThreadedSim>,
    roots: Query<'w, 's, Entity, With<StockRoot>>,
    texts: Query<'w, 's, (&'static StockText, &'static mut Text, &'static mut Node, &'static mut TextColor), (Without<StockHolderRow>, Without<StockHolderHeader>)>,
    rows: Query<'w, 's, (&'static StockRowMark, &'static mut Node, &'static mut BackgroundColor, &'static mut UiAction, &'static ChildOf), (Without<StockText>, Without<StockHolderRow>, Without<StockHolderHeader>)>,
    holder_rows: Query<'w, 's, (&'static StockHolderRow, &'static mut Node, &'static mut UiAction), (Without<StockRowMark>, Without<StockText>, Without<StockHolderHeader>)>,
    holder_header: Query<'w, 's, &'static mut Node, (With<StockHolderHeader>, Without<StockHolderRow>, Without<StockRowMark>, Without<StockText>)>,
    stars: Query<'w, 's, (&'static UiAction, &'static mut Node), (Without<StockRowMark>, Without<StockText>, With<Button>, Without<StockHolderRow>, Without<StockHolderHeader>)>,
    headers: Query<'w, 's, (&'static UiAction, &'static mut BackgroundColor), (Without<StockRowMark>, Without<StockText>, Without<StockHolderRow>)>,
    crumbs: Query<'w, 's, &'static mut Visibility, With<crate::CrumbBar>>,
    detail_bar: Query<'w, 's, &'static mut Visibility, (With<crate::DetailBar>, Without<crate::CrumbBar>)>,
}

/// # Strip Text
///
/// Text and color of header strip item [i]; [shown] firms match the filters.
fn strip_text(s: &crate::stock_data::StockScreenSnapshot, i: usize, shown: usize) -> (String, u32) {
    match i {
        0 => (fmt_price(s.index), INK),
        1 => {
            let tint = match s.index_change {
                Some(c) if c > 0.0 => 0x3E6B3A,
                Some(c) if c < 0.0 => TERRACOTTA,
                _ => INK,
            };
            (fmt_change(s.index_change), tint)
        }
        2 => (format!("{:.0}", s.volume), INK),
        _ => (format!("{} of {}", shown, s.rows.len()), INK),
    }
}

/// # Refresh Stock Market
///
/// Tells the sim thread whether the screen is watching, spawns the screen
/// while it is open and despawns it when it closes, and updates its text,
/// rows, and charts in place when the day, sorting, filters, favorites, or
/// selection changes.
pub fn refresh_stock_market(mut commands: Commands, mut ui: StockUi, mut mem: ResMut<StockMemory>) {
    let playing = *ui.mode.get() == crate::AppMode::Playing;
    if !playing && ui.state.open {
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
    let _ = &ui.crumbs;
    if open != mem.watching {
        ui.bridge.send(SimCommand::WatchStock(open));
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
    let Some(s) = ui.snapshot.stock.as_ref() else { return };
    let key = DrawnKey {
        day: ui.snapshot.day,
        selected: ui.state.selected,
        sort: (ui.state.sort_col, ui.state.sort_asc),
        filter: ui.state.filter.clone(),
        focus: ui.focus.0,
        favorites: ui.prefs.favorites.clone(),
        rows: s.rows.len(),
        commands: ui.snapshot.commands_applied,
        unlisted_open: ui.state.unlisted_open,
        overview: ui.state.overview,
    };
    if mem.drawn.as_ref() == Some(&key) {
        return;
    }
    mem.drawn = Some(key);

    // The Overview tab draws itself; only the shared header changes here.
    if ui.state.overview {
        let shown = visible_rows(&s.rows, &ui.state, &ui.prefs.favorites).len();
        for (kind, mut text, _, mut color) in ui.texts.iter_mut() {
            if let StockText::Strip(i) = *kind {
                let (out, tint) = strip_text(s, i, shown);
                set_text(&mut text, &out);
                if color.0 != hex(tint) {
                    color.0 = hex(tint);
                }
            }
        }
        for (action, mut bg) in ui.headers.iter_mut() {
            if let UiAction::StockTab(is_overview) = *action {
                let want = hex(if is_overview { ACTIVE } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
        }
        return;
    }

    let lines = listing_lines(&s.rows, &ui.state, &ui.prefs.favorites);
    // Firms matching the filters, including those in a collapsed section.
    let shown_firms: usize = lines.iter().map(|l| match l {
        ListingLine::Section(_, n) => *n,
        ListingLine::Row(_) => 0,
    }).sum();
    let selected = ui.state.selected.filter(|f| s.rows.iter().any(|r| r.firm == *f));

    // Row pool: show the visible rows, hide the rest.
    // Add pooled rows when the sections and firms outgrow the pool, so the
    // Unlisted heading and every firm stay reachable.
    let pool = ui.rows.iter().count();
    if lines.len() > pool {
        if let Some((_, _, _, _, parent)) = ui.rows.iter().next() {
            let parent = parent.parent();
            commands.entity(parent).with_children(|list| {
                for i in pool..lines.len() {
                    spawn_listing_row(list, i);
                }
            });
            // Fill the new rows on the next frame.
            mem.drawn = None;
        }
    }
    for (row, mut node, mut bg, mut action, _) in ui.rows.iter_mut() {
        let i = row.0;
        match lines.get(i) {
            Some(ListingLine::Row(r)) => {
                node.display = Display::Flex;
                let want = hex(if selected == Some(r.firm) { SELECTED } else if i % 2 == 0 { CREAM } else { ROW_ALT });
                if bg.0 != want {
                    bg.0 = want;
                }
                let want_action = UiAction::StockFirm(r.firm);
                if *action != want_action {
                    *action = want_action;
                }
            }
            Some(ListingLine::Section(_, _)) => {
                node.display = Display::Flex;
                let want = hex(PAPER_SHADE);
                if bg.0 != want {
                    bg.0 = want;
                }
                let want_action = if matches!(lines.get(i), Some(ListingLine::Section("Unlisted", _))) {
                    UiAction::StockToggleUnlisted
                } else {
                    UiAction::StockRow(i)
                };
                if *action != want_action {
                    *action = want_action;
                }
            }
            None => node.display = Display::None,
        }
    }
    for (action, mut node) in ui.stars.iter_mut() {
        if let UiAction::StockStarSlot(i) = *action {
            let want = if lines.get(i).and_then(line_row).is_some() { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        }
    }

    let selected_row_holders = selected.and_then(|f| s.rows.iter().find(|r| r.firm == f)).map_or(0, |r| r.holders.len());
    let selected_holders: Vec<crate::stock_data::StockHolder> = selected
        .and_then(|f| s.rows.iter().find(|r| r.firm == f))
        .map(|r| r.holders.clone())
        .unwrap_or_default();
    for (h, mut node, mut action) in ui.holder_rows.iter_mut() {
        let holder = selected_holders.get(h.0);
        let want = if h.0 < selected_row_holders { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
        // A holder opens its details; the treasury row opens nothing.
        let want_action = match holder.and_then(|h| h.actor) {
            Some(actor) => UiAction::StockHolder(holder_key(actor)),
            None => UiAction::StockHolderSlot(h.0),
        };
        if *action != want_action {
            *action = want_action;
        }
    }
    for mut node in ui.holder_header.iter_mut() {
        let want = if selected_row_holders > 0 { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }

    let selected_row = selected.and_then(|f| s.rows.iter().find(|r| r.firm == f));
    let series = selected.and_then(|f| s.history.get(&f).cloned()).unwrap_or_default();
    let (price_chart, price_bounds) = draw_price(&series);
    let (volume_chart, volume_bounds) = draw_volume(&series);
    if let Some(mut img) = ui.images.get_mut(&charts.price) {
        *img = price_chart.image();
    }
    if let Some(mut img) = ui.images.get_mut(&charts.volume) {
        *img = volume_chart.image();
    }

    let focused = ui.focus.0 == SearchTarget::Stock;
    let filter = &ui.state.filter;
    for (kind, mut text, mut node, mut color) in ui.texts.iter_mut() {
        let mut shown: Option<Display> = None;
        let mut tint = INK;
        let out: String = match *kind {
            StockText::Strip(i) => {
                let (out, t) = strip_text(s, i, shown_firms);
                tint = t;
                out
            }
            StockText::Search => {
                tint = if filter.search.is_empty() && !focused { MUTED } else { INK };
                search_text(&filter.search, focused, "click to type a firm name")
            }
            StockText::Filter(i) => match i {
                0 => if filter.held_by_me { "[x] Held by me".into() } else { "[ ] Held by me".into() },
                1 => if filter.favorites_only { "[x] Favorites".into() } else { "[ ] Favorites".into() },
                2 => format!("Owner: {}", filter.owner_type.as_deref().unwrap_or("all")),
                3 => format!("Sector: {}", filter.sector.as_deref().unwrap_or("all")),
                4 => if filter.min_market_cap > 0.0 { format!("Min cap: {}", fmt_price(filter.min_market_cap)) } else { "Min cap: any".into() },
                _ => if filter.min_yield > 0.0 { format!("Min yield: {:.0}%", filter.min_yield * 100.0) } else { "Min yield: any".into() },
            },
            StockText::Header(i) => {
                let (title, col, _, _) = COLUMNS[i];
                format!("{title}{}", sort_indicator(ui.state.sort_col == col, ui.state.sort_asc))
            }
            StockText::Star(i) => match lines.get(i).and_then(line_row) {
                Some(r) => if ui.prefs.favorites.contains(&r.share_good) { "*".into() } else { "-".into() },
                None => String::new(),
            },
            StockText::Cell(i, c) => match lines.get(i) {
                Some(ListingLine::Section(title, n)) => {
                    if c != 0 {
                        String::new()
                    } else if *title == "Unlisted" {
                        format!("{} {title} ({n})", if ui.state.unlisted_open { "-" } else { "+" })
                    } else {
                        format!("{title} ({n})")
                    }
                }
                Some(ListingLine::Row(r)) => match c {
                    0 => r.name.clone(),
                    1 => r.stage.map_or_else(|| "-".into(), |st| st.label().into()),
                    2 => fmt_price(r.price),
                    3 => {
                        tint = match r.change {
                            Some(ch) if ch > 0.0 => 0x3E6B3A,
                            Some(ch) if ch < 0.0 => TERRACOTTA,
                            _ => INK,
                        };
                        fmt_change(r.change)
                    }
                    4 => format!("{:.0}", r.shares_outstanding),
                    5 => r.owning_pops.to_string(),
                    6 => format!("{:.0} / {:.1}", r.volume, r.avg_volume),
                    7 => fmt_price(r.market_cap),
                    8 => fmt_percent(r.dividend_yield),
                    9 => r.pe.map_or_else(|| "-".into(), |p| format!("{p:.1}")),
                    _ => fmt_price(r.valuation),
                },
                None => String::new(),
            },
            StockText::Empty => {
                if s.rows.is_empty() {
                    "No firms have shares in this world.".into()
                } else if shown_firms == 0 {
                    "No listings match the search and filters.".into()
                } else {
                    String::new()
                }
            }
            StockText::SideTitle => selected_row.map(|r| format!("{} ({}, {})", r.name, r.owner_type, if r.sector.is_empty() { "no sector" } else { &r.sector })).unwrap_or_else(|| "Select a firm".into()),
            StockText::Depth => "Exchange not open: bids and asks appear once the stock exchange opens.".into(),
            StockText::HolderEmpty => match selected_row {
                Some(r) if r.holders.is_empty() => "No holders.".into(),
                Some(_) => String::new(),
                None => "Select a listing to see its price, volume, and holders.".into(),
            },
            StockText::HolderCell(i, c) => {
                let h = selected_holders.get(i);
                match h {
                    Some(h) => match c {
                        0 => format!("{}{}", if h.mine { "> " } else { "" }, h.name),
                        1 => h.kind.clone(),
                        2 => format!("{:.0}", h.units),
                        _ => if h.treasury {
                            let total = selected_row.map_or(0.0, |r| r.shares_outstanding) + h.units;
                            if total > 0.0 { format!("{:.1}% of all", h.units / total * 100.0) } else { "-".into() }
                        } else {
                            format!("{:.1}%", h.fraction * 100.0)
                        },
                    },
                    None => String::new(),
                }
            }
            StockText::ShareCheck => match selected_row {
                Some(r) => {
                    let held: f64 = r.holders.iter().filter(|h| !h.treasury).map(|h| h.units).sum();
                    let stage_str = r.stage.map_or_else(|| "Unlisted".into(), |st| format!("Stage {} (upkeep {:.2}/d, fulfillment {:.0}%)", st.label(), r.upkeep_coin, r.registry_fulfillment * 100.0));
                    format!(
                        "Outstanding {:.0} = held by holders {:.0}. Treasury {:.0} is not outstanding. {} · Retained {:.0}% · Float {:.0}. Click a holder to open its details.",
                        r.shares_outstanding, held, r.treasury, stage_str, r.retained_percent * 100.0, r.float_shares
                    )
                }
                None => String::new(),
            }
            StockText::PriceTitle => selected_row.map(|r| format!("{}: share price over {} days", r.name, series.len())).unwrap_or_else(|| "Share price".into()),
            StockText::VolumeTitle => selected_row.map(|r| format!("{}: shares traded", r.name)).unwrap_or_else(|| "Shares traded".into()),
            StockText::PriceY(k) => fmt_price(price_bounds.1 - (price_bounds.1 - price_bounds.0) * k as f64 / 4.0),
            StockText::VolumeY(k) => format!("{:.0}", volume_bounds.1 - (volume_bounds.1 - volume_bounds.0) * k as f64 / 4.0),
            StockText::PriceX(k) | StockText::VolumeX(k) => {
                if series.is_empty() {
                    String::new()
                } else {
                    let n = series.len();
                    let i = match k { 0 => 0, 1 => (n - 1) / 2, _ => n - 1 };
                    let text = format!("Day {}", series[i].day);
                    let (l, r, _, _) = M;
                    let x = slot_center(i, n, l + 4.0, CHART_W as f32 - r - 4.0);
                    let approx_w = text.len() as f32 * 6.2;
                    let lx = if k == 0 { x - 4.0 } else if i == n - 1 { x - approx_w + 4.0 } else { x - approx_w / 2.0 };
                    node.left = px(lx.clamp(0.0, CHART_W as f32 - approx_w));
                    text
                }
            }
            StockText::PortfolioTitle => {
                let total: f64 = s.portfolio.iter().map(|p| p.value).sum();
                format!("Your portfolio: {} holdings, worth {}", s.portfolio.len(), fmt_price(total))
            }
            StockText::Portfolio(i) => {
                let p = s.portfolio.get(i);
                shown = Some(if p.is_some() { Display::Flex } else { Display::None });
                match p {
                    Some(p) => format!("{}   held by {}   {:.0} shares   worth {}   {:.1}% of holders", p.name, p.holder.to_lowercase(), p.units, fmt_price(p.value), p.fraction * 100.0),
                    None if i == 0 && s.portfolio.is_empty() => {
                        shown = Some(Display::Flex);
                        "Your owner pop and firm hold no shares.".into()
                    }
                    None => String::new(),
                }
            }
        };
        set_text(&mut text, &out);
        if color.0 != hex(tint) {
            color.0 = hex(tint);
        }
        if let Some(d) = shown {
            if node.display != d {
                node.display = d;
            }
        }
    }
    // Highlight the active sort header and active filters.
    for (action, mut bg) in ui.headers.iter_mut() {
        let want = match *action {
            UiAction::StockSort(col) => Some(ui.state.sort_col == col),
            UiAction::StockToggleMine => Some(filter.held_by_me),
            UiAction::StockToggleFavorites => Some(filter.favorites_only),
            UiAction::StockCycleOwner => Some(filter.owner_type.is_some()),
            UiAction::StockCycleSector => Some(filter.sector.is_some()),
            UiAction::StockCycleCap => Some(filter.min_market_cap > 0.0),
            UiAction::StockCycleYield => Some(filter.min_yield > 0.0),
            UiAction::StockTab(is_overview) => Some(is_overview == ui.state.overview),
            _ => None,
        };
        if let Some(on) = want {
            let want = hex(if on { ACTIVE } else { CREAM });
            if bg.0 != want {
                bg.0 = want;
            }
        }
    }
}

/// # Scroll Stock Market
///
/// Scrolls the listings, side panel, or portfolio under the pointer with
/// the wheel.
pub fn scroll_stock_market(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    state: Res<StockMarketState>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut scrolls: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform, &mut ScrollPosition), With<StockScroll>>,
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
    for (node, tf, mut scroll) in scrolls.iter_mut() {
        if cursor.is_some_and(|c| node.contains_point(*tf, c * node.inverse_scale_factor)) {
            let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
            scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
        }
    }
}

/// # Key Char
///
/// The character a key types in a search box, lowercase, if it types one.
fn key_char(code: KeyCode) -> Option<char> {
    use KeyCode::*;
    Some(match code {
        KeyA => 'a', KeyB => 'b', KeyC => 'c', KeyD => 'd', KeyE => 'e', KeyF => 'f', KeyG => 'g',
        KeyH => 'h', KeyI => 'i', KeyJ => 'j', KeyK => 'k', KeyL => 'l', KeyM => 'm', KeyN => 'n',
        KeyO => 'o', KeyP => 'p', KeyQ => 'q', KeyR => 'r', KeyS => 's', KeyT => 't', KeyU => 'u',
        KeyV => 'v', KeyW => 'w', KeyX => 'x', KeyY => 'y', KeyZ => 'z', Space => ' ', Minus => '-',
        Digit0 => '0', Digit1 => '1', Digit2 => '2', Digit3 => '3', Digit4 => '4',
        Digit5 => '5', Digit6 => '6', Digit7 => '7', Digit8 => '8', Digit9 => '9',
        _ => return None,
    })
}

/// # Type Search
///
/// Types into the focused Stock Market or Foreign Exchange search box.
/// Enter and Escape leave the box; Escape is handled with the other
/// shortcuts.
pub fn type_search(
    focus: Res<SearchFocus>,
    mut stock: ResMut<StockMarketState>,
    mut foreign: ResMut<crate::foreign_exchange::ForeignExchangeState>,
    keys: Res<ButtonInput<KeyCode>>,
    mut typed: MessageReader<bevy::input::keyboard::KeyboardInput>,
) {
    let target = match focus.0 {
        SearchTarget::Stock if stock.open => SearchTarget::Stock,
        SearchTarget::Foreign if foreign.open => SearchTarget::Foreign,
        _ => {
            typed.clear();
            return;
        }
    };
    let query = match target {
        SearchTarget::Stock => &mut stock.filter.search,
        _ => &mut foreign.filter.search,
    };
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
                if !ch.is_control() && query.len() < 40 {
                    query.push(ch);
                    saw_text = true;
                }
            }
        }
    }
    if keys.just_pressed(KeyCode::Backspace) {
        query.pop();
    }
    if saw_text {
        return;
    }
    for code in keys.get_just_pressed() {
        if let Some(ch) = key_char(*code) {
            if query.len() < 40 {
                query.push(ch);
            }
        }
    }
}

/// # Leave Search
///
/// Drops search focus when Enter is pressed in a search box.
pub fn leave_search(keys: Res<ButtonInput<KeyCode>>, mut focus: ResMut<SearchFocus>) {
    if focus.0 != SearchTarget::None && (keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter)) {
        focus.0 = SearchTarget::None;
    }
}


/// # Stock Tooltip
///
/// Shows the hover explanation of the listings column header under the
/// pointer while the Stock Market screen is open.
pub fn stock_tooltip(
    mut commands: Commands,
    state: Res<StockMarketState>,
    mode: Res<State<crate::AppMode>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    targets: Query<(&StockTip, &ComputedNode, &bevy::ui::UiGlobalTransform, Option<&bevy::ui::CalculatedClip>)>,
    mut tips: Query<(Entity, &mut Node, &ComputedNode, &Children), (With<StockTooltip>, Without<StockTip>)>,
    mut texts: Query<&mut Text, With<StockTooltipText>>,
) {
    let active = state.open && *mode.get() == crate::AppMode::Playing;
    if !active {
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
            // Hidden listings leave no hover explanations over the Overview.
            if state.overview != (tip.0 >= overview::OVERVIEW_TIP_BASE) {
                continue;
            }
            // UI geometry is physical; convert the cursor with the node's scale.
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
                StockTooltip,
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
            .with_child((label("", 13.0, INK), StockTooltipText));
        return;
    };
    let (Some(tip), Some(c), Some(w)) = (found, cursor, window) else {
        if node.display != Display::None {
            node.display = Display::None;
        }
        return;
    };
    let text = if tip >= overview::OVERVIEW_TIP_BASE {
        overview::OVERVIEW_TIPS.get(tip - overview::OVERVIEW_TIP_BASE).copied().unwrap_or("")
    } else {
        COLUMN_TIPS.get(tip).copied().unwrap_or("")
    };
    for child in children.iter() {
        if let Ok(mut t) = texts.get_mut(child) {
            set_text(&mut t, text);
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
    node.left = px(x.max(8.0));
    node.top = px(y.max(8.0));
    node.display = Display::Flex;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(firm: usize, name: &str, price: f64, cap: f64) -> StockRow {
        StockRow { firm, share_good: 10_000 + firm, name: name.into(), price, market_cap: cap, ..Default::default() }
    }

    #[test]
    fn visible_rows_filter_then_sort() {
        let rows = vec![row(1, "Bakery", 3.0, 30.0), row(2, "Mill", 5.0, 50.0), row(3, "bakery annex", 1.0, 10.0)];
        let fav = BTreeSet::new();
        let mut state = StockMarketState::default();
        let names: Vec<&str> = visible_rows(&rows, &state, &fav).iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Bakery", "bakery annex", "Mill"]);
        state.toggle_sort(StockSortCol::Price);
        let names: Vec<&str> = visible_rows(&rows, &state, &fav).iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Mill", "Bakery", "bakery annex"]);
        state.filter.search = "bak".into();
        let names: Vec<&str> = visible_rows(&rows, &state, &fav).iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Bakery", "bakery annex"]);
        state.clear_filters();
        assert!(state.filter.search.is_empty());
        state.cycle_cap();
        state.cycle_cap();
        assert_eq!(state.filter.min_market_cap, CAP_STEPS[2]);
        let names: Vec<&str> = visible_rows(&rows, &state, &fav).iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Mill"]);
    }

    #[test]
    fn owner_and_sector_filters_cycle_through_values_and_back_to_all() {
        let mut a = row(1, "A", 1.0, 1.0);
        a.owner_type = "Standard".into();
        a.sector = "bread".into();
        let mut b = row(2, "B", 1.0, 1.0);
        b.owner_type = "Player".into();
        let (owners, sectors) = distinct_values(&[a, b]);
        assert_eq!(owners, ["Player", "Standard"]);
        assert_eq!(sectors, ["bread"]);
        let mut state = StockMarketState::default();
        state.cycle_owner_type(&owners);
        assert_eq!(state.filter.owner_type.as_deref(), Some("Player"));
        state.cycle_owner_type(&owners);
        assert_eq!(state.filter.owner_type.as_deref(), Some("Standard"));
        state.cycle_owner_type(&owners);
        assert_eq!(state.filter.owner_type, None);
    }

    #[test]
    fn listing_lines_split_listed_and_unlisted_sections() {
        let mut a = row(1, "Bakery", 3.0, 30.0);
        a.listed = true;
        let b = row(2, "Mill", 5.0, 50.0);
        let mut c = row(3, "Brewery", 1.0, 10.0);
        c.listed = true;
        let rows = vec![a, b, c];
        let mut state = StockMarketState::default();
        state.unlisted_open = true;
        let fav = BTreeSet::new();
        let lines = listing_lines(&rows, &state, &fav);
        let labels: Vec<String> = lines
            .iter()
            .map(|l| match l {
                ListingLine::Section(t, n) => format!("{t} {n}"),
                ListingLine::Row(r) => r.name.clone(),
            })
            .collect();
        assert_eq!(labels, ["Listed 2", "Bakery", "Brewery", "Unlisted 1", "Mill"]);
        let mut only_unlisted = StockMarketState::default();
        only_unlisted.unlisted_open = true;
        only_unlisted.filter.search = "mill".into();
        let lines = listing_lines(&rows, &only_unlisted, &fav);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], ListingLine::Section("Unlisted", 1));
    }

    #[test]
    fn unlisted_starts_collapsed_and_keeps_its_state_across_reopening() {
        let mut a = row(1, "Bakery", 3.0, 30.0);
        a.listed = true;
        let b = row(2, "Mill", 5.0, 50.0);
        let c = row(3, "Brewery", 1.0, 10.0);
        let rows = vec![a.clone(), b.clone(), c];
        let fav = BTreeSet::new();
        let mut state = StockMarketState::default();
        assert!(!state.unlisted_open);
        assert!(!state.overview);
        state.open_screen();
        assert_eq!(
            listing_lines(&rows, &state, &fav),
            [ListingLine::Section("Listed", 1), ListingLine::Row(&rows[0]), ListingLine::Section("Unlisted", 2)]
        );
        state.unlisted_open = true;
        state.close();
        state.open_screen();
        assert!(state.unlisted_open);
        assert_eq!(listing_lines(&rows, &state, &fav).len(), 5);
        state.unlisted_open = false;
        // A search still shows the collapsed heading and its count.
        state.filter.search = "mill".into();
        assert_eq!(listing_lines(&rows, &state, &fav), [ListingLine::Section("Unlisted", 1)]);
        // Picking a ranked firm opens Listings and clears a filter hiding it.
        state.overview = true;
        state.select_from_overview(&a, &fav);
        assert!(!state.overview);
        assert_eq!(state.selected, Some(1));
        assert!(state.filter.search.is_empty());
        assert!(!state.unlisted_open);
    }
}
