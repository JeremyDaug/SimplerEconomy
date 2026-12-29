//! # Shared Frame
//!
//! The collapsible tabular left detail bar (selected good or sector), and
//! the bottom bar: a steady news-style scrolling market ticker in a fixed
//! alphabetical order with fixed-width pills, and the right-side favorites
//! table.

use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::lens::{good_color, GoodPrefs, HiddenGoods, SelectedGood, OVERRIDE_SWATCHES};
use crate::lens_ui::{quote_of, trend_text};
use crate::palette::{hex, CREAM, INK, PAPER_SHADE, SAGE};
use crate::sim_bridge::{ActorCounts, GoodQuote, Sector, SimSnapshot, ROLLING_WINDOW_DAYS};
use crate::{AppMode, DetailBar, DetailBody, FavoritesZone, HiddenGoodsPopout, Selection, TickerTrack, TickerViewport, UiAction, View};

const UP: u32 = 0x2E7D32;
const DOWN: u32 = 0xB3261E;
const MUTED: u32 = 0x5E5952;

/// Pixels per second the ticker scrolls.
pub const TICKER_SPEED: f32 = 55.0;

/// Fixed width of every bottom ticker pill, so changing digits never
/// shift neighboring pills.
pub const TICKER_PILL_WIDTH: f32 = 343.0;
/// Gap between ticker pills (matches the track's `column_gap`).
pub const TICKER_GAP: f32 = 22.0;

const TICKER_SWATCH: f32 = 10.0;
const TICKER_NAME_W: f32 = 150.0;
const TICKER_PRICE_W: f32 = 70.0;
const TICKER_TREND_W: f32 = 84.0;
/// Height of the bottom ticker bar.
pub const BOTTOM_BAR_HEIGHT: f32 = 48.0;
/// Width of the lower-right Hidden Goods corner button, which fills the
/// corner where the bottom ticker meets the right-side favorites bar.
pub const HIDDEN_CORNER_WIDTH: f32 = 120.0;
/// Width of the Hidden Goods pop-out.
pub const HIDDEN_POPOUT_WIDTH: f32 = 280.0;

/// Longest gap between two right-clicks on the same ticker pill that
/// still counts as a double right-click.
pub const DOUBLE_RIGHT_CLICK_SECS: f64 = 0.4;

/// # Ticker Right Clicks
///
/// Remembers the last right-clicked ticker good and when, so a second
/// right-click on the same good within [DOUBLE_RIGHT_CLICK_SECS] hides it.
#[derive(Resource, Default, Debug)]
pub struct TickerRightClicks {
    last: Option<(usize, f64)>,
}

impl TickerRightClicks {
    /// Records a right-click on `good` at `now` seconds. Returns true when
    /// it completes a double right-click (same good, within the window).
    pub fn click(&mut self, good: usize, now: f64) -> bool {
        let double = matches!(self.last, Some((g, t)) if g == good && now - t <= DOUBLE_RIGHT_CLICK_SECS && now >= t);
        // A completed double click starts over, so a third click is a new first.
        self.last = if double { None } else { Some((good, now)) };
        double
    }
}

/// Longest gap between two left-clicks on the same good that still
/// counts as a double left-click.
pub const DOUBLE_LEFT_CLICK_SECS: f64 = 0.4;

/// # Good Left Clicks
///
/// Remembers the last left-clicked good (ticker pill, favorite row, or
/// lens flock) and when, so a second left-click on the same good within
/// [DOUBLE_LEFT_CLICK_SECS] opens Expanded Good Details.
#[derive(Resource, Default, Debug)]
pub struct GoodLeftClicks {
    last: Option<(usize, f64)>,
}

impl GoodLeftClicks {
    /// Records a left-click on `good` at `now` seconds. Returns true when
    /// it completes a double left-click (same good, within the window).
    pub fn click(&mut self, good: usize, now: f64) -> bool {
        let double = matches!(self.last, Some((g, t)) if g == good && now - t <= DOUBLE_LEFT_CLICK_SECS && now >= t);
        // A completed double click starts over, so a third click is a new first.
        self.last = if double { None } else { Some((good, now)) };
        double
    }

    /// Forgets the last click, so the next click starts a new pair.
    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// Marks a bottom ticker pill (favorites rows are not ticker pills).
#[derive(Component)]
pub struct TickerPill;

/// Fixed column widths of the right-side favorites table.
const FAV_PRICE_W: f32 = 58.0;
const FAV_TREND_W: f32 = 80.0;
/// Width of the Good column: the panel minus its padding, left border, and the numeric columns.
const FAV_GOOD_W: f32 = crate::FAVORITES_WIDTH - 16.0 - 2.0 - FAV_PRICE_W - FAV_TREND_W;

/// Stable ticker order: alphabetical by name (case-insensitive), then by
/// good id. Independent of volume, so goods never swap slots between days.
pub fn ticker_order(goods: &[GoodQuote]) -> Vec<usize> {
    let mut items: Vec<(String, usize)> = goods.iter().map(|q| (q.name.to_lowercase(), q.good)).collect();
    items.sort();
    items.into_iter().map(|(_, g)| g).collect()
}

/// Width of one copy of the ticker: every pill is the same fixed width.
pub fn ticker_loop_width(pill_count: usize) -> f32 {
    pill_count as f32 * (TICKER_PILL_WIDTH + TICKER_GAP)
}

/// Goods of the persistent ticker order that are not hidden, in the same
/// order. Hidden goods keep their slot in `order`, so showing one again
/// puts it back exactly where it was.
pub fn visible_ticker_goods(order: &[usize], hidden: &HiddenGoods) -> Vec<usize> {
    order.iter().copied().filter(|g| !hidden.is_hidden(*g)).collect()
}

/// Pills in one copy of the tape, counted from the children actually on
/// the track (the tape holds two copies back to back). Using the track's
/// own count keeps the wrap seam right even on a frame where the snapshot
/// lists a different number of goods than the track currently shows.
pub fn track_copy_len(children: usize) -> usize {
    children / 2
}

/// # Persistent Ticker Order
///
/// The bottom ticker's good order for one world. Seeded alphabetically on
/// the first populated snapshot, then only ever appended to: a good that
/// trades for the first time later goes at the end, and a listed good is
/// never dropped. Existing pills therefore keep their exact slot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TickerOrder {
    /// Loaded example and world name this order belongs to.
    world: Option<(usize, String)>,
    /// Last day seen, to notice a world restarted back to day 0.
    last_day: u64,
    order: Vec<usize>,
}

impl TickerOrder {
    /// Updates the order from a snapshot and returns the goods to show.
    pub fn update(&mut self, snapshot: &SimSnapshot) -> &[usize] {
        let world = (snapshot.example, snapshot.example_name.clone());
        let restarted = snapshot.day == 0 || snapshot.day < self.last_day;
        if self.world.as_ref() != Some(&world) || restarted {
            self.order.clear();
        }
        self.world = Some(world);
        self.last_day = snapshot.day;
        if self.order.is_empty() {
            self.order = ticker_order(&snapshot.top_goods);
        } else {
            let fresh: Vec<GoodQuote> = snapshot.top_goods.iter().filter(|q| !self.order.contains(&q.good)).cloned().collect();
            // Several newcomers on one day join in alphabetical order, at the tail.
            self.order.extend(ticker_order(&fresh));
        }
        &self.order
    }

    pub fn goods(&self) -> &[usize] {
        &self.order
    }
}

fn label(text: impl Into<String>, size: f32, color: u32) -> impl Bundle {
    (
        Text::new(text),
        TextLayout::no_wrap(),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(hex(color)),
        bevy::picking::Pickable::IGNORE,
    )
}

fn trend_color(pct: f64) -> u32 {
    if pct > 0.05 {
        UP
    } else if pct < -0.05 {
        DOWN
    } else {
        INK
    }
}

/// Color of a good's name badge: the override, else its flock color.
pub fn badge_color(prefs: &GoodPrefs, good: usize) -> u32 {
    prefs.colors.get(&good).copied().unwrap_or_else(|| good_color(good))
}

fn small_button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, bg: u32, width: f32) {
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
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(bg)),
    ))
    .with_child(label(text, 14.0, INK));
}

/// Column of the Market Lens right-panel collective goods table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarketSortCol {
    #[default]
    Name,
    Price,
    Supply,
    Demand,
    Volume,
}

/// Width (logical px) of the left detail sidebar on most views.
pub const DETAIL_BAR_W: f32 = 380.0;
/// Width (logical px) of the left detail sidebar while it shows the
/// five-column Market Goods table, so the full Supply / Demand / Volume
/// headers (with sort arrow) and the longest good names fit unclipped.
pub const MARKET_GOODS_BAR_W: f32 = 440.0;

/// Sort and Avg/Daily mode state for the Market Lens right-panel goods table.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarketGoodsTableState {
    pub sort_col: MarketSortCol,
    pub sort_asc: bool,
    /// False = 10-day rolling averages; True = daily spot values.
    pub use_daily: bool,
}

impl Default for MarketGoodsTableState {
    fn default() -> Self {
        Self {
            sort_col: MarketSortCol::Name,
            sort_asc: true,
            use_daily: false,
        }
    }
}

impl MarketGoodsTableState {
    /// Click on a column header: toggles direction if already sorted by
    /// `col`, otherwise sorts ascending for Name and descending for numbers.
    pub fn toggle_sort(&mut self, col: MarketSortCol) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = col;
            self.sort_asc = matches!(col, MarketSortCol::Name);
        }
    }

    pub fn toggle_mode(&mut self) {
        self.use_daily = !self.use_daily;
    }

    pub fn price_of(&self, q: &GoodQuote) -> f64 {
        if self.use_daily { q.price } else { q.rolling_price }
    }

    pub fn supply_of(&self, q: &GoodQuote) -> f64 {
        if self.use_daily { q.offered } else { q.rolling_offered }
    }

    pub fn demand_of(&self, q: &GoodQuote) -> f64 {
        if self.use_daily { q.sought } else { q.rolling_sought }
    }

    pub fn volume_of(&self, q: &GoodQuote) -> f64 {
        if self.use_daily { q.volume } else { q.rolling_volume }
    }

    /// Returns `quotes` sorted by the active column and direction,
    /// breaking ties alphabetically by good name.
    pub fn sorted_quotes<'a>(&self, quotes: &'a [GoodQuote]) -> Vec<&'a GoodQuote> {
        let mut out: Vec<&'a GoodQuote> = quotes.iter().collect();
        out.sort_by(|a, b| {
            let ord = match self.sort_col {
                MarketSortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                MarketSortCol::Price => self.price_of(a).total_cmp(&self.price_of(b)),
                MarketSortCol::Supply => self.supply_of(a).total_cmp(&self.supply_of(b)),
                MarketSortCol::Demand => self.demand_of(a).total_cmp(&self.demand_of(b)),
                MarketSortCol::Volume => self.volume_of(a).total_cmp(&self.volume_of(b)),
            };
            let directed = if self.sort_asc { ord } else { ord.reverse() };
            directed.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.good.cmp(&b.good))
        });
        out
    }
}

/// Collapse state of all view legends (all start collapsed by default).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LegendState {
    pub market_open: bool,
    pub actors_open: bool,
}

/// Left edge (logical px) for the bottom-left collapsible legend box:
/// sits to the right of the left detail sidebar when open, or at the
/// bottom-left corner when hidden, always above the ticker.
pub fn legend_left(detail_open: bool) -> f32 {
    legend_left_for(detail_open, DETAIL_BAR_W)
}

/// Like legend_left, for a left detail sidebar of the given width in px.
pub fn legend_left_for(detail_open: bool, bar_width: f32) -> f32 {
    if detail_open { 12.0 + bar_width + 10.0 } else { 12.0 }
}

/// Marks the collapsible Market Lens legend container.
#[derive(Component)]
pub struct MarketLegendBox;

/// Marks the collapsible Market Lens legend body.
#[derive(Component)]
pub struct MarketLegendBody;

/// Marks the Market Lens legend toggle label.
#[derive(Component)]
pub struct MarketLegendToggleLabel;

/// What the detail bar shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DetailKey {
    None,
    /// Market Lens collective goods table (hidden when a specific good is selected).
    MarketGoods(Vec<usize>, MarketGoodsTableState),
    Good(usize),
    Sector(Sector),
    /// Actor overview scoped to one or more categories.
    ActorOverview(crate::actor_summary::ActorFilter),
    /// One actor's details.
    Actor(crate::sim_bridge::ActorKey),
}

/// Marks a text (or swatch) that shows one live value, updated in place.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailCell {
    SpotPrice,
    RollingPrice,
    Trend,
    DayChange,
    MarketTrend,
    RollingVolume,
    SpotVolume,
    MarketShare,
    RollingProduction,
    Production,
    Consumption,
    Stock,
    OfferedSought,
    /// Buyers (false) or sellers (true) of actor kind index.
    Participants(usize, bool),
    /// Market Lens collective goods table live values (updated in place).
    MarketPrice(usize),
    MarketSupply(usize),
    MarketDemand(usize),
    MarketVolume(usize),
    SectorLine(usize),
    PinLabel,
    PinButton,
    /// Label of the Hide / Show button.
    HideLabel,
    /// The Hide / Show button itself (background shows hidden state).
    HideButton,
    Swatch(Option<u32>),
}

/// A ticker or favorites pill for one good.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PillGood(pub usize);

/// Which part of a pill a child is.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillPart {
    Swatch,
    Name,
    Price,
    Trend,
}

fn actor_counts(q: &GoodQuote) -> [ActorCounts; 6] {
    let all = ActorCounts { buyers: q.buyers(), sellers: q.sellers() };
    [q.pops, q.firms, q.government, q.institutions, q.foreign, all]
}

