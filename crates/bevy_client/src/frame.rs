//! # Shared Frame
//!
//! The collapsible tabular left detail bar (selected good or sector), and
//! the bottom bar: a docked favorites zone plus a steady news-style
//! scrolling market ticker.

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

/// A table: a title and rows of cells. The last numeric columns are right aligned.
fn table(p: &mut ChildSpawnerCommands, title: &str, header: Option<&[&str]>, rows: &[Vec<(String, u32)>]) {
    p.spawn(label(title, 15.0, INK));
    p.spawn((
        Node {
            flex_direction: FlexDirection::Column,
            border: UiRect::all(px(1)),
            width: percent(100),
            ..default()
        },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|t| {
        let cols = rows.first().map(|r| r.len()).unwrap_or(2);
        let mut all: Vec<(Vec<(String, u32)>, bool)> = Vec::new();
        if let Some(h) = header {
            all.push((h.iter().map(|s| (s.to_string(), INK)).collect(), true));
        }
        for r in rows {
            all.push((r.clone(), false));
        }
        for (i, (cells, is_header)) in all.into_iter().enumerate() {
            t.spawn((
                Node {
                    width: percent(100),
                    border: UiRect::bottom(px(1)),
                    ..default()
                },
                BorderColor::all(hex(PAPER_SHADE)),
                BackgroundColor(hex(if is_header { PAPER_SHADE } else if i % 2 == 0 { CREAM } else { 0xEFE8D8 })),
            ))
            .with_children(|row| {
                let n = cells.len().max(1);
                for (c, (text, color)) in cells.into_iter().enumerate() {
                    let numeric = c > 0 && n >= 2;
                    row.spawn(Node {
                        width: percent(if c == 0 { 100.0 / cols as f32 + 8.0 } else { 92.0 / (cols as f32 - 1.0).max(1.0) - 8.0 / (cols as f32 - 1.0).max(1.0) }),
                        padding: UiRect::axes(px(6), px(3)),
                        justify_content: if numeric { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
                        ..default()
                    })
                    .with_child(label(text, 13.0, color));
                }
            });
        }
    });
}

fn cell(s: impl Into<String>) -> (String, u32) {
    (s.into(), INK)
}

fn participants_rows(q: &GoodQuote) -> Vec<Vec<(String, u32)>> {
    let row = |name: &str, shape: &str, c: ActorCounts| vec![cell(format!("{name} ({shape})")), cell(c.buyers.to_string()), cell(c.sellers.to_string())];
    vec![
        row("Pops", "points", q.pops),
        row("Firms", "bricks", q.firms),
        row("Government", "stars", q.government),
        row("Institutions", "cylinders", q.institutions),
        row("Foreign", "diamonds", q.foreign),
        vec![cell("All"), cell(q.buyers().to_string()), cell(q.sellers().to_string())],
    ]
}

/// What the detail bar shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DetailKey {
    None,
    Good(usize),
    Sector(Sector),
}

/// # Refresh Frame
///
/// Rebuilds the left detail bar when the selection or its data changes,
/// and rebuilds favorites and ticker items when goods or prefs change.
#[allow(clippy::too_many_arguments)]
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
    mut titles: Query<(&crate::UiText, &mut Text)>,
    favorites: Query<Entity, With<FavoritesZone>>,
    tracks: Query<Entity, With<TickerTrack>>,
    mut last: Local<Option<String>>,
    mut last_ticker: Local<Option<String>>,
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
    // Data fingerprint so tables refresh as days pass.
    let fingerprint = format!("{:?}|{}|{:?}|{:?}|{}", key, snapshot.day, prefs.favorites, prefs.colors, snapshot.example_name);
    let show_lens_button = matches!(key, DetailKey::Sector(Sector::Market)) && *view == View::HomeHex;
    let stamp = format!("{fingerprint}|{show_lens_button}");
    if last.as_ref() != Some(&stamp) {
        *last = Some(stamp);
        for mut node in bars.iter_mut() {
            node.display = if key == DetailKey::None { Display::None } else { Display::Flex };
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
        for body in bodies.iter() {
            commands.entity(body).despawn_related::<Children>();
            commands.entity(body).with_children(|p| match &key {
                DetailKey::Good(g) => {
                    let Some(q) = quote_of(&snapshot, *g) else { return };
                    let good = *g;
                    let fav = prefs.favorites.contains(&good);
                    p.spawn(Node { column_gap: px(6), align_items: AlignItems::Center, ..default() }).with_children(|row| {
                        small_button(row, if fav { "Unpin favorite" } else { "Pin favorite" }, UiAction::ToggleFavorite(good), if fav { 0xF1DFA8 } else { CREAM }, 120.0);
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
                                Node { width: px(26), height: px(26), border: UiRect::all(px(if active { 3 } else { 1 })), ..default() },
                                BorderColor::all(hex(INK)),
                                BackgroundColor(hex(c)),
                            ));
                        }
                    });
                    let cur = &snapshot.currency_name;
                    let trend_col = trend_color(q.trend_pct);
                    table(
                        p,
                        "Pricing & Trend",
                        None,
                        &[
                            vec![cell("Spot price"), cell(format!("{:.3} {cur}", q.price))],
                            vec![cell(format!("{ROLLING_WINDOW_DAYS}d rolling price")), cell(format!("{:.3} {cur}", q.rolling_price))],
                            vec![cell(format!("Multi-day trend ({ROLLING_WINDOW_DAYS}d)")), (trend_text(q.trend_pct), trend_col)],
                            vec![cell("Day change"), (format!("{:+.3}", q.change), trend_color(q.change))],
                            vec![cell("Market trend"), (format!("{:+.2}% / day", q.price_trend * 100.0), trend_color(q.price_trend))],
                        ],
                    );
                    table(
                        p,
                        "Volume & Flow",
                        None,
                        &[
                            vec![cell(format!("{ROLLING_WINDOW_DAYS}d rolling volume")), cell(format!("{:.1}", q.rolling_volume))],
                            vec![cell("Spot volume"), cell(format!("{:.1}", q.volume))],
                            vec![cell("Market share"), cell(format!("{:.1}%", q.market_share))],
                            vec![cell(format!("{ROLLING_WINDOW_DAYS}d rolling production")), cell(format!("{:.1}", q.rolling_production))],
                            vec![cell("Production today"), cell(format!("{:.1}", q.production))],
                            vec![cell("Consumption today"), cell(format!("{:.1}", q.consumption))],
                            vec![cell("Stock"), cell(format!("{:.1}", q.stock))],
                            vec![cell("Offered / sought today"), cell(format!("{:.1} / {:.1}", q.offered, q.sought))],
                        ],
                    );
                    table(p, "Market Participants", Some(&["Actor (shape)", "Buyers", "Sellers"]), &participants_rows(q));
                }
                DetailKey::Sector(sector) => {
                    let sum = snapshot.sector(*sector);
                    let rows: Vec<Vec<(String, u32)>> = sum
                        .lines
                        .iter()
                        .map(|line| match line.split_once(": ") {
                            Some((k, v)) => vec![cell(k), cell(v)],
                            None => vec![cell(line), cell("")],
                        })
                        .collect();
                    table(p, "Sector", Some(&["Metric", "Value"]), &rows);
                    if *sector == Sector::Market {
                        p.spawn(label("Click Market again or use Open Market Lens.", 13.0, MUTED));
                    }
                }
                DetailKey::None => {}
            });
        }
    }

    // Favorites and ticker.
    let ticker_key = format!(
        "{}|{:?}|{:?}|{}",
        snapshot.day,
        prefs.favorites,
        prefs.colors,
        snapshot.top_goods.iter().map(|q| format!("{}{:.3}{:.2}", q.good, q.rolling_price, q.trend_pct)).collect::<Vec<_>>().join(",")
    );
    if last_ticker.as_ref() != Some(&ticker_key) {
        *last_ticker = Some(ticker_key);
        for zone in favorites.iter() {
            commands.entity(zone).despawn_related::<Children>();
            commands.entity(zone).with_children(|p| {
                p.spawn(label("Favorites:", 14.0, INK));
                let favs: Vec<&GoodQuote> = snapshot.top_goods.iter().filter(|q| prefs.favorites.contains(&q.good)).collect();
                if favs.is_empty() {
                    p.spawn(label("none pinned", 13.0, MUTED));
                }
                for q in favs {
                    pill(p, q, &prefs, true);
                }
            });
        }
        for track in tracks.iter() {
            commands.entity(track).despawn_related::<Children>();
            commands.entity(track).with_children(|p| {
                if snapshot.top_goods.is_empty() {
                    p.spawn(label("No trades yet", 14.0, MUTED));
                }
                // Two copies so the scroll loops seamlessly.
                for _ in 0..2 {
                    for q in &snapshot.top_goods {
                        pill(p, q, &prefs, false);
                    }
                }
            });
        }
    }
    let _ = SAGE;
}

