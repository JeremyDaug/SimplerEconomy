//! # Shared Frame
//!
//! The collapsible tabular left detail bar (selected good or sector), and
//! the bottom bar: a steady news-style scrolling market ticker in a fixed
//! alphabetical order with fixed-width pills, and the right-side favorites
//! table.

use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::lens::{good_color, GoodPrefs, SelectedGood, OVERRIDE_SWATCHES};
use crate::lens_ui::{quote_of, trend_text};
use crate::palette::{hex, CREAM, INK, PAPER_SHADE, SAGE};
use crate::sim_bridge::{ActorCounts, GoodQuote, Sector, SimSnapshot, ROLLING_WINDOW_DAYS};
use crate::{AppMode, DetailBar, DetailBody, FavoritesZone, Selection, TickerTrack, TickerViewport, UiAction, View};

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

/// What the detail bar shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DetailKey {
    None,
    Good(usize),
    Sector(Sector),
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
    SectorLine(usize),
    PinLabel,
    PinButton,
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
        DetailCell::SectorLine(_) | DetailCell::PinButton | DetailCell::Swatch(_) => (String::new(), INK),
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

fn build_good_detail(p: &mut ChildSpawnerCommands, good: usize, prefs: &GoodPrefs) {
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
        small_button(row, "Close", UiAction::CloseGood, CREAM, 64.0);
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

/// What the frame last built, so it rebuilds only on structural changes.
#[derive(Default)]
pub struct FrameMemory {
    detail: Option<(DetailKey, bool)>,
    favs: Option<Vec<usize>>,
    ticker: Option<Vec<(usize, String)>>,
    /// Persistent per-world ticker order.
    order: TickerOrder,
}

/// # Refresh Frame
///
/// Rebuilds the left detail bar only when the selection changes, and
/// updates its table cells in place as days pass, so its Pin, Close, and
/// color buttons are never despawned under the pointer. Favorites and
/// ticker pills are likewise rebuilt only when the set of goods changes.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn refresh_frame(
    mut commands: Commands,
    snapshot: Res<SimSnapshot>,
    selection: Res<Selection>,
    selected_good: Res<SelectedGood>,
    prefs: Res<GoodPrefs>,
    view: Res<View>,
    mode: Res<State<AppMode>>,
    bodies: Query<Entity, With<DetailBody>>,
    mut bars: Query<&mut Node, (With<DetailBar>, Without<FavoritesZone>)>,
    mut titles: Query<(&crate::UiText, &mut Text), Without<DetailCell>>,
    favorites: Query<(Entity, Option<&Children>), With<FavoritesZone>>,
    tracks: Query<Entity, With<TickerTrack>>,
    mut cells: Query<(&DetailCell, &mut Text, Option<&mut TextColor>), Without<crate::UiText>>,
    mut cell_nodes: Query<(&DetailCell, &mut BackgroundColor, &mut Node), (Without<DetailBar>, Without<FavoritesZone>)>,
    mut last: Local<FrameMemory>,
) {
    let playing = *mode.get() == AppMode::Playing;
    let key = if !playing {
        DetailKey::None
    } else if let Some(g) = selected_good.0.filter(|g| quote_of(&snapshot, *g).is_some()) {
        DetailKey::Good(g)
    } else if *view == View::HomeHex {
        selection.sector.map(DetailKey::Sector).unwrap_or(DetailKey::None)
    } else {
        DetailKey::None
    };
    let show_lens_button = matches!(key, DetailKey::Sector(Sector::Market)) && *view == View::HomeHex;
    if last.detail.as_ref() != Some(&(key.clone(), show_lens_button)) {
        last.detail = Some((key.clone(), show_lens_button));
        for mut node in bars.iter_mut() {
            node.display = if key == DetailKey::None { Display::None } else { Display::Flex };
        }
        for body in bodies.iter() {
            commands.entity(body).despawn_related::<Children>();
            commands.entity(body).with_children(|p| match &key {
                DetailKey::Good(g) => build_good_detail(p, *g, &prefs),
                DetailKey::Sector(sector) => build_sector_detail(p, *sector, &snapshot),
                DetailKey::None => {}
            });
        }
    }
    for (kind, mut t) in titles.iter_mut() {
        if *kind == crate::UiText::DetailTitle {
            let s = match &key {
                DetailKey::Good(g) => quote_of(&snapshot, *g).map(|q| q.name.clone()).unwrap_or_default(),
                DetailKey::Sector(s) => s.name().to_string(),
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
        DetailKey::None => (None, None),
    };
    for (cell, mut t, color) in cells.iter_mut() {
        let (s, c) = cell_value(*cell, good_q, &snapshot, sector, &prefs);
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

    // Favorites: rebuild only when the pinned set (or which goods exist) changes.
    let pinned: Vec<GoodQuote> = snapshot
        .top_goods
        .iter()
        .chain(snapshot.auction_goods.iter())
        .filter(|q| prefs.favorites.contains(&q.good))
        .cloned()
        .collect();
    let favs: Vec<usize> = ticker_order(&pinned);
    if last.favs.as_ref() != Some(&favs) {
        last.favs = Some(favs.clone());
        for (zone, _) in favorites.iter() {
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
            });
        }
    }

    // Ticker: persistent order (alphabetical seed, newcomers appended at the
    // end, nothing dropped); rebuild only when the listed goods change.
    let order: Vec<usize> = last.order.update(&snapshot).to_vec();
    let listed: Vec<(usize, String)> = order
        .iter()
        .map(|g| (*g, quote_of(&snapshot, *g).map(|q| q.name.clone()).unwrap_or_else(|| format!("good {g}"))))
        .collect();
    if last.ticker.as_ref() != Some(&listed) {
        last.ticker = Some(listed.clone());
        for track in tracks.iter() {
            commands.entity(track).despawn_related::<Children>();
            commands.entity(track).with_children(|p| {
                if order.is_empty() {
                    p.spawn(label("No trades yet", 14.0, MUTED));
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

/// # Refresh Pills
///
/// Updates ticker and favorites pill contents (swatch, name, price,
/// trend) in place, so pills are never despawned under the pointer.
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

/// # Scroll Ticker
///
/// Advances the ticker track steadily and wraps it after one copy.
pub fn scroll_ticker(
    time: Res<Time>,
    mut tracks: Query<(&mut Node, &ComputedNode, &Children), With<TickerTrack>>,
    items: Query<(&PillGood, &ComputedNode)>,
) {
    for (mut node, computed, children) in tracks.iter_mut() {
        // Count the pills actually on the track, not the snapshot's goods.
        let n = children.iter().filter(|c| items.get(*c).is_ok()).count();
        let n = track_copy_len(n);
        if n == 0 {
            continue;
        }
        // Width of one copy: every pill has the same fixed width, so the
        // loop seam lands exactly where the second copy begins.
        let _ = (computed, items);
        let width = ticker_loop_width(n);
        let left = match node.left {
            Val::Px(x) => x,
            _ => 0.0,
        };
        let mut next = left - TICKER_SPEED * time.delta_secs();
        // A world reset can shrink the tape, so wrap as many copies as needed.
        while width > 1.0 && -next >= width {
            next += width;
        }
        node.left = px(next);
    }
}

/// Unused marker to keep viewport query type referenced.
#[allow(dead_code)]
fn _viewport_marker(_: &TickerViewport) {}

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