/// Text and color of one detail cell.
fn cell_value(cell: DetailCell, q: Option<&GoodQuote>, snapshot: &SimSnapshot, sector: Option<Sector>, prefs: &GoodPrefs) -> (String, u32) {
    if let DetailCell::SectorLine(i) = cell {
        let Some(sector) = sector else { return (String::new(), INK) };
        let sum = snapshot.sector(sector);
        return match sum.lines.get(i) {
            Some(line) => match line.split_once(": ") {
                Some((_, v)) => (v.to_string(), INK),
                None => (String::new(), INK),
            },
            None => (String::new(), INK),
        };
    }
    let Some(q) = q else { return (String::new(), INK) };
    let cur = &snapshot.currency_name;
    match cell {
        DetailCell::SpotPrice => (format!("{:.3} {cur}", q.price), INK),
        DetailCell::RollingPrice => (format!("{:.3} {cur}", q.rolling_price), INK),
        DetailCell::Trend => (trend_text(q.trend_pct), trend_color(q.trend_pct)),
        DetailCell::DayChange => (format!("{:+.3}", q.change), trend_color(q.change)),
        DetailCell::MarketTrend => (format!("{:+.2}% / day", q.price_trend * 100.0), trend_color(q.price_trend)),
        DetailCell::RollingVolume => (format!("{:.1}", q.rolling_volume), INK),
        DetailCell::SpotVolume => (format!("{:.1}", q.volume), INK),
        DetailCell::MarketShare => (format!("{:.1}%", q.market_share), INK),
        DetailCell::RollingProduction => (format!("{:.1}", q.rolling_production), INK),
        DetailCell::Production => (format!("{:.1}", q.production), INK),
        DetailCell::Consumption => (format!("{:.1}", q.consumption), INK),
        DetailCell::Stock => (format!("{:.1}", q.stock), INK),
        DetailCell::OfferedSought => (format!("{:.1} / {:.1}", q.offered, q.sought), INK),
        DetailCell::Participants(k, sellers) => {
            let c = actor_counts(q)[k.min(5)];
            ((if sellers { c.sellers } else { c.buyers }).to_string(), INK)
        }
        DetailCell::PinLabel => (if prefs.favorites.contains(&q.good) { "Unpin favorite" } else { "Pin favorite" }.into(), INK),
        DetailCell::SectorLine(_) | DetailCell::PinButton | DetailCell::Swatch(_) | DetailCell::HideLabel | DetailCell::HideButton | DetailCell::MarketPrice(_) | DetailCell::MarketSupply(_) | DetailCell::MarketDemand(_) | DetailCell::MarketVolume(_) => (String::new(), INK),
    }
}