fn pill(p: &mut ChildSpawnerCommands, q: &GoodQuote, prefs: &GoodPrefs, favorite: bool) {
    p.spawn((
        Button,
        UiAction::SelectGood(q.good),
        Node {
            align_items: AlignItems::Center,
            column_gap: px(5),
            padding: UiRect::axes(px(6), px(3)),
            border: UiRect::all(px(1)),
            ..default()
        },
        BorderColor::all(hex(PAPER_SHADE)),
        BackgroundColor(hex(if favorite { 0xF7EFDA } else { CREAM })),
    ))
    .with_children(|b| {
        b.spawn((
            Node { width: px(10), height: px(10), border: UiRect::all(px(1)), ..default() },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(badge_color(prefs, q.good))),
            bevy::picking::Pickable::IGNORE,
        ));
        let name_color = prefs.colors.get(&q.good).copied().unwrap_or(INK);
        b.spawn(label(q.name.clone(), 14.0, name_color));
        b.spawn(label(format!("{:.2}", q.rolling_price), 14.0, INK));
        b.spawn(label(trend_text(q.trend_pct), 14.0, trend_color(q.trend_pct)));
    });
}

/// # Scroll Ticker
///
/// Advances the ticker track steadily and wraps it after one copy.
pub fn scroll_ticker(
    time: Res<Time>,
    mut tracks: Query<(&mut Node, &ComputedNode, &Children), With<TickerTrack>>,
    items: Query<&ComputedNode>,
    goods: Res<SimSnapshot>,
) {
    let n = goods.top_goods.len();
    for (mut node, computed, children) in tracks.iter_mut() {
        if n == 0 || children.len() < n * 2 {
            continue;
        }
        // Width of one copy: from the first item to the first item of the second copy.
        let scale = computed.inverse_scale_factor();
        let mut width = 0.0;
        let gap = 22.0;
        for c in children.iter().take(n) {
            if let Ok(cn) = items.get(c) {
                width += cn.size().x * cn.inverse_scale_factor() + gap;
            }
        }
        let _ = scale;
        let left = match node.left {
            Val::Px(x) => x,
            _ => 0.0,
        };
        let mut next = left - TICKER_SPEED * time.delta_secs();
        if width > 1.0 && -next >= width {
            next += width;
        }
        node.left = px(next);
    }
}

/// Unused marker to keep viewport query type referenced.
#[allow(dead_code)]
fn _viewport_marker(_: &TickerViewport) {}