/// A table whose value cells carry [DetailCell] tags so they update in place.
fn live_table(p: &mut ChildSpawnerCommands, title: &str, header: Option<&[&str]>, rows: &[Vec<(String, Option<DetailCell>)>]) {
    p.spawn(label(title, 15.0, INK));
    p.spawn((
        Node { flex_direction: FlexDirection::Column, border: UiRect::all(px(1)), width: percent(100), ..default() },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|t| {
        let cols = rows.first().map(|r| r.len()).unwrap_or(2);
        let mut all: Vec<(Vec<(String, Option<DetailCell>)>, bool)> = Vec::new();
        if let Some(h) = header {
            all.push((h.iter().map(|s| (s.to_string(), None)).collect(), true));
        }
        for r in rows {
            all.push((r.clone(), false));
        }
        for (i, (cells, is_header)) in all.into_iter().enumerate() {
            t.spawn((
                Node { width: percent(100), border: UiRect::bottom(px(1)), ..default() },
                BorderColor::all(hex(PAPER_SHADE)),
                BackgroundColor(hex(if is_header { PAPER_SHADE } else if i % 2 == 0 { CREAM } else { 0xEFE8D8 })),
            ))
            .with_children(|row| {
                let n = cells.len().max(1);
                for (c, (text, tag)) in cells.into_iter().enumerate() {
                    let numeric = c > 0 && n >= 2;
                    let denom = (cols as f32 - 1.0).max(1.0);
                    let mut e = row.spawn(Node {
                        width: percent(if c == 0 { 100.0 / cols as f32 + 8.0 } else { 92.0 / denom - 8.0 / denom }),
                        padding: UiRect::axes(px(6), px(3)),
                        justify_content: if numeric { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
                        ..default()
                    });
                    e.with_children(|cc| {
                        let mut t = cc.spawn(label(text, 13.0, INK));
                        if let Some(tag) = tag {
                            t.insert(tag);
                        }
                    });
                }
            });
        }
    });
}

fn build_good_detail(p: &mut ChildSpawnerCommands, good: usize, prefs: &GoodPrefs, on_market_lens: bool) {
    let fav = prefs.favorites.contains(&good);
    p.spawn(Node { column_gap: px(6), align_items: AlignItems::Center, ..default() }).with_children(|row| {
        row.spawn((
            Button,
            UiAction::ToggleFavorite(good),
            DetailCell::PinButton,
            Node {
                min_width: px(120),
                height: px(26),
                border: UiRect::all(px(1)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                padding: UiRect::horizontal(px(6)),
                ..default()
            },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(if fav { 0xF1DFA8 } else { CREAM })),
        ))
        .with_child((label(if fav { "Unpin favorite" } else { "Pin favorite" }, 14.0, INK), DetailCell::PinLabel));
        small_button(row, if on_market_lens { "< Goods" } else { "Close" }, UiAction::CloseGood, CREAM, if on_market_lens { 84.0 } else { 64.0 });
    });
    p.spawn(Node { column_gap: px(6), align_items: AlignItems::Center, ..default() }).with_children(|row| {
        small_button(row, "Expand Details", UiAction::ExpandGood, 0xF1DFA8, 130.0);
    });
    // Hide / Show: turns this good off (chart and ticker) or back on.
    p.spawn(Node { column_gap: px(6), align_items: AlignItems::Center, ..default() }).with_children(|row| {
        row.spawn((
            Button,
            UiAction::ToggleHidden(good),
            DetailCell::HideButton,
            Node {
                min_width: px(120),
                height: px(26),
                border: UiRect::all(px(1)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                padding: UiRect::horizontal(px(6)),
                ..default()
            },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(CREAM)),
        ))
        .with_child((label("Hide good", 14.0, INK), DetailCell::HideLabel));
    });
    p.spawn(label("Color override", 13.0, MUTED));
    p.spawn(Node { column_gap: px(6), align_items: AlignItems::Center, ..default() }).with_children(|row| {
        small_button(row, "Reset", UiAction::SetColor(good, None), CREAM, 52.0);
        for c in OVERRIDE_SWATCHES {
            let active = prefs.colors.get(&good) == Some(&c);
            row.spawn((
                Button,
                UiAction::SetColor(good, Some(c)),
                DetailCell::Swatch(Some(c)),
                Node { width: px(26), height: px(26), border: UiRect::all(px(if active { 3 } else { 1 })), ..default() },
                BorderColor::all(hex(INK)),
                BackgroundColor(hex(c)),
            ));
        }
    });
    let v = |name: String, c: DetailCell| vec![(name, None), (String::new(), Some(c))];
    live_table(
        p,
        "Pricing & Trend",
        None,
        &[
            v("Spot price".into(), DetailCell::SpotPrice),
            v(format!("{ROLLING_WINDOW_DAYS}d rolling price"), DetailCell::RollingPrice),
            v(format!("Multi-day trend ({ROLLING_WINDOW_DAYS}d)"), DetailCell::Trend),
            v("Day change".into(), DetailCell::DayChange),
            v("Market trend".into(), DetailCell::MarketTrend),
        ],
    );
    live_table(
        p,
        "Volume & Flow",
        None,
        &[
            v(format!("{ROLLING_WINDOW_DAYS}d rolling volume"), DetailCell::RollingVolume),
            v("Spot volume".into(), DetailCell::SpotVolume),
            v("Market share".into(), DetailCell::MarketShare),
            v(format!("{ROLLING_WINDOW_DAYS}d rolling production"), DetailCell::RollingProduction),
            v("Production today".into(), DetailCell::Production),
            v("Consumption today".into(), DetailCell::Consumption),
            v("Stock".into(), DetailCell::Stock),
            v("Offered / sought today".into(), DetailCell::OfferedSought),
        ],
    );
    let names = [("Pops", "points"), ("Firms", "bricks"), ("Government", "stars"), ("Institutions", "cylinders"), ("Foreign", "diamonds"), ("All", "")];
    let rows: Vec<Vec<(String, Option<DetailCell>)>> = names
        .iter()
        .enumerate()
        .map(|(k, (name, shape))| {
            let n = if shape.is_empty() { name.to_string() } else { format!("{name} ({shape})") };
            vec![(n, None), (String::new(), Some(DetailCell::Participants(k, false))), (String::new(), Some(DetailCell::Participants(k, true)))]
        })
        .collect();
    live_table(p, "Market Participants", Some(&["Actor (shape)", "Buyers", "Sellers"]), &rows);
}

fn build_sector_detail(p: &mut ChildSpawnerCommands, sector: Sector, snapshot: &SimSnapshot) {
    let sum = snapshot.sector(sector);
    let rows: Vec<Vec<(String, Option<DetailCell>)>> = sum
        .lines
        .iter()
        .enumerate()
        .map(|(i, line)| match line.split_once(": ") {
            Some((k, _)) => vec![(k.to_string(), None), (String::new(), Some(DetailCell::SectorLine(i)))],
            None => vec![(line.clone(), None), (String::new(), None)],
        })
        .collect();
    live_table(p, "Sector", Some(&["Metric", "Value"]), &rows);
    if sector == Sector::Market {
        p.spawn(label("Click Market again or use Open Market Lens.", 13.0, MUTED));
    }
}

/// The favorites zone, ticker track, and Hidden Goods pop-out.
#[derive(bevy::ecs::query::QueryFilter)]
pub struct FrameZones {
    zone: Or<(With<FavoritesZone>, With<TickerTrack>, With<HiddenGoodsPopout>)>,
    not_bar: Without<DetailBar>,
}

/// What the frame last built, so it rebuilds only on structural changes.
#[derive(Default)]
pub struct FrameMemory {
    detail: Option<(DetailKey, bool)>,
    favs: Option<Vec<usize>>,
    /// Pinned actors (by kind) and their names, as last built.
    pinned_actors: Option<Vec<(crate::sim_bridge::ActorKey, String)>>,
    favs_built: bool,
    ticker: Option<Vec<(usize, String)>>,
    /// Persistent per-world ticker order.
    order: TickerOrder,
    /// Hidden set the Hidden Goods pop-out was last built for, with names.
    hidden_box: Option<Vec<(usize, String)>>,
    /// Frames still to run after an input changed.
    settle: u8,
}

/// # Refresh Frame
///
/// Rebuilds the left detail bar only when the selection changes, and
/// updates its table cells in place as days pass, so its Pin, Close, and
/// color buttons are never despawned under the pointer. Favorites and
/// ticker pills are likewise rebuilt only when the set of goods changes.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
#[derive(bevy::ecs::system::SystemParam)]
pub struct ActorFrameInputs<'w, 's> {
    screen: Res<'w, crate::actor_summary::ActorSummaryState>,
    prefs: Res<'w, ActorPrefs>,
    cells: Query<'w, 's, (&'static ActorCell, &'static mut Text), Without<DetailCell>>,
    mode: Res<'w, State<AppMode>>,
    expanded: Res<'w, crate::good_details::ExpandedDetails>,
    market_table: Res<'w, MarketGoodsTableState>,
    goods_view: Res<'w, crate::lens::LensGoodsView>,
}

pub fn refresh_frame(
    mut commands: Commands,
    snapshot: Res<SimSnapshot>,
    selection: Res<Selection>,
    selected_good: Res<SelectedGood>,
    prefs: Res<GoodPrefs>,
    hidden: Res<HiddenGoods>,
    view: Res<View>,
    mut actors: ActorFrameInputs,
    bodies: Query<Entity, With<DetailBody>>,
    mut bars: Query<&mut Node, (With<DetailBar>, Without<FavoritesZone>, Without<HiddenGoodsPopout>)>,
    mut titles: Query<(&crate::UiText, &mut Text), (Without<DetailCell>, Without<ActorCell>)>,
    zones: Query<(Entity, Option<&Children>, &mut Node, Has<HiddenGoodsPopout>, Has<FavoritesZone>, Has<TickerTrack>), FrameZones>,
    mut cells: Query<(&DetailCell, &mut Text, Option<&mut TextColor>), (Without<crate::UiText>, Without<ActorCell>)>,
    mut cell_nodes: Query<(&DetailCell, &mut BackgroundColor, &mut Node), (Without<DetailBar>, Without<FavoritesZone>, Without<HiddenGoodsPopout>, Without<TickerTrack>)>,
    mut last: Local<FrameMemory>,
) {
    // Nothing this system shows changes unless one of its inputs does.
    // Rebuilds spawn children through commands, so run two more frames
    // after any change to fill the freshly spawned cells.
    let inputs_changed = snapshot.is_changed()
        || selection.is_changed()
        || selected_good.is_changed()
        || prefs.is_changed()
        || hidden.is_changed()
        || view.is_changed()
        || actors.mode.is_changed()
        || actors.expanded.is_changed()
        || actors.screen.is_changed()
        || actors.prefs.is_changed()
        || actors.market_table.is_changed()
        || actors.goods_view.is_changed();
    if inputs_changed {
        last.settle = 2;
    } else if last.settle > 0 {
        last.settle -= 1;
    } else {
        return;
    }
    let playing = *actors.mode.get() == AppMode::Playing;
    let key = if !playing {
        DetailKey::None
    } else if actors.screen.open {
        // Actor Summary: the left box holds the selected actor, else the
        // overview if asked for, else nothing.
        match actors.screen.selected.filter(|k| actor_node(&snapshot, *k).is_some()) {
            Some(k) => DetailKey::Actor(k),
            None if actors.screen.overview => DetailKey::ActorOverview(actors.screen.filter),
            None => DetailKey::None,
        }
    } else if let Some(g) = selected_good.0.filter(|g| quote_of(&snapshot, *g).is_some()) {
        DetailKey::Good(g)
    } else if *view == View::MarketLens {
        let ids: Vec<usize> = actors
            .market_table
            .sorted_quotes(actors.goods_view.quotes(&snapshot))
            .into_iter()
            .map(|q| q.good)
            .collect();
        DetailKey::MarketGoods(ids, *actors.market_table)
    } else if *view == View::HomeHex {
        match selection.sector {
            // Hub quadrants show category-scoped overviews of only those actors.
            Some(Sector::Firms) => DetailKey::ActorOverview(crate::actor_summary::ActorFilter::firms_only()),
            Some(Sector::Pops) => DetailKey::ActorOverview(crate::actor_summary::ActorFilter::pops_only()),
            Some(Sector::Government) => DetailKey::ActorOverview(crate::actor_summary::ActorFilter::gov_and_institutions()),
            other => other.map(DetailKey::Sector).unwrap_or(DetailKey::None),
        }
    } else {
        DetailKey::None
    };
    let show_lens_button = matches!(key, DetailKey::Sector(Sector::Market)) && *view == View::HomeHex;
    if last.detail.as_ref() != Some(&(key.clone(), show_lens_button)) {
        last.detail = Some((key.clone(), show_lens_button));
        for mut node in bars.iter_mut() {
            // Tucked away while Expanded Good Details has the canvas.
            node.display = if key == DetailKey::None || actors.expanded.is_open() { Display::None } else { Display::Flex };
        }
        for body in bodies.iter() {
            commands.entity(body).despawn_related::<Children>();
            commands.entity(body).with_children(|p| match &key {
                DetailKey::MarketGoods(_, table) => {
                    let quotes = table.sorted_quotes(actors.goods_view.quotes(&snapshot));
                    build_market_goods_table(p, &quotes, &prefs, *table);
                }
                DetailKey::Good(g) => build_good_detail(p, *g, &prefs, *view == View::MarketLens),
                DetailKey::Sector(sector) => build_sector_detail(p, *sector, &snapshot),
                DetailKey::ActorOverview(filter) => build_actor_overview(p, actors.screen.open, *filter),
                DetailKey::Actor(k) => build_actor_detail(p, *k, &snapshot, &actors.prefs, actors.screen.overview),
                DetailKey::None => {}
            });
        }
    }
    let want_top = px(crate::framing::CONTENT_TOP + if actors.screen.open { 96.0 } else { 10.0 });
    for mut node in bars.iter_mut() {
        let want = if key == DetailKey::None || actors.expanded.is_open() { Display::None } else { Display::Flex };
        if node.display != want {
            node.display = want;
        }
        if node.top != want_top {
            node.top = want_top;
        }
        // The five-column Market Goods table needs a wider sidebar.
        let want_w = px(if matches!(key, DetailKey::MarketGoods(_, _)) { MARKET_GOODS_BAR_W } else { DETAIL_BAR_W });
        if node.width != want_w {
            node.width = want_w;
        }
    }
    for (kind, mut t) in titles.iter_mut() {
        if *kind == crate::UiText::DetailTitle {
            let s = match &key {
                DetailKey::MarketGoods(_, _) => "Market Goods".to_string(),
                DetailKey::Good(g) => quote_of(&snapshot, *g).map(|q| q.name.clone()).unwrap_or_default(),
                DetailKey::Sector(s) => s.name().to_string(),
                DetailKey::ActorOverview(filter) => {
                    if filter.is_all() {
                        "Actor Overview".to_string()
                    } else if *filter == crate::actor_summary::ActorFilter::firms_only() {
                        "Industrial & Commercial Firms".to_string()
                    } else if *filter == crate::actor_summary::ActorFilter::pops_only() {
                        "Residential Pops".to_string()
                    } else if *filter == crate::actor_summary::ActorFilter::gov_and_institutions() {
                        "Government & Institutions".to_string()
                    } else {
                        format!("{} Overview", filter.label())
                    }
                }
                DetailKey::Actor(k) => actor_node(&snapshot, *k).map(|n| n.name.clone()).unwrap_or_default(),
                DetailKey::None => String::new(),
            };
            if t.0 != s {
                t.0 = s;
            }
        }
    }
    // Update detail values in place.
    let (good_q, sector) = match &key {
        DetailKey::Good(g) => (quote_of(&snapshot, *g), None),
        DetailKey::Sector(s) => (None, Some(*s)),
        DetailKey::None | DetailKey::MarketGoods(_, _) | DetailKey::ActorOverview(_) | DetailKey::Actor(_) => (None, None),
    };
    let table_state = *actors.market_table;
    for (cell, mut t, color) in cells.iter_mut() {
        let (s, c) = match *cell {
            DetailCell::MarketPrice(g) => (
                quote_of(&snapshot, g).map(|q| format!("{:.2}", table_state.price_of(q))).unwrap_or_default(),
                INK,
            ),
            DetailCell::MarketSupply(g) => (
                quote_of(&snapshot, g).map(|q| fmt_compact(table_state.supply_of(q))).unwrap_or_default(),
                INK,
            ),
            DetailCell::MarketDemand(g) => (
                quote_of(&snapshot, g).map(|q| fmt_compact(table_state.demand_of(q))).unwrap_or_default(),
                INK,
            ),
            DetailCell::MarketVolume(g) => (
                quote_of(&snapshot, g).map(|q| fmt_compact(table_state.volume_of(q))).unwrap_or_default(),
                INK,
            ),
            other => cell_value(other, good_q, &snapshot, sector, &prefs),
        };
        if t.0 != s {
            t.0 = s;
        }
        if let Some(mut color) = color {
            let want = hex(c);
            if color.0 != want {
                color.0 = want;
            }
        }
    }
    if let Some(q) = good_q {
        let fav = prefs.favorites.contains(&q.good);
        for (cell, mut bg, _) in cell_nodes.iter_mut() {
            if *cell == DetailCell::PinButton {
                let want = hex(if fav { 0xF1DFA8 } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
        }
        // Active swatch gets a thicker border.
        for (cell, _, mut node) in cell_nodes.iter_mut() {
            if let DetailCell::Swatch(Some(c)) = *cell {
                let active = prefs.colors.get(&q.good) == Some(&c);
                let want = UiRect::all(px(if active { 3 } else { 1 }));
                if node.border != want {
                    node.border = want;
                }
            }
        }
    }

    let selected_actor = match &key {
        DetailKey::Actor(k) => Some(*k),
        _ => None,
    };
    for (cell, mut t) in actors.cells.iter_mut() {
        let s = actor_cell_value(*cell, &snapshot, selected_actor, &actors.prefs);
        if t.0 != s {
            t.0 = s;
        }
    }

    // Hide / Show button reflects whether the selected good is hidden.
    if let DetailKey::Good(g) = &key {
        let off = hidden.is_hidden(*g);
        for (cell, mut t, _) in cells.iter_mut() {
            if *cell == DetailCell::HideLabel {
                let s = if off { "Show good" } else { "Hide good" };
                if t.0 != s {
                    t.0 = s.into();
                }
            }
        }
        for (cell, mut bg, _) in cell_nodes.iter_mut() {
            if *cell == DetailCell::HideButton {
                let want = hex(if off { PAPER_SHADE } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
        }
    }

    // Hidden Goods pop-out: rebuilt when the hidden set changes. Its
    // visibility and the corner button's count are set by `sync_popouts`.
    let hidden_list: Vec<(usize, String)> = hidden
        .goods
        .iter()
        .map(|g| (*g, quote_of(&snapshot, *g).map(|q| q.name.clone()).unwrap_or_else(|| format!("good {g}"))))
        .collect();
    let popouts: Vec<Entity> = zones.iter().filter(|(_, _, _, h, _, _)| *h).map(|(e, ..)| e).collect();
    for panel in popouts {
        if last.hidden_box.as_ref() != Some(&hidden_list) {
            commands.entity(panel).despawn_related::<Children>();
            commands.entity(panel).with_children(|p| build_hidden_popout(p, &hidden_list, &prefs));
        }
    }
    if last.hidden_box.as_ref() != Some(&hidden_list) {
        last.hidden_box = Some(hidden_list);
    }

    // Favorites: rebuild only when the pinned set (or which goods exist) changes.
    let pinned: Vec<GoodQuote> = snapshot
        .top_goods
        .iter()
        .chain(snapshot.auction_goods.iter())
        .filter(|q| prefs.favorites.contains(&q.good))
        .cloned()
        .collect();
    let favs: Vec<usize> = ticker_order(&pinned);
    let groups = pinned_actor_groups(&snapshot, &actors.prefs);
    let pinned_actors: Vec<(crate::sim_bridge::ActorKey, String)> = groups.iter().flat_map(|(_, ks)| ks.iter().map(|k| (*k, actor_node(&snapshot, *k).map(|n| n.name.clone()).unwrap_or_default()))).collect();
    if last.favs.as_ref() != Some(&favs)
        || last.pinned_actors.as_ref() != Some(&pinned_actors)
        || !last.favs_built
    {
        last.favs = Some(favs.clone());
        last.pinned_actors = Some(pinned_actors.clone());
        last.favs_built = true;
        let fav_zones: Vec<Entity> = zones.iter().filter(|(_, _, _, _, f, _)| *f).map(|(e, ..)| e).collect();
        for zone in fav_zones {
            commands.entity(zone).despawn_related::<Children>();
            commands.entity(zone).with_children(|p| {
                p.spawn(label("Favorites", 15.0, INK));
                favorites_header(p);
                if favs.is_empty() {
                    p.spawn(label("pin any good", 12.0, MUTED));
                }
                for (i, g) in favs.iter().enumerate() {
                    if let Some(q) = quote_of(&snapshot, *g) {
                        favorite_row(p, q, &prefs, i);
                    }
                }
                pinned_actor_rows(p, &snapshot, &groups);
            });
        }
    }

    // Ticker: persistent order (alphabetical seed, newcomers appended at the
    // end, nothing dropped); rebuild only when the listed goods change.
    let order: Vec<usize> = last.order.update(&snapshot).to_vec();
    // Hidden goods are left out of the tape but keep their slot in `order`.
    let visible = visible_ticker_goods(&order, &hidden);
    let listed: Vec<(usize, String)> = visible
        .iter()
        .map(|g| (*g, quote_of(&snapshot, *g).map(|q| q.name.clone()).unwrap_or_else(|| format!("good {g}"))))
        .collect();
    if last.ticker.as_ref() != Some(&listed) {
        last.ticker = Some(listed.clone());
        let track_ids: Vec<Entity> = zones.iter().filter(|(_, _, _, _, _, t)| *t).map(|(e, ..)| e).collect();
        for track in track_ids {
            commands.entity(track).despawn_related::<Children>();
            commands.entity(track).with_children(|p| {
                if listed.is_empty() {
                    p.spawn(label(if order.is_empty() { "No trades yet" } else { "All goods hidden" }, 14.0, MUTED));
                }
                // Every listed good gets a pill in both copies, so slot
                // indices always match the persistent order.
                for _ in 0..2 {
                    for (g, name) in &listed {
                        match quote_of(&snapshot, *g) {
                            Some(q) => pill(p, q, &prefs),
                            None => pill(p, &GoodQuote { good: *g, name: name.clone(), ..default() }, &prefs),
                        }
                    }
                }
            });
        }
    }

    let _ = SAGE;
}

/// # Pills Dirty
///
/// Run condition for refresh_pills: pill contents only change when a new
/// snapshot arrives, the player changes colors or favorites, or the hidden
/// set changes (which rebuilds the tape). Pills spawned by a rebuild are
/// created with current values, so skipping quiet frames loses nothing.
#[allow(clippy::too_many_arguments)]
pub fn pills_dirty(
    snapshot: Res<SimSnapshot>,
    prefs: Res<GoodPrefs>,
    hidden: Res<HiddenGoods>,
) -> bool {
    snapshot.is_changed() || prefs.is_changed() || hidden.is_changed()
}

/// # Refresh Pills
///
/// Updates ticker and favorites pill contents (swatch, name, price,
/// trend) in place, so pills are never despawned under the pointer.
/// Runs only when [pills_dirty] says something changed.
#[allow(clippy::type_complexity)]
pub fn refresh_pills(
    snapshot: Res<SimSnapshot>,
    prefs: Res<GoodPrefs>,
    pills: Query<(&PillGood, &Children)>,
    slot_children: Query<&Children>,
    mut parts: Query<(&PillPart, Option<&mut Text>, Option<&mut TextColor>, Option<&mut BackgroundColor>)>,
) {
    for (pill, children) in pills.iter() {
        let Some(q) = quote_of(&snapshot, pill.0) else { continue };
        let mut stack: Vec<Entity> = children.iter().collect();
        let mut flat: Vec<Entity> = Vec::new();
        while let Some(e) = stack.pop() {
            flat.push(e);
            if parts.get(e).is_err()
                && let Ok(kids) = slot_children.get(e)
            {
                stack.extend(kids.iter());
            }
        }
        for child in flat {
            let Ok((part, text, color, bg)) = parts.get_mut(child) else { continue };
            match part {
                PillPart::Swatch => {
                    if let Some(mut bg) = bg {
                        let want = hex(badge_color(&prefs, q.good));
                        if bg.0 != want {
                            bg.0 = want;
                        }
                    }
                }
                PillPart::Name => {
                    if let Some(mut text) = text {
                        if text.0 != q.name {
                            text.0 = q.name.clone();
                        }
                    }
                    if let Some(mut color) = color {
                        let want = hex(prefs.colors.get(&q.good).copied().unwrap_or(INK));
                        if color.0 != want {
                            color.0 = want;
                        }
                    }
                }
                PillPart::Price => {
                    if let Some(mut text) = text {
                        let s = format!("{:.2}", q.rolling_price);
                        if text.0 != s {
                            text.0 = s;
                        }
                    }
                }
                PillPart::Trend => {
                    if let Some(mut text) = text {
                        let s = trend_text(q.trend_pct);
                        if text.0 != s {
                            text.0 = s;
                        }
                    }
                    if let Some(mut color) = color {
                        let want = hex(trend_color(q.trend_pct));
                        if color.0 != want {
                            color.0 = want;
                        }
                    }
                }
            }
        }
    }
}

fn fixed_slot(width: f32, justify: JustifyContent) -> Node {
    Node {
        width: px(width),
        min_width: px(0),
        max_width: px(width),
        flex_shrink: 0.0,
        overflow: Overflow::clip_x(),
        justify_content: justify,
        align_items: AlignItems::Center,
        ..default()
    }
}

fn pill(p: &mut ChildSpawnerCommands, q: &GoodQuote, prefs: &GoodPrefs) {
    p.spawn((
        Button,
        UiAction::SelectGood(q.good),
        PillGood(q.good),
        TickerPill,
        Node {
            width: px(TICKER_PILL_WIDTH),
            min_width: px(TICKER_PILL_WIDTH),
            max_width: px(TICKER_PILL_WIDTH),
            align_items: AlignItems::Center,
            column_gap: px(5),
            padding: UiRect::axes(px(6), px(3)),
            border: UiRect::all(px(1)),
            flex_shrink: 0.0,
            overflow: Overflow::clip_x(),
            ..default()
        },
        BorderColor::all(hex(PAPER_SHADE)),
        BackgroundColor(hex(CREAM)),
    ))
    .with_children(|b| {
        b.spawn((
            PillPart::Swatch,
            Node { width: px(TICKER_SWATCH), height: px(TICKER_SWATCH), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(badge_color(prefs, q.good))),
            bevy::picking::Pickable::IGNORE,
        ));
        let name_color = prefs.colors.get(&q.good).copied().unwrap_or(INK);
        b.spawn((fixed_slot(TICKER_NAME_W, JustifyContent::FlexStart), bevy::picking::Pickable::IGNORE))
            .with_child((label(q.name.clone(), 14.0, name_color), PillPart::Name));
        b.spawn((fixed_slot(TICKER_PRICE_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
            .with_child((label(format!("{:.2}", q.rolling_price), 14.0, INK), PillPart::Price));
        b.spawn((fixed_slot(TICKER_TREND_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
            .with_child((label(trend_text(q.trend_pct), 14.0, trend_color(q.trend_pct)), PillPart::Trend));
    });
}

/// # Build Hidden Popout
///
/// The Hidden Goods pop-out above the lower-right corner button. With
/// nothing hidden it shows a "No goods hidden" note; otherwise a header
/// with Show All and a scrollable list where clicking a row shows that
/// good again.
fn build_hidden_popout(p: &mut ChildSpawnerCommands, hidden: &[(usize, String)], prefs: &GoodPrefs) {
    if hidden.is_empty() {
        p.spawn(label("Hidden Goods", 14.0, INK));
        p.spawn(label("No goods hidden", 13.0, MUTED));
        return;
    }
    p.spawn(Node { width: percent(100), align_items: AlignItems::Center, column_gap: px(6), flex_shrink: 0.0, ..default() })
        .with_children(|row| {
            row.spawn(Node { flex_grow: 1.0, ..default() }).with_child(label(format!("Hidden Goods ({})", hidden.len()), 14.0, INK));
            small_button(row, "Show All", UiAction::ShowAllGoods, CREAM, 70.0);
        });
    p.spawn(label("Click a good to show it again.", 11.0, MUTED));
    p.spawn((
        HiddenGoodsList,
        ScrollPosition::default(),
        Node {
            width: percent(100),
            flex_direction: FlexDirection::Column,
            max_height: px(260),
            min_height: px(0),
            overflow: Overflow::scroll_y(),
            border: UiRect::all(px(1)),
            ..default()
        },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|list| {
        for (i, (g, name)) in hidden.iter().enumerate() {
            // The whole row is a button: clicking it shows the good again.
            list.spawn((
                Button,
                UiAction::ShowGood(*g),
                Node {
                    width: percent(100),
                    flex_shrink: 0.0,
                    align_items: AlignItems::Center,
                    column_gap: px(5),
                    padding: UiRect::axes(px(6), px(3)),
                    border: UiRect::bottom(px(1)),
                    ..default()
                },
                BorderColor::all(hex(PAPER_SHADE)),
                BackgroundColor(hex(if i.is_multiple_of(2) { CREAM } else { 0xEFE8D8 })),
            ))
            .with_children(|row| {
                row.spawn((
                    Node { width: px(10), height: px(10), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
                    BorderColor::all(hex(INK)),
                    BackgroundColor(hex(badge_color(prefs, *g))),
                    bevy::picking::Pickable::IGNORE,
                ));
                row.spawn((
                    Node { flex_grow: 1.0, min_width: px(0), overflow: Overflow::clip_x(), ..default() },
                    bevy::picking::Pickable::IGNORE,
                ))
                .with_child(label(name.clone(), 13.0, prefs.colors.get(g).copied().unwrap_or(INK)));
                row.spawn(label("Show", 12.0, MUTED));
            });
        }
    });
}

fn fav_cell(width: Option<f32>, justify: JustifyContent) -> Node {
    let mut n = Node {
        padding: UiRect::axes(px(4), px(4)),
        justify_content: justify,
        align_items: AlignItems::Center,
        overflow: Overflow::clip_x(),
        flex_shrink: 0.0,
        column_gap: px(5),
        ..default()
    };
    match width {
        Some(w) => {
            n.width = px(w);
            n.min_width = px(w);
            n.max_width = px(w);
        }
        None => {
            n.width = px(FAV_GOOD_W);
            n.min_width = px(FAV_GOOD_W);
            n.max_width = px(FAV_GOOD_W);
        }
    }
    n
}

fn favorites_header(p: &mut ChildSpawnerCommands) {
    p.spawn((
        Node { width: percent(100), flex_shrink: 0.0, border: UiRect::bottom(px(1)), ..default() },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(PAPER_SHADE)),
        bevy::picking::Pickable::IGNORE,
    ))
    .with_children(|row| {
        row.spawn((fav_cell(None, JustifyContent::FlexStart), bevy::picking::Pickable::IGNORE)).with_child(label("Good", 13.0, INK));
        row.spawn((fav_cell(Some(FAV_PRICE_W), JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE)).with_child(label("Price", 13.0, INK));
        row.spawn((fav_cell(Some(FAV_TREND_W), JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
            .with_child(label(format!("{ROLLING_WINDOW_DAYS}d Trend"), 13.0, INK));
    });
}

/// One favorites table row: a button so clicking it selects the good.
/// Its cells carry [PillPart] tags and update in place on new snapshots.
fn favorite_row(p: &mut ChildSpawnerCommands, q: &GoodQuote, prefs: &GoodPrefs, i: usize) {
    p.spawn((
        Button,
        UiAction::SelectGood(q.good),
        PillGood(q.good),
        Node { width: percent(100), flex_shrink: 0.0, align_items: AlignItems::Center, border: UiRect::bottom(px(1)), ..default() },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(if i.is_multiple_of(2) { CREAM } else { 0xEFE8D8 })),
    ))
    .with_children(|row| {
        row.spawn((fav_cell(None, JustifyContent::FlexStart), bevy::picking::Pickable::IGNORE))
            .with_children(|c| {
                c.spawn((
                    PillPart::Swatch,
                    Node { width: px(10), height: px(10), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
                    BorderColor::all(hex(INK)),
                    BackgroundColor(hex(badge_color(prefs, q.good))),
                    bevy::picking::Pickable::IGNORE,
                ));
                let name_color = prefs.colors.get(&q.good).copied().unwrap_or(INK);
                c.spawn((label(q.name.clone(), 13.0, name_color), PillPart::Name));
            });
        row.spawn((fav_cell(Some(FAV_PRICE_W), JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
            .with_child((label(format!("{:.2}", q.rolling_price), 13.0, INK), PillPart::Price));
        row.spawn((fav_cell(Some(FAV_TREND_W), JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
            .with_child((label(trend_text(q.trend_pct), 13.0, trend_color(q.trend_pct)), PillPart::Trend));
    });
}

/// Current scroll offset of the ticker track, in logical pixels (negative
/// while scrolled left). Kept outside Node so scrolling never touches layout.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct TickerScroll {
    pub offset: f32,
}

/// Next ticker offset after dt seconds, wrapped into one copy of the tape.
pub fn advance_ticker(offset: f32, dt: f32, copy_pills: usize) -> f32 {
    let width = ticker_loop_width(copy_pills);
    let mut next = offset - TICKER_SPEED * dt;
    // A world reset can shrink the tape, so wrap as many copies as needed.
    while width > 1.0 && -next >= width {
        next += width;
    }
    next
}

/// # Scroll Ticker
///
/// Advances the ticker track steadily and wraps it after one copy.
///
/// The track moves with UiTransform, which is applied after layout, so the
/// scrolling tape never makes Taffy re-layout the UI tree. Node.left stays
/// at 0. UiTransform feeds UiGlobalTransform, which both the UI renderer
/// and the picking backend use, so clipping by the viewport's
/// Overflow::clip() and clicks on scrolled pills follow the moved pills.
pub fn scroll_ticker(
    time: Res<Time>,
    mut scroll: ResMut<TickerScroll>,
    mut tracks: Query<(&mut UiTransform, &Children), With<TickerTrack>>,
    items: Query<(), With<PillGood>>,
) {
    for (mut tf, children) in tracks.iter_mut() {
        // Count the pills actually on the track, not the snapshot's goods.
        let n = track_copy_len(children.iter().filter(|c| items.contains(*c)).count());
        if n == 0 {
            continue;
        }
        let next = advance_ticker(scroll.offset, time.delta_secs(), n);
        if next != scroll.offset {
            scroll.offset = next;
        }
        let want = Val2::px(next, 0.0);
        if tf.translation != want {
            tf.translation = want;
        }
    }
}

/// Unused marker to keep viewport query type referenced.
#[allow(dead_code)]
fn _viewport_marker(_: &TickerViewport) {}

fn fmt_compact(v: f64) -> String {
    let a = v.abs();
    if a >= 1_000_000.0 {
        format!("{:.1}M", v / 1_000_000.0)
    } else if a >= 10_000.0 {
        format!("{:.1}k", v / 1_000.0)
    } else if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

fn sort_indicator(active: bool, asc: bool) -> &'static str {
    if !active { "" } else if asc { " ^" } else { " v" }
}

const MKT_PRICE_W: f32 = 62.0;
const MKT_SUP_W: f32 = 66.0;
const MKT_DEM_W: f32 = 66.0;
const MKT_VOL_W: f32 = 64.0;
/// Width of the Good column inside the Market Goods DetailBar (minus 28px padding + 4px border).
const MKT_GOOD_W: f32 = MARKET_GOODS_BAR_W - 32.0 - MKT_PRICE_W - MKT_SUP_W - MKT_DEM_W - MKT_VOL_W;

/// Sortable Market Goods column headers, left to right.
const MARKET_TABLE_COLUMNS: [(&str, MarketSortCol, f32, JustifyContent); 5] = [
    ("Good", MarketSortCol::Name, MKT_GOOD_W, JustifyContent::FlexStart),
    ("Price", MarketSortCol::Price, MKT_PRICE_W, JustifyContent::FlexEnd),
    ("Supply", MarketSortCol::Supply, MKT_SUP_W, JustifyContent::FlexEnd),
    ("Demand", MarketSortCol::Demand, MKT_DEM_W, JustifyContent::FlexEnd),
    ("Volume", MarketSortCol::Volume, MKT_VOL_W, JustifyContent::FlexEnd),
];

fn build_market_goods_table(
    p: &mut ChildSpawnerCommands,
    quotes: &[&GoodQuote],
    prefs: &GoodPrefs,
    table: MarketGoodsTableState,
) {
    p.spawn(Node { width: percent(100), align_items: AlignItems::Center, justify_content: JustifyContent::SpaceBetween, column_gap: px(6), flex_shrink: 0.0, ..default() })
        .with_children(|row| {
            row.spawn(label("Click a row for details", 12.0, MUTED));
            let mode_text = if table.use_daily { "Mode: Daily" } else { "Mode: Avg (10d)" };
            small_button(row, mode_text, UiAction::MarketTableToggleMode, if table.use_daily { 0xF1DFA8 } else { CREAM }, 118.0);
        });
    // Sortable column header row.
    p.spawn((
        Node {
            width: percent(100),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            padding: UiRect::vertical(px(2)),
            border: UiRect::bottom(px(1)),
            ..default()
        },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|hdr| {
        for (title, col, w, justify) in MARKET_TABLE_COLUMNS {
            let active = table.sort_col == col;
            let txt = format!("{title}{}", sort_indicator(active, table.sort_asc));
            hdr.spawn((
                Button,
                UiAction::MarketTableSort(col),
                Node {
                    width: px(w),
                    min_width: px(0),
                    max_width: px(w),
                    height: px(22),
                    flex_shrink: 0.0,
                    justify_content: justify,
                    align_items: AlignItems::Center,
                    padding: UiRect::horizontal(px(2)),
                    ..default()
                },
                BackgroundColor(hex(if active { 0xF1DFA8 } else { CREAM })),
            ))
            .with_child(label(txt, 12.0, if active { INK } else { MUTED }));
        }
    });
    if quotes.is_empty() {
        p.spawn(label("No goods traded yet", 12.0, MUTED));
        return;
    }
    for (i, q) in quotes.iter().enumerate() {
        let bg = if i % 2 == 0 { CREAM } else { 0xEFE8D8 };
        p.spawn((
            Button,
            UiAction::SelectGood(q.good),
            Node {
                width: percent(100),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                padding: UiRect::vertical(px(2)),
                border: UiRect::bottom(px(1)),
                ..default()
            },
            BorderColor::all(hex(PAPER_SHADE)),
            BackgroundColor(hex(bg)),
        ))
        .with_children(|row| {
            row.spawn((
                fixed_slot(MKT_GOOD_W, JustifyContent::FlexStart),
                bevy::picking::Pickable::IGNORE,
            ))
            .with_children(|g| {
                g.spawn((
                    Node { width: px(8), height: px(8), margin: UiRect::right(px(4)), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
                    BorderColor::all(hex(INK)),
                    BackgroundColor(hex(badge_color(prefs, q.good))),
                    bevy::picking::Pickable::IGNORE,
                ));
                g.spawn(label(q.name.clone(), 12.0, prefs.colors.get(&q.good).copied().unwrap_or(INK)));
            });
            row.spawn((fixed_slot(MKT_PRICE_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
                .with_child((label(format!("{:.2}", table.price_of(q)), 12.0, INK), DetailCell::MarketPrice(q.good)));
            row.spawn((fixed_slot(MKT_SUP_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
                .with_child((label(fmt_compact(table.supply_of(q)), 12.0, INK), DetailCell::MarketSupply(q.good)));
            row.spawn((fixed_slot(MKT_DEM_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
                .with_child((label(fmt_compact(table.demand_of(q)), 12.0, INK), DetailCell::MarketDemand(q.good)));
            row.spawn((fixed_slot(MKT_VOL_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
                .with_child((label(fmt_compact(table.volume_of(q)), 12.0, INK), DetailCell::MarketVolume(q.good)));
        });
    }
}

/// # Scroll Detail Bar
///
/// Scrolls the left detail/overview sidebar with the mouse wheel while
/// the pointer is over it.
#[allow(clippy::type_complexity)]
pub fn scroll_detail_bar(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    hover: Res<bevy::picking::hover::HoverMap>,
    parents: Query<&ChildOf>,
    bars: Query<(), With<DetailBar>>,
    mut scrolls: Query<(&mut ScrollPosition, &ComputedNode), With<DetailBar>>,
) {
    let mut dy = 0.0;
    for w in wheel.read() {
        dy += match w.unit {
            bevy::input::mouse::MouseScrollUnit::Line => w.y * 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => w.y,
        };
    }
    if dy == 0.0 {
        return;
    }
    let over = hover.values().any(|hits| {
        hits.keys().any(|&e| {
            let mut cur = e;
            loop {
                if bars.get(cur).is_ok() {
                    return true;
                }
                match parents.get(cur) {
                    Ok(p) => cur = p.parent(),
                    Err(_) => return false,
                }
            }
        })
    });
    if !over {
        return;
    }
    for (mut pos, computed) in scrolls.iter_mut() {
        let max_y = ((computed.content_size.y - computed.size.y) * computed.inverse_scale_factor).max(0.0);
        pos.0.y = (pos.0.y - dy).clamp(0.0, max_y);
    }
}

/// # Sync Legends
///
/// Keeps all collapsible legends positioned in the bottom-left corner,
/// above the ticker and to the right of the left detail sidebar, and
/// shows or hides each legend's body from [LegendState].
#[allow(clippy::type_complexity)]
pub fn sync_legends(
    legends: Res<LegendState>,
    bars: Query<&Node, (With<DetailBar>, Without<MarketLegendBox>, Without<MarketLegendBody>, Without<crate::actor_summary::ActorLegendBox>, Without<crate::actor_summary::ActorLegendBody>)>,
    mut mkt_box: Query<&mut Node, (With<MarketLegendBox>, Without<MarketLegendBody>, Without<crate::actor_summary::ActorLegendBox>, Without<crate::actor_summary::ActorLegendBody>)>,
    mut mkt_body: Query<&mut Node, (With<MarketLegendBody>, Without<MarketLegendBox>, Without<crate::actor_summary::ActorLegendBox>, Without<crate::actor_summary::ActorLegendBody>)>,
    mut mkt_lbl: Query<&mut Text, (With<MarketLegendToggleLabel>, Without<crate::actor_summary::ActorNavLabel>)>,
    mut act_box: Query<&mut Node, (With<crate::actor_summary::ActorLegendBox>, Without<crate::actor_summary::ActorLegendBody>, Without<MarketLegendBox>, Without<MarketLegendBody>)>,
    mut act_body: Query<&mut Node, (With<crate::actor_summary::ActorLegendBody>, Without<crate::actor_summary::ActorLegendBox>, Without<MarketLegendBox>, Without<MarketLegendBody>)>,
    mut act_lbl: Query<(&mut Text, &crate::actor_summary::ActorNavLabel), Without<MarketLegendToggleLabel>>,
) {
    let open_bar = bars.iter().find(|n| n.display != Display::None);
    let bar_w = open_bar.and_then(|n| match n.width { Val::Px(w) => Some(w), _ => None }).unwrap_or(DETAIL_BAR_W);
    let left_px = px(legend_left_for(open_bar.is_some(), bar_w));
    for mut n in mkt_box.iter_mut() {
        if n.left != left_px {
            n.left = left_px;
        }
    }
    let mkt_disp = if legends.market_open { Display::Flex } else { Display::None };
    for mut n in mkt_body.iter_mut() {
        if n.display != mkt_disp {
            n.display = mkt_disp;
        }
    }
    let mkt_txt = if legends.market_open { "Legend v" } else { "Legend ^" };
    for mut t in mkt_lbl.iter_mut() {
        if t.0 != mkt_txt {
            t.0 = mkt_txt.into();
        }
    }
    for mut n in act_box.iter_mut() {
        if n.left != left_px {
            n.left = left_px;
        }
    }
    let act_disp = if legends.actors_open { Display::Flex } else { Display::None };
    for mut n in act_body.iter_mut() {
        if n.display != act_disp {
            n.display = act_disp;
        }
    }
    let act_txt = if legends.actors_open { "Legend v" } else { "Legend ^" };
    for (mut t, kind) in act_lbl.iter_mut() {
        if *kind == crate::actor_summary::ActorNavLabel::LegendToggle && t.0 != act_txt {
            t.0 = act_txt.into();
        }
    }
}

/// # Scroll Favorites
///
/// Scrolls the right-side favorites bar with the mouse wheel while the
/// pointer is over it.
#[allow(clippy::type_complexity)]
pub fn scroll_favorites(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    hover: Res<bevy::picking::hover::HoverMap>,
    parents: Query<&ChildOf>,
    zones: Query<(), With<FavoritesZone>>,
    mut scrolls: Query<(&mut ScrollPosition, &ComputedNode), With<FavoritesZone>>,
) {
    let mut dy = 0.0;
    for w in wheel.read() {
        dy += match w.unit {
            bevy::input::mouse::MouseScrollUnit::Line => w.y * 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => w.y,
        };
    }
    if dy == 0.0 {
        return;
    }
    let over = hover.values().any(|hits| {
        hits.keys().any(|&e| {
            let mut cur = e;
            loop {
                if zones.get(cur).is_ok() {
                    return true;
                }
                match parents.get(cur) {
                    Ok(p) => cur = p.parent(),
                    Err(_) => return false,
                }
            }
        })
    });
    if !over {
        return;
    }
    for (mut scroll, computed) in scrolls.iter_mut() {
        let max = ((computed.content_size().y - computed.size().y) * computed.inverse_scale_factor()).max(0.0);
        scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(good: usize, name: &str, rolling_volume: f64) -> GoodQuote {
        GoodQuote {
            good,
            name: name.into(),
            price: 1.0,
            volume: rolling_volume,
            change: 0.0,
            rolling_price: 1.0,
            rolling_volume,
            rolling_trend: 0.0,
            market_share: 0.0,
            offered: 0.0,
            sought: 0.0,
            wanted: 0.0,
            production: 0.0,
            consumption: 0.0,
            stock: 0.0,
            makers: 0,
            price_trend: 0.0,
            recent_price: 1.0,
            rolling_production: 0.0,
            rolling_offered: 0.0,
            rolling_sought: 0.0,
            trend_pct: 0.0,
            pops: ActorCounts::default(),
            firms: ActorCounts::default(),
            government: ActorCounts::default(),
            institutions: ActorCounts::default(),
            foreign: ActorCounts::default(),
        }
    }

    #[test]
    fn ticker_order_is_alphabetical_and_ignores_volume() {
        // Day 1: ranked by rolling volume, highest first.
        let day1 = vec![quote(7, "wheat", 900.0), quote(3, "Bread", 400.0), quote(5, "iron", 50.0), quote(9, "cloth", 10.0)];
        // Day 2: volumes reshuffled, and the ranked input arrives in a new order.
        let day2 = vec![quote(9, "cloth", 5000.0), quote(5, "iron", 800.0), quote(7, "wheat", 1.0), quote(3, "Bread", 0.5)];
        let a = ticker_order(&day1);
        let b = ticker_order(&day2);
        assert_eq!(a, b, "ticker order must not change when volumes fluctuate");
        assert_eq!(a, vec![3, 9, 5, 7], "alphabetical, case-insensitive: Bread, cloth, iron, wheat");
    }

    #[test]
    fn ticker_order_breaks_name_ties_by_good_id() {
        let goods = vec![quote(8, "salt", 1.0), quote(2, "Salt", 9.0)];
        assert_eq!(ticker_order(&goods), vec![2, 8]);
    }

    fn snap(day: u64, example: usize, goods: Vec<GoodQuote>) -> SimSnapshot {
        SimSnapshot { day, example, example_name: format!("world {example}"), top_goods: goods, ..default() }
    }

    #[test]
    fn persistent_ticker_keeps_slots_and_appends_newcomers() {
        let mut order = TickerOrder::default();
        // First populated snapshot seeds alphabetically.
        let day1 = snap(1, 0, vec![quote(7, "wheat", 900.0), quote(3, "Bread", 400.0), quote(5, "iron", 50.0)]);
        assert_eq!(order.update(&day1), &[3, 5, 7]);

        // Volumes reshuffle and iron has a quiet day (still listed by the snapshot).
        let day2 = snap(2, 0, vec![quote(5, "iron", 0.0), quote(7, "wheat", 1.0), quote(3, "Bread", 5000.0)]);
        assert_eq!(order.update(&day2), &[3, 5, 7], "existing goods keep their slots");

        // A good missing from the snapshot for a day is still never dropped.
        let day3 = snap(3, 0, vec![quote(7, "wheat", 3.0), quote(3, "Bread", 2.0)]);
        assert_eq!(order.update(&day3), &[3, 5, 7], "a quiet good keeps its slot");

        // New goods (even ones alphabetically first) append at the tail.
        let day4 = snap(4, 0, vec![quote(1, "apples", 10.0), quote(3, "Bread", 2.0), quote(5, "iron", 1.0), quote(7, "wheat", 3.0), quote(9, "cloth", 4.0)]);
        assert_eq!(order.update(&day4), &[3, 5, 7, 1, 9], "newcomers append alphabetically at the end");
        for (i, g) in [3, 5, 7].iter().enumerate() {
            assert_eq!(order.goods()[i], *g);
        }

        // Restarting the world (back to day 0) resets the list.
        let fresh = snap(0, 0, vec![]);
        assert!(order.update(&fresh).is_empty());
        let again = snap(1, 0, vec![quote(9, "cloth", 4.0), quote(1, "apples", 10.0)]);
        assert_eq!(order.update(&again), &[1, 9], "reseeds alphabetically after a reset");

        // Loading another world resets the list too.
        let other = snap(5, 1, vec![quote(7, "wheat", 1.0), quote(5, "iron", 1.0)]);
        assert_eq!(order.update(&other), &[5, 7]);
    }

    #[test]
    fn hiding_a_good_drops_it_from_the_ticker_but_keeps_its_slot() {
        let mut order = TickerOrder::default();
        let day1 = snap(1, 0, vec![quote(7, "wheat", 3.0), quote(3, "Bread", 2.0), quote(5, "iron", 1.0), quote(9, "cloth", 4.0)]);
        let slots = order.update(&day1).to_vec();
        assert_eq!(slots, vec![3, 9, 5, 7]);
        let mut hidden = HiddenGoods::default();
        hidden.observe(&day1);
        assert_eq!(visible_ticker_goods(&slots, &hidden), vec![3, 9, 5, 7]);

        hidden.hide(9);
        assert_eq!(visible_ticker_goods(&slots, &hidden), vec![3, 5, 7], "hidden good leaves the tape");
        assert_eq!(order.goods(), &[3, 9, 5, 7], "but keeps its slot in the persistent order");

        // Days pass while it is hidden; the order is untouched.
        let day2 = snap(2, 0, vec![quote(1, "apples", 1.0), quote(7, "wheat", 3.0), quote(3, "Bread", 2.0), quote(5, "iron", 1.0), quote(9, "cloth", 4.0)]);
        let slots = order.update(&day2).to_vec();
        assert_eq!(slots, vec![3, 9, 5, 7, 1]);
        assert_eq!(visible_ticker_goods(&slots, &hidden), vec![3, 5, 7, 1]);

        // Showing it again returns it to its exact original slot.
        hidden.show(9);
        assert_eq!(visible_ticker_goods(&slots, &hidden), vec![3, 9, 5, 7, 1]);

        // Show All restores everything.
        hidden.hide(3);
        hidden.hide(1);
        hidden.toggle(7);
        assert_eq!(visible_ticker_goods(&slots, &hidden), vec![9, 5]);
        hidden.toggle(7);
        assert!(!hidden.is_hidden(7), "toggle shows a hidden good");
        hidden.show_all();
        assert!(hidden.goods.is_empty());
        assert_eq!(visible_ticker_goods(&slots, &hidden), slots);
    }

    #[test]
    fn hidden_goods_reset_on_world_switch_but_not_while_on_day_zero() {
        let mut hidden = HiddenGoods::default();
        let day0 = snap(0, 0, vec![]);
        hidden.observe(&day0);
        hidden.hide(3);
        hidden.observe(&day0);
        assert!(hidden.is_hidden(3), "day 0 is a normal day for hiding");
        hidden.observe(&snap(4, 0, vec![]));
        assert!(hidden.is_hidden(3), "same world keeps the set");
        hidden.observe(&snap(5, 1, vec![]));
        assert!(hidden.goods.is_empty(), "another world clears the set");
        hidden.hide(5);
        hidden.observe(&snap(9, 1, vec![]));
        hidden.observe(&snap(0, 1, vec![]));
        assert!(hidden.goods.is_empty(), "a restart clears the set");
    }

    #[test]
    fn track_copy_len_counts_one_copy_of_the_tape() {
        assert_eq!(track_copy_len(0), 0);
        assert_eq!(track_copy_len(24), 12);
    }

    #[test]
    fn ticker_loop_width_is_pill_count_times_fixed_pitch() {
        assert_eq!(ticker_loop_width(0), 0.0);
        assert_eq!(ticker_loop_width(12), 12.0 * (TICKER_PILL_WIDTH + TICKER_GAP));
        // Slots plus swatch, gaps, padding, and border fit exactly in the pill.
        let inner = TICKER_SWATCH + TICKER_NAME_W + TICKER_PRICE_W + TICKER_TREND_W + 3.0 * 5.0 + 2.0 * 6.0 + 2.0;
        assert_eq!(inner, TICKER_PILL_WIDTH);
    }
}

/// The scrollable list inside the Hidden Goods pop-out.
#[derive(Component)]
pub struct HiddenGoodsList;

/// # Scroll Hidden Goods
///
/// Scrolls the Hidden Goods list with the mouse wheel while the pointer
/// is over the pop-out.
#[allow(clippy::type_complexity)]
pub fn scroll_hidden_goods(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    hover: Res<bevy::picking::hover::HoverMap>,
    parents: Query<&ChildOf>,
    panels: Query<(), With<HiddenGoodsPopout>>,
    mut scrolls: Query<(&mut ScrollPosition, &ComputedNode), With<HiddenGoodsList>>,
) {
    let mut dy = 0.0;
    for w in wheel.read() {
        dy += match w.unit {
            bevy::input::mouse::MouseScrollUnit::Line => w.y * 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => w.y,
        };
    }
    if dy == 0.0 {
        return;
    }
    let over = hover.values().any(|hits| {
        hits.keys().any(|&e| {
            let mut cur = e;
            loop {
                if panels.get(cur).is_ok() {
                    return true;
                }
                match parents.get(cur) {
                    Ok(p) => cur = p.parent(),
                    Err(_) => return false,
                }
            }
        })
    });
    if !over {
        return;
    }
    for (mut scroll, computed) in scrolls.iter_mut() {
        let max = ((computed.content_size().y - computed.size().y) * computed.inverse_scale_factor()).max(0.0);
        scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
    }
}

#[cfg(test)]
mod double_click_tests {
    use super::*;

    #[test]
    fn single_right_click_does_not_hide() {
        let mut clicks = TickerRightClicks::default();
        assert!(!clicks.click(4, 1.0));
    }

    #[test]
    fn second_right_click_on_same_good_within_window_hides() {
        let mut clicks = TickerRightClicks::default();
        assert!(!clicks.click(4, 1.0));
        assert!(clicks.click(4, 1.3));
        // After hiding, the next click starts a new pair.
        assert!(!clicks.click(4, 1.4));
        assert!(clicks.click(4, 1.4 + DOUBLE_RIGHT_CLICK_SECS));
    }

    #[test]
    fn single_left_click_does_not_open_expanded_details() {
        let mut clicks = GoodLeftClicks::default();
        assert!(!clicks.click(4, 1.0));
    }

    #[test]
    fn second_left_click_on_same_good_within_window_opens_expanded_details() {
        let mut clicks = GoodLeftClicks::default();
        assert!(!clicks.click(4, 1.0));
        assert!(clicks.click(4, 1.3));
        // After opening, the next click starts a new pair.
        assert!(!clicks.click(4, 1.35));
        assert!(clicks.click(4, 1.35 + DOUBLE_LEFT_CLICK_SECS));
    }

    #[test]
    fn slow_different_or_reset_second_left_click_does_not_open() {
        let mut clicks = GoodLeftClicks::default();
        assert!(!clicks.click(4, 1.0));
        assert!(!clicks.click(4, 1.0 + DOUBLE_LEFT_CLICK_SECS + 0.05), "too slow");
        // The slow click becomes the new first click.
        assert!(clicks.click(4, 1.6));

        let mut clicks = GoodLeftClicks::default();
        assert!(!clicks.click(4, 2.0));
        assert!(!clicks.click(7, 2.1), "different good");
        assert!(clicks.click(7, 2.3), "second click on the new good");

        let mut clicks = GoodLeftClicks::default();
        assert!(!clicks.click(4, 3.0));
        clicks.reset();
        assert!(!clicks.click(4, 3.1), "a click elsewhere broke the pair");
    }

    #[test]
    fn slow_or_different_second_right_click_does_not_hide() {
        let mut clicks = TickerRightClicks::default();
        assert!(!clicks.click(4, 1.0));
        assert!(!clicks.click(4, 1.0 + DOUBLE_RIGHT_CLICK_SECS + 0.05), "too slow");
        // The slow click becomes the new first click.
        assert!(clicks.click(4, 1.6));

        let mut clicks = TickerRightClicks::default();
        assert!(!clicks.click(4, 2.0));
        assert!(!clicks.click(7, 2.1), "different good");
        assert!(clicks.click(7, 2.3), "second click on the new good");
    }
}

#[cfg(test)]
mod spawn_tests {
    use super::*;
    use bevy::ecs::world::World;

    fn sample_quote(good: usize, name: &str) -> GoodQuote {
        GoodQuote { good, name: name.into(), rolling_price: 2.5, trend_pct: 1.5, ..default() }
    }

    /// Spawns `build` under a fresh parent in a headless world (no window
    /// or renderer). A bundle that lists the same component twice, such as
    /// `Pickable` added on top of `label`, panics inside Bevy ECS here.
    fn spawn_in_world(build: impl FnOnce(&mut ChildSpawnerCommands)) -> World {
        let mut world = World::new();
        let mut queue = bevy::ecs::world::CommandQueue::default();
        {
            let mut commands = Commands::new(&mut queue, &world);
            commands.spawn(Node::default()).with_children(build);
        }
        queue.apply(&mut world);
        world
    }

    fn count<T: Component>(world: &mut World) -> usize {
        world.query::<&T>().iter(world).count()
    }

    #[test]
    fn hidden_goods_popout_spawns_empty_and_populated() {
        let prefs = GoodPrefs::default();
        let mut empty = spawn_in_world(|p| build_hidden_popout(p, &[], &prefs));
        let texts: Vec<String> = empty.query::<&Text>().iter(&empty).map(|t| t.0.clone()).collect();
        assert!(texts.iter().any(|t| t == "No goods hidden"), "{texts:?}");

        let hidden = vec![(1, "Bread".to_string()), (2, "Cloth".to_string()), (3, "Iron".to_string())];
        let mut full = spawn_in_world(|p| build_hidden_popout(p, &hidden, &prefs));
        let rows = full.query::<&UiAction>().iter(&full).filter(|a| matches!(a, UiAction::ShowGood(_))).count();
        assert_eq!(rows, 3, "one unhide row per hidden good");
        let texts: Vec<String> = full.query::<&Text>().iter(&full).map(|t| t.0.clone()).collect();
        for name in ["Bread", "Cloth", "Iron"] {
            assert!(texts.iter().any(|t| t == name), "{name} missing from {texts:?}");
        }
        // Every label keeps exactly one Pickable, so its clicks pass through to the row.
        let labels = count::<Text>(&mut full);
        let ignored = full.query::<(&Text, &bevy::picking::Pickable)>().iter(&full).count();
        assert_eq!(labels, ignored);
    }

    #[test]
    fn ticker_pills_spawn() {
        let prefs = GoodPrefs::default();
        let quotes = [sample_quote(0, "Bread"), sample_quote(1, "Cloth")];
        let mut world = spawn_in_world(|p| {
            for q in &quotes {
                pill(p, q, &prefs);
            }
        });
        assert_eq!(world.query::<&PillGood>().iter(&world).count(), 2);
        assert!(count::<Text>(&mut world) >= 6);
    }

    #[test]
    fn favorites_rows_spawn() {
        let prefs = GoodPrefs::default();
        let quotes = [sample_quote(0, "Bread"), sample_quote(1, "Cloth")];
        let mut world = spawn_in_world(|p| {
            favorites_header(p);
            for (i, q) in quotes.iter().enumerate() {
                favorite_row(p, q, &prefs, i);
            }
        });
        assert_eq!(world.query::<&PillGood>().iter(&world).count(), 2);
        assert!(count::<Text>(&mut world) >= 9);
    }

    #[test]
    fn detail_bar_spawns() {
        let prefs = GoodPrefs::default();
        let mut world = spawn_in_world(|p| build_good_detail(p, 0, &prefs, true));
        assert!(count::<Text>(&mut world) > 0);
    }

    #[test]
    fn static_ui_including_help_menu_spawns() {
        let mut world = World::new();
        let mut queue = bevy::ecs::world::CommandQueue::default();
        {
            let commands = Commands::new(&mut queue, &world);
            crate::setup_ui(commands);
        }
        queue.apply(&mut world);
        assert_eq!(count::<crate::HelpPanel>(&mut world), 1, "help menu spawned");
        assert_eq!(count::<HiddenGoodsPopout>(&mut world), 1);
        let texts: Vec<String> = world.query::<&Text>().iter(&world).map(|t| t.0.clone()).collect();
        assert!(texts.iter().any(|t| t == "Controls & Shortcuts"), "{texts:?}");
    }
}

#[cfg(test)]
mod perf_tests {
    use super::*;

    #[derive(Resource)]
    struct ScrollSchedule(Schedule);

    fn run_scroll(world: &mut World) {
        if world.get_resource::<ScrollSchedule>().is_none() {
            let mut schedule = Schedule::default();
            schedule.add_systems(scroll_ticker);
            world.insert_resource(ScrollSchedule(schedule));
        }
        world.resource_scope(|world, mut s: Mut<ScrollSchedule>| s.0.run(world));
    }

    #[test]
    fn scroll_ticker_translates_via_ui_transform_without_mutating_node_left() {
        let mut world = World::new();
        let mut time = Time::<()>::default();
        time.advance_by(std::time::Duration::from_millis(100));
        world.insert_resource(time);
        world.insert_resource(TickerScroll::default());
        let track = world
            .spawn((TickerTrack, Node { position_type: PositionType::Absolute, left: px(0), ..default() }))
            .with_children(|p| {
                for _ in 0..2 {
                    for g in 0..3 {
                        p.spawn(PillGood(g));
                    }
                }
            })
            .id();
        run_scroll(&mut world);
        let tf = world.get::<UiTransform>(track).unwrap().translation;
        let Val2 { x: Val::Px(x), .. } = tf else { panic!("expected px translation, got {tf:?}") };
        assert!((x + TICKER_SPEED * 0.1).abs() < 1e-3, "track moved left by speed * dt, got {x}");
        assert_eq!(world.get::<Node>(track).unwrap().left, px(0), "Node.left stays fixed so layout is untouched");
        assert!((world.resource::<TickerScroll>().offset - x).abs() < 1e-6);

        // Scrolling far enough wraps back within one copy of the tape.
        let width = ticker_loop_width(3);
        world.resource_mut::<TickerScroll>().offset = -(width - 1.0);
        run_scroll(&mut world);
        let off = world.resource::<TickerScroll>().offset;
        assert!(off <= 0.0 && -off < width, "wrapped offset {off} within {width}");
        assert_eq!(world.get::<Node>(track).unwrap().left, px(0));
    }

    #[test]
    fn ticker_advance_wraps_after_one_copy() {
        let width = ticker_loop_width(4);
        let next = advance_ticker(-(width - 1.0), 1.0, 4);
        assert!(next > -(width - 1.0) - TICKER_SPEED + width - 1e-3);
        assert!(-next < width);
        assert_eq!(advance_ticker(0.0, 0.0, 4), 0.0);
    }
}
/// # Actor Prefs
///
/// Actors pinned by the player, shown in the Favorites bar by kind.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct ActorPrefs {
    pub pinned: std::collections::BTreeSet<crate::sim_bridge::ActorKey>,
}

impl ActorPrefs {
    pub fn toggle(&mut self, key: crate::sim_bridge::ActorKey) {
        if !self.pinned.remove(&key) {
            self.pinned.insert(key);
        }
    }

    pub fn is_pinned(&self, key: crate::sim_bridge::ActorKey) -> bool {
        self.pinned.contains(&key)
    }
}

fn actor_button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, bg: u32) {
    p.spawn((
        Button,
        action,
        Node {
            min_width: px(90),
            height: px(26),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(8)),
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(bg)),
    ))
    .with_child(label(text, 14.0, INK));
}

fn actor_node<'a>(snapshot: &'a SimSnapshot, key: crate::sim_bridge::ActorKey) -> Option<&'a crate::sim_bridge::ActorNodeSnapshot> {
    snapshot.actors.iter().find(|n| n.key == key)
}

fn actor_chip(p: &mut ChildSpawnerCommands, snapshot: &SimSnapshot, key: crate::sim_bridge::ActorKey) {
    let n = actor_node(snapshot, key);
    let name = n.map(|n| n.name.clone()).unwrap_or_else(|| format!("{} {}", key.kind().name(), key.id()));
    let color = n.map(crate::actor_summary::actor_color).unwrap_or(PAPER_SHADE);
    p.spawn((
        Button,
        UiAction::SelectActor(key),
        Node { padding: UiRect::axes(px(6), px(2)), border: UiRect::all(px(1)), ..default() },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(color).with_alpha(0.55)),
    ))
    .with_child(label(name, 12.0, INK));
}

/// Live value cells of the actor detail and overview in the left box.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorCell {
    Kind,
    Role,
    Wealth,
    Rolling,
    Cash,
    Relative,
    Households,
    Activity,
    Workers,
    PinLabel,
    Overview(u8),
    PinnedWealth(crate::sim_bridge::ActorKey),
    PinnedMetric(crate::sim_bridge::ActorKey),
}

/// # Build Actor Detail
///
/// One actor's details in the left detail box.
fn build_actor_detail(p: &mut ChildSpawnerCommands, key: crate::sim_bridge::ActorKey, snapshot: &SimSnapshot, prefs: &ActorPrefs, overview_on: bool) {
    p.spawn(Node { column_gap: px(6), align_items: AlignItems::Center, flex_wrap: FlexWrap::Wrap, row_gap: px(4), ..default() }).with_children(|row| {
        actor_button(row, if overview_on { "< Overview" } else { "Close" }, UiAction::CloseActorDetail, CREAM);
        let pinned = prefs.is_pinned(key);
        row.spawn((
            Button,
            UiAction::ToggleActorPin(key),
            Node { min_width: px(110), height: px(26), border: UiRect::all(px(1)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, padding: UiRect::horizontal(px(8)), ..default() },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(if pinned { 0xF1DFA8 } else { CREAM })),
        ))
        .with_child((label(if pinned { "Unpin" } else { "Pin favorite" }, 14.0, INK), ActorCell::PinLabel));
    });
    let Some(n) = actor_node(snapshot, key) else {
        p.spawn(label("This actor is no longer in the world.", 13.0, MUTED));
        return;
    };
    for cell in [ActorCell::Kind, ActorCell::Role, ActorCell::Wealth, ActorCell::Rolling, ActorCell::Cash, ActorCell::Relative, ActorCell::Households, ActorCell::Activity] {
        p.spawn((label("", 13.0, INK), cell));
    }
    match n.parent {
        Some(parent) => {
            let title = if n.kind == crate::sim_bridge::ActorSummaryKind::Pop { "Employer (buys its labor)" } else { "Parent" };
            p.spawn(label(title, 13.0, MUTED));
            p.spawn(Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6), ..default() }).with_children(|c| actor_chip(c, snapshot, parent));
        }
        None => {
            p.spawn(label("Employer: none (follows its own point)", 13.0, MUTED));
        }
    }
    let children: Vec<crate::sim_bridge::ActorKey> = snapshot.actors.iter().filter(|m| m.parent == Some(key)).map(|m| m.key).collect();
    if !children.is_empty() {
        p.spawn((label("", 13.0, MUTED), ActorCell::Workers));
        p.spawn(Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6), ..default() }).with_children(|c| {
            for k in children.iter().take(30) {
                actor_chip(c, snapshot, *k);
            }
            if children.len() > 30 {
                c.spawn(label(format!("+{} more", children.len() - 30), 12.0, MUTED));
            }
        });
    }
}

/// Overview rows: (label, cell index).
const OVERVIEW_ROWS: [(&str, u8); 26] = [
    ("Firms", 0),
    ("Total wealth", 1),
    ("Average wealth", 2),
    ("Profit today", 3),
    ("Average ROI today", 4),
    ("Profitable firms", 5),
    ("Pops", 6),
    ("Households", 7),
    ("Total wealth", 8),
    ("Average wealth", 9),
    ("Average standard of living", 10),
    ("Employed | subsistence", 11),
    ("Craft | independent", 12),
    ("Institutions", 13),
    ("Total wealth", 14),
    ("Followers (believer households)", 15),
    ("Tithe today", 16),
    ("Governments", 17),
    ("Wealth (after debt)", 18),
    ("Treasury", 19),
    ("Revenue today", 20),
    ("Expenses today", 21),
    ("Tax collected today", 22),
    ("Wages paid today", 23),
    ("Debt", 24),
    ("Balance today", 25),
];

fn overview_value(i: u8, o: &crate::sim_bridge::ActorOverviewSnapshot) -> String {
    use crate::actor_summary::fmt_num;
    match i {
        0 => format!("{}", o.firms),
        1 => fmt_num(o.firm_wealth),
        2 => fmt_num(o.firm_avg_wealth),
        3 => fmt_num(o.firm_profit),
        4 => format!("{:.2}%", o.firm_avg_roi * 100.0),
        5 => format!("{} of {}", o.profitable_firms, o.firms),
        6 => format!("{}", o.pops),
        7 => format!("{:.0}", o.households),
        8 => fmt_num(o.pop_wealth),
        9 => fmt_num(o.pop_avg_wealth),
        10 => format!("{:.2}", o.pop_sol),
        11 => format!("{} | {}", o.employed, o.subsistence),
        12 => format!("{} | {}", o.craft, o.independent_pops),
        13 => format!("{}", o.institutions),
        14 => fmt_num(o.institution_wealth),
        15 => format!("{:.1}", o.institution_followers),
        16 => fmt_num(o.institution_tithe),
        17 => format!("{}", o.governments),
        18 => fmt_num(o.government_wealth),
        19 => fmt_num(o.government_treasury),
        20 => fmt_num(o.government_revenue),
        21 => fmt_num(o.government_expenses),
        22 => fmt_num(o.government_tax),
        23 => fmt_num(o.government_wages),
        24 => fmt_num(o.government_debt),
        _ => fmt_num(o.government_revenue - o.government_expenses),
    }
}

fn overview_heading(i: u8) -> Option<&'static str> {
    match i {
        0 => Some("Firms"),
        6 => Some("Pops"),
        13 => Some("Institutions"),
        17 => Some("Governments"),
        _ => None,
    }
}

fn overview_row_visible(i: u8, filter: crate::actor_summary::ActorFilter) -> bool {
    match i {
        0..=5 => filter.firms,
        6..=12 => filter.pops,
        13..=16 => filter.institutions,
        _ => filter.government,
    }
}

/// # Build Actor Overview
///
/// The actor overview in the left detail box, scoped to `filter`.
fn build_actor_overview(p: &mut ChildSpawnerCommands, actors_open: bool, filter: crate::actor_summary::ActorFilter) {
    if !actors_open {
        let btn_label = if filter.is_all() {
            "Open Actor Summary".to_string()
        } else if filter == crate::actor_summary::ActorFilter::firms_only() {
            "Open Firms View".to_string()
        } else if filter == crate::actor_summary::ActorFilter::pops_only() {
            "Open Pops View".to_string()
        } else if filter == crate::actor_summary::ActorFilter::gov_and_institutions() {
            "Open Gov & Inst View".to_string()
        } else {
            format!("Open {} View", filter.label())
        };
        p.spawn(Node { column_gap: px(6), ..default() }).with_children(|row| {
            actor_button(row, &btn_label, UiAction::OpenActorSummaryFiltered(filter), CREAM);
        });
    }
    for (name, i) in OVERVIEW_ROWS {
        if !overview_row_visible(i, filter) {
            continue;
        }
        if let Some(h) = overview_heading(i) {
            p.spawn((Node { margin: UiRect::top(px(2)), border: UiRect::bottom(px(1)), ..default() }, BorderColor::all(hex(INK)), bevy::picking::Pickable::IGNORE)).with_child(label(h, 14.0, INK));
        }
        p.spawn(Node { width: percent(100), justify_content: JustifyContent::SpaceBetween, column_gap: px(8), ..default() }).with_children(|row| {
            row.spawn(label(name, 13.0, MUTED));
            row.spawn((label("", 13.0, INK), ActorCell::Overview(i)));
        });
    }
}

fn actor_cell_value(cell: ActorCell, snapshot: &SimSnapshot, selected: Option<crate::sim_bridge::ActorKey>, prefs: &ActorPrefs) -> String {
    use crate::actor_summary::fmt_num;
    match cell {
        ActorCell::Overview(i) => overview_value(i, &snapshot.actor_overview),
        ActorCell::PinnedWealth(k) => actor_node(snapshot, k).map(|n| fmt_num(n.rolling_wealth)).unwrap_or_default(),
        ActorCell::PinnedMetric(k) => actor_node(snapshot, k).map(pinned_actor_metric_value).unwrap_or_default(),
        ActorCell::PinLabel => selected.map(|k| if prefs.is_pinned(k) { "Unpin" } else { "Pin favorite" }).unwrap_or("").to_string(),
        other => {
            let Some(n) = selected.and_then(|k| actor_node(snapshot, k)) else { return String::new() };
            match other {
                ActorCell::Kind => format!("Type: {} {}", n.kind.name(), n.key.id()),
                ActorCell::Role => format!("Role: {}", n.work_mode.label()),
                ActorCell::Wealth => format!("Wealth: {}", fmt_num(n.wealth)),
                ActorCell::Rolling => format!("Wealth ({}-day avg): {}", ROLLING_WINDOW_DAYS, fmt_num(n.rolling_wealth)),
                ActorCell::Cash => format!("Purse: {}", fmt_num(n.cash)),
                ActorCell::Relative => format!("Relative wealth: {:.0}%", n.relative_wealth * 100.0),
                ActorCell::Households if n.kind == crate::sim_bridge::ActorSummaryKind::Pop => {
                    format!("Households: {:.1} | Labor sold today: {}", n.households, fmt_num(n.labor_sold))
                }
                ActorCell::Activity => format!("Activity: {}", n.activity),
                ActorCell::Workers => {
                    let children = snapshot.actors.iter().filter(|m| m.parent == Some(n.key)).count();
                    format!("Orbiting workers and sub-actors: {children}")
                }
                _ => String::new(),
            }
        }
    }
}

/// Pinned actors grouped by kind, in Favorites order.
fn pinned_actor_groups(snapshot: &SimSnapshot, prefs: &ActorPrefs) -> Vec<(crate::sim_bridge::ActorSummaryKind, Vec<crate::sim_bridge::ActorKey>)> {
    use crate::sim_bridge::ActorSummaryKind::{Firm, Government, Institution, Pop};
    [Government, Institution, Firm, Pop]
        .into_iter()
        .map(|kind| {
            let keys: Vec<_> = snapshot.actors.iter().filter(|n| n.kind == kind && prefs.is_pinned(n.key)).map(|n| n.key).collect();
            (kind, keys)
        })
        .filter(|(_, keys)| !keys.is_empty())
        .collect()
}

/// Column header for the secondary metric of a pinned actor category.
pub fn pinned_actor_metric_header(kind: crate::sim_bridge::ActorSummaryKind) -> &'static str {
    use crate::sim_bridge::ActorSummaryKind::{Firm, Government, Institution, Pop};
    match kind {
        Government => "Balance",
        Institution => "Flw",
        Firm => "ROI",
        Pop => "SOL",
    }
}

/// Formatted secondary metric for a pinned actor (Pop SOL, Firm ROI,
/// Institution followers, Government daily balance).
pub fn pinned_actor_metric_value(n: &crate::sim_bridge::ActorNodeSnapshot) -> String {
    use crate::actor_summary::fmt_num;
    use crate::sim_bridge::ActorSummaryKind::{Firm, Government, Institution, Pop};
    match n.kind {
        Pop => n.sol.map(|s| format!("{s:.2}")).unwrap_or_else(|| "-".into()),
        Firm => n.roi.map(|r| format!("{:+.1}%", r * 100.0)).unwrap_or_else(|| "-".into()),
        Institution => n.followers.map(|f| format!("{f:.0}")).unwrap_or_else(|| "-".into()),
        Government => n.balance.map(|b| if b >= 0.0 { format!("+{}", fmt_num(b)) } else { fmt_num(b) }).unwrap_or_else(|| "-".into()),
    }
}

const PIN_WEALTH_W: f32 = 66.0;
const PIN_METRIC_W: f32 = 64.0;
const PIN_NAME_W: f32 = crate::FAVORITES_WIDTH - 16.0 - 2.0 - PIN_WEALTH_W - PIN_METRIC_W;

fn pinned_actor_rows(p: &mut ChildSpawnerCommands, snapshot: &SimSnapshot, groups: &[(crate::sim_bridge::ActorSummaryKind, Vec<crate::sim_bridge::ActorKey>)]) {
    use crate::sim_bridge::ActorSummaryKind::{Firm, Government, Institution, Pop};
    p.spawn((Node { margin: UiRect::top(px(10)), ..default() }, bevy::picking::Pickable::IGNORE)).with_child(label("Pinned Actors", 15.0, INK));
    if groups.is_empty() {
        p.spawn(label("pin any actor from its details", 12.0, MUTED));
    }
    for (kind, keys) in groups {
        let title = match kind {
            Government => "Governments",
            Institution => "Institutions",
            Firm => "Firms",
            Pop => "Pops",
        };
        let metric_hdr = pinned_actor_metric_header(*kind);
        p.spawn((
            Node {
                width: percent(100),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                margin: UiRect::top(px(4)),
                padding: UiRect::vertical(px(2)),
                border: UiRect::bottom(px(1)),
                ..default()
            },
            BorderColor::all(hex(INK)),
            bevy::picking::Pickable::IGNORE,
        ))
        .with_children(|hdr| {
            hdr.spawn((fixed_slot(PIN_NAME_W, JustifyContent::FlexStart), bevy::picking::Pickable::IGNORE))
                .with_child(label(title, 12.0, MUTED));
            hdr.spawn((fixed_slot(PIN_WEALTH_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
                .with_child(label("Wealth", 12.0, MUTED));
            hdr.spawn((fixed_slot(PIN_METRIC_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
                .with_child(label(metric_hdr, 12.0, MUTED));
        });
        for key in keys {
            let Some(n) = actor_node(snapshot, *key) else { continue };
            p.spawn((
                Button,
                UiAction::SelectActor(*key),
                Node { width: percent(100), flex_shrink: 0.0, align_items: AlignItems::Center, border: UiRect::bottom(px(1)), padding: UiRect::vertical(px(2)), ..default() },
                BorderColor::all(hex(PAPER_SHADE)),
                BackgroundColor(hex(CREAM)),
            ))
            .with_children(|row| {
                row.spawn((fixed_slot(PIN_NAME_W, JustifyContent::FlexStart), bevy::picking::Pickable::IGNORE)).with_children(|c| {
                    c.spawn((
                        Node { width: px(9), height: px(9), margin: UiRect::right(px(4)), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
                        BorderColor::all(hex(INK)),
                        BackgroundColor(hex(crate::actor_summary::actor_color(n))),
                        bevy::picking::Pickable::IGNORE,
                    ));
                    c.spawn(label(n.name.clone(), 12.0, INK));
                });
                row.spawn((fixed_slot(PIN_WEALTH_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
                    .with_child((label(crate::actor_summary::fmt_num(n.rolling_wealth), 12.0, INK), ActorCell::PinnedWealth(*key)));
                row.spawn((fixed_slot(PIN_METRIC_W, JustifyContent::FlexEnd), bevy::picking::Pickable::IGNORE))
                    .with_child((label(pinned_actor_metric_value(n), 12.0, INK), ActorCell::PinnedMetric(*key)));
            });
        }
    }
}

#[cfg(test)]
mod actor_prefs_tests {
    use super::*;
    use crate::sim_bridge::{ActorKey, ActorSummaryKind};

    #[test]
    fn pinning_actors_toggles_and_groups_by_kind() {
        let mut prefs = ActorPrefs::default();
        prefs.toggle(ActorKey::Firm(2));
        prefs.toggle(ActorKey::Pop(3));
        prefs.toggle(ActorKey::Government(1));
        assert!(prefs.is_pinned(ActorKey::Firm(2)));
        prefs.toggle(ActorKey::Firm(2));
        assert!(!prefs.is_pinned(ActorKey::Firm(2)), "second toggle unpins");
        prefs.toggle(ActorKey::Firm(4));
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        for _ in 0..30 {
            state.advance_turn();
        }
        let snap = SimSnapshot::capture(&state, "firm_tester", None);
        let mut prefs = ActorPrefs::default();
        for kind_pick in [ActorSummaryKind::Government, ActorSummaryKind::Institution, ActorSummaryKind::Firm, ActorSummaryKind::Pop] {
            if let Some(n) = snap.actors.iter().find(|n| n.kind == kind_pick) {
                prefs.toggle(n.key);
            }
        }
        let groups = pinned_actor_groups(&snap, &prefs);
        assert_eq!(groups.len(), prefs.pinned.len());
        let order: Vec<_> = groups.iter().map(|(k, _)| *k).collect();
        let mut sorted = order.clone();
        sorted.sort_by_key(|k| match k {
            ActorSummaryKind::Government => 0,
            ActorSummaryKind::Institution => 1,
            ActorSummaryKind::Firm => 2,
            ActorSummaryKind::Pop => 3,
        });
        assert_eq!(order, sorted, "governments, institutions, firms, pops");
    }
}

#[cfg(test)]
mod pass2_polish_tests {
    use super::*;

    fn mk_quote(good: usize, name: &str, price: f64, rolling_price: f64, offered: f64, rolling_offered: f64, sought: f64, rolling_sought: f64) -> GoodQuote {
        GoodQuote {
            good,
            name: name.into(),
            price,
            rolling_price,
            offered,
            rolling_offered,
            sought,
            rolling_sought,
            ..default()
        }
    }

    #[test]
    fn market_goods_table_defaults_alphabetical_and_sorts_avg_vs_daily() {
        let quotes = vec![
            mk_quote(1, "Wheat", 5.0, 4.0, 100.0, 80.0, 60.0, 90.0),
            mk_quote(2, "Bread", 3.0, 6.0, 50.0, 120.0, 110.0, 70.0),
            mk_quote(3, "Iron", 10.0, 2.0, 20.0, 40.0, 30.0, 50.0),
        ];
        let mut t = MarketGoodsTableState::default();
        assert_eq!(t.sort_col, MarketSortCol::Name);
        assert!(t.sort_asc);
        assert!(!t.use_daily);

        // Default: alphabetical ascending.
        let names: Vec<&str> = t.sorted_quotes(&quotes).iter().map(|q| q.name.as_str()).collect();
        assert_eq!(names, vec!["Bread", "Iron", "Wheat"]);

        // Sort by Price (Avg mode: Bread 6.0, Wheat 4.0, Iron 2.0).
        t.toggle_sort(MarketSortCol::Price);
        assert!(!t.sort_asc, "numeric columns start descending");
        let by_avg_price: Vec<&str> = t.sorted_quotes(&quotes).iter().map(|q| q.name.as_str()).collect();
        assert_eq!(by_avg_price, vec!["Bread", "Wheat", "Iron"]);

        // Toggle to Daily mode (Daily price: Iron 10.0, Wheat 5.0, Bread 3.0).
        t.toggle_mode();
        assert!(t.use_daily);
        let by_daily_price: Vec<&str> = t.sorted_quotes(&quotes).iter().map(|q| q.name.as_str()).collect();
        assert_eq!(by_daily_price, vec!["Iron", "Wheat", "Bread"]);

        // Sort by Supply (Daily: Wheat 100, Bread 50, Iron 20), then flip asc.
        t.toggle_sort(MarketSortCol::Supply);
        let by_sup_desc: Vec<&str> = t.sorted_quotes(&quotes).iter().map(|q| q.name.as_str()).collect();
        assert_eq!(by_sup_desc, vec!["Wheat", "Bread", "Iron"]);
        t.toggle_sort(MarketSortCol::Supply);
        let by_sup_asc: Vec<&str> = t.sorted_quotes(&quotes).iter().map(|q| q.name.as_str()).collect();
        assert_eq!(by_sup_asc, vec!["Iron", "Bread", "Wheat"]);

        // Sort by Demand (Avg mode: Wheat 90, Bread 70, Iron 50).
        t.toggle_mode();
        t.toggle_sort(MarketSortCol::Demand);
        let by_dem: Vec<&str> = t.sorted_quotes(&quotes).iter().map(|q| q.name.as_str()).collect();
        assert_eq!(by_dem, vec!["Wheat", "Bread", "Iron"]);
    }

    #[test]
    fn market_goods_table_sorts_by_volume_in_avg_and_daily_modes() {
        let mut quotes = vec![
            mk_quote(1, "Wheat", 5.0, 4.0, 100.0, 80.0, 60.0, 90.0),
            mk_quote(2, "Bread", 3.0, 6.0, 50.0, 120.0, 110.0, 70.0),
            mk_quote(3, "Iron", 10.0, 2.0, 20.0, 40.0, 30.0, 50.0),
        ];
        // Daily volume: Iron 30, Wheat 20, Bread 10.
        // Rolling (Avg) volume: Bread 25, Wheat 15, Iron 5.
        for (q, (daily, rolling)) in quotes.iter_mut().zip([(20.0, 15.0), (10.0, 25.0), (30.0, 5.0)]) {
            q.volume = daily;
            q.rolling_volume = rolling;
        }
        let mut t = MarketGoodsTableState::default();
        assert!(!t.use_daily);
        assert_eq!(t.volume_of(&quotes[0]), 15.0);
        t.toggle_sort(MarketSortCol::Volume);
        assert_eq!(t.sort_col, MarketSortCol::Volume);
        assert!(!t.sort_asc, "numeric columns start descending");
        let names = |t: &MarketGoodsTableState| t.sorted_quotes(&quotes).iter().map(|q| q.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&t), vec!["Bread", "Wheat", "Iron"]);
        t.toggle_sort(MarketSortCol::Volume);
        assert!(t.sort_asc);
        assert_eq!(names(&t), vec!["Iron", "Wheat", "Bread"]);

        // Daily mode uses the spot volume.
        t.toggle_mode();
        assert_eq!(t.volume_of(&quotes[0]), 20.0);
        assert_eq!(names(&t), vec!["Bread", "Wheat", "Iron"]);
        t.toggle_sort(MarketSortCol::Volume);
        assert!(!t.sort_asc);
        assert_eq!(names(&t), vec!["Iron", "Wheat", "Bread"]);
    }

    #[test]
    fn market_goods_headers_spell_out_supply_demand_and_volume_and_fit() {
        let titles: Vec<&str> = MARKET_TABLE_COLUMNS.iter().map(|c| c.0).collect();
        assert_eq!(titles, vec!["Good", "Price", "Supply", "Demand", "Volume"]);
        let cols: Vec<MarketSortCol> = MARKET_TABLE_COLUMNS.iter().map(|c| c.1).collect();
        assert_eq!(cols, vec![MarketSortCol::Name, MarketSortCol::Price, MarketSortCol::Supply, MarketSortCol::Demand, MarketSortCol::Volume]);
        // Columns exactly fill the widened sidebar's content box.
        let total: f32 = MARKET_TABLE_COLUMNS.iter().map(|c| c.2).sum();
        assert_eq!(total, MARKET_GOODS_BAR_W - 32.0);
        // Fira Mono at 12px is 7.2px per glyph; "Supply ^" / "Demand ^" /
        // "Volume ^" are 8 glyphs, plus 2px padding on each side.
        let widest_header = 8.0 * 7.2 + 4.0;
        for (title, _, w, _) in MARKET_TABLE_COLUMNS.iter().skip(1) {
            assert!(*w >= widest_header, "{title} column {w}px clips its sorted header");
        }
        // Longest good names (religious_services, longshoreman_labor) are
        // ~130px at 12px, plus the 8px swatch and 4px gap.
        assert!(MKT_GOOD_W >= 130.0 + 12.0, "Good column {MKT_GOOD_W}px clips long good names");
        // The legend clears the widened sidebar.
        assert_eq!(legend_left_for(true, MARKET_GOODS_BAR_W), 12.0 + MARKET_GOODS_BAR_W + 10.0);
        assert_eq!(legend_left_for(true, DETAIL_BAR_W), legend_left(true));
    }

    #[test]
    fn legends_start_collapsed_and_shift_right_of_left_sidebar() {
        let state = LegendState::default();
        assert!(!state.market_open);
        assert!(!state.actors_open);
        assert_eq!(legend_left(false), 12.0);
        assert!(legend_left(true) >= 392.0, "must clear the 380px left detail sidebar");
    }

    #[test]
    fn overview_rows_scope_cleanly_to_hub_quadrant_filters() {
        use crate::actor_summary::ActorFilter;
        let firms_rows: Vec<u8> = OVERVIEW_ROWS.iter().map(|&(_, i)| i).filter(|&i| overview_row_visible(i, ActorFilter::firms_only())).collect();
        let pops_rows: Vec<u8> = OVERVIEW_ROWS.iter().map(|&(_, i)| i).filter(|&i| overview_row_visible(i, ActorFilter::pops_only())).collect();
        let gov_rows: Vec<u8> = OVERVIEW_ROWS.iter().map(|&(_, i)| i).filter(|&i| overview_row_visible(i, ActorFilter::gov_and_institutions())).collect();
        assert_eq!(firms_rows, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(pops_rows, vec![6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(gov_rows, (13..=25).collect::<Vec<_>>());
    }
}

#[cfg(test)]
mod pass2_followup_tests {
    use super::*;
    use crate::sim_bridge::{ActorKey, ActorNodeSnapshot, ActorSummaryKind, WorkMode};

    fn dummy_actor(kind: ActorSummaryKind) -> ActorNodeSnapshot {
        ActorNodeSnapshot {
            key: match kind {
                ActorSummaryKind::Pop => ActorKey::Pop(1),
                ActorSummaryKind::Firm => ActorKey::Firm(2),
                ActorSummaryKind::Institution => ActorKey::Institution(3),
                ActorSummaryKind::Government => ActorKey::Government(4),
            },
            name: "Actor".into(),
            kind,
            wealth: 100.0,
            rolling_wealth: 100.0,
            cash: 50.0,
            relative_wealth: 0.5,
            parent: None,
            work_mode: WorkMode::Independent,
            households: 10.0,
            workers: 0,
            labor_sold: 0.0,
            activity: String::new(),
            subsistence_rate: 0.0,
            sol: if kind == ActorSummaryKind::Pop { Some(2.35) } else { None },
            roi: if kind == ActorSummaryKind::Firm { Some(0.145) } else { None },
            followers: if kind == ActorSummaryKind::Institution { Some(42.0) } else { None },
            balance: if kind == ActorSummaryKind::Government { Some(18.5) } else { None },
        }
    }

    #[test]
    fn pinned_actor_headers_and_metrics_label_sol_and_roi() {
        assert_eq!(pinned_actor_metric_header(ActorSummaryKind::Pop), "SOL");
        assert_eq!(pinned_actor_metric_header(ActorSummaryKind::Firm), "ROI");
        assert_eq!(pinned_actor_metric_header(ActorSummaryKind::Institution), "Flw");
        assert_eq!(pinned_actor_metric_header(ActorSummaryKind::Government), "Balance");

        assert_eq!(pinned_actor_metric_value(&dummy_actor(ActorSummaryKind::Pop)), "2.35");
        assert_eq!(pinned_actor_metric_value(&dummy_actor(ActorSummaryKind::Firm)), "+14.5%");
        assert_eq!(pinned_actor_metric_value(&dummy_actor(ActorSummaryKind::Institution)), "42");
        assert_eq!(pinned_actor_metric_value(&dummy_actor(ActorSummaryKind::Government)), "+18.5");
    }

    #[test]
    fn sim_snapshot_populates_pop_sol_and_firm_roi() {
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        for _ in 0..15 {
            state.advance_turn();
        }
        let snap = SimSnapshot::capture(&state, "Market Town", None);
        assert!(snap.actors.iter().any(|n| n.kind == ActorSummaryKind::Pop && n.sol.is_some()));
        assert!(snap.actors.iter().any(|n| n.kind == ActorSummaryKind::Firm && n.roi.is_some()));
    }
}
