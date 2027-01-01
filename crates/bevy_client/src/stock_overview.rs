//! # Stock Overview Screen
//!
//! The Overview tab of the Stock Market screen: aggregate charts, market
//! breadth, registry stages, and rankings of the listed firms. Its entities
//! and chart images exist only while the tab is visible, and are rebuilt
//! only when a new stock snapshot arrives.

use std::sync::Arc;

use bevy::ui_widgets::Button;

use super::*;
use crate::stock_overview_data::{average_volume, build_overview, StockOverviewDay};

const OW: usize = 720;
const OH: usize = 180;
const GREEN: u32 = 0x3E6B3A;

/// First [StockTip] index of the overview explanations.
pub(super) const OVERVIEW_TIP_BASE: usize = 100;

/// Hover explanations of the overview, from [OVERVIEW_TIP_BASE].
pub(super) const OVERVIEW_TIPS: [&str; 13] = [
    "Equal-weight index: the average share price of the firms listed on each day. Every listed firm counts the same, whatever its size. Charts keep up to 200 recorded days.",
    "Total listed market cap: for each listed firm, its share price times the shares held outside its own treasury, added together over all listed firms.",
    "Share volume: green bars are the shares of listed firms traded each day. The rust-colored line is the average daily volume over that day and the nine recorded days before it.",
    "Turnover: shares of listed firms traded in a day divided by all outstanding shares of the listed firms that day. Treasury shares are not outstanding. The 10-day figure divides the volume of the last 10 recorded days by their total outstanding shares.",
    "Listed firms: the number of live firms carrying a Share Registry module on each day.",
    "Registry stages: current listed firms by the Share Registry stage, the share the owner keeps: 80%, 60%, 40%, 20%, or 0% (a full public company).",
    "Listings and delistings: firms that gained or lost their Share Registry over the last 30 days, today included. Delistings include listed firms that closed. The first recorded day is the starting point.",
    "Market breadth today: listed firms whose share price rose (advancers), fell (decliners), or stayed the same since the previous recorded day. A firm with no previous price is left out.",
    "Aggregate dividend yield: the 30-day dividend yield of the listed firms, weighted by market cap. Yield is dividends per outstanding share paid over the last 30 recorded days, divided by the price; it is not annualized.",
    "Median P/E: the middle price-to-earnings ratio of the listed firms. P/E is market cap divided by earnings of the last 30 recorded days, scaled to a year. Firms without positive earnings are left out.",
    "Top gainers: the five listed firms whose share price rose the most since the previous recorded day, as a percentage. Click a firm to select it in Listings.",
    "Top losers: the five listed firms whose share price fell the most since the previous recorded day, as a percentage. Click a firm to select it in Listings.",
    "Most traded: the five listed firms with the most shares traded today. Click a firm to select it in Listings.",
];

/// Marks the Listings body and portfolio, hidden while Overview is shown.
#[derive(Component)]
pub struct StockListingsView;

/// Marks the Overview content.
#[derive(Component)]
pub struct StockOverviewRoot;

/// What the Overview has built.
#[derive(Default)]
pub struct OverviewMemory {
    root: Option<Entity>,
    built: Option<OverviewKey>,
    images: Vec<Handle<Image>>,
}

/// The snapshot and screen the Overview was built for.
struct OverviewKey {
    screen: Entity,
    day: u64,
    history: Arc<Vec<StockOverviewDay>>,
}

impl OverviewKey {
    /// # Matches
    ///
    /// Whether this key is the same screen and stock snapshot.
    fn matches(&self, screen: Entity, day: u64, history: &Arc<Vec<StockOverviewDay>>) -> bool {
        self.screen == screen && self.day == day && Arc::ptr_eq(&self.history, history)
    }
}

/// Which overview chart to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chart {
    Index,
    MarketCap,
    Listed,
    Volume,
    Turnover,
}

/// # Draw Overview Chart
///
/// Draws [chart] over [days] in the print style. Returns the canvas and
/// its value bounds.
fn draw_chart(chart: Chart, days: &[StockOverviewDay], avg: &[f64]) -> (Canvas, (f64, f64)) {
    let mut c = Canvas::new(OW, OH, CREAM);
    plot_frame(&mut c);
    let (l, r, t, b) = M;
    let (left, right, top, bottom) = (l + 4.0, OW as f32 - r - 4.0, t + 4.0, OH as f32 - b);
    let values: Vec<f64> = days
        .iter()
        .map(|d| match chart {
            Chart::Index => d.index,
            Chart::MarketCap => d.market_cap,
            Chart::Listed => d.listed as f64,
            Chart::Volume => d.volume,
            Chart::Turnover => d.turnover().unwrap_or(0.0),
        })
        .collect();
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(0.0, f64::max);
    let bounds = match chart {
        Chart::Index | Chart::MarketCap => {
            let b = nice_bounds(if lo.is_finite() { lo } else { 0.0 }, hi, false);
            (b.0.max(0.0), b.1)
        }
        Chart::Turnover => nice_bounds(0.0, if hi > 0.0 { hi } else { 0.01 }, true),
        Chart::Listed | Chart::Volume => nice_bounds(0.0, hi.max(1.0), true),
    };
    let n = values.len();
    if n == 0 {
        return (c, bounds);
    }
    let pts: Vec<(f32, f32)> = values
        .iter()
        .enumerate()
        .map(|(i, v)| (slot_center(i, n, left, right), value_y(*v, bounds.0, bounds.1, top, bottom)))
        .collect();
    if chart == Chart::Volume {
        let slot = (right - left) / n as f32;
        let bw = (slot * 0.4).max(1.0);
        for (x, y) in &pts {
            c.fill_rect(x - bw, *y, x + bw, bottom, SAGE, 0.9);
        }
        let line: Vec<(f32, f32)> = avg
            .iter()
            .enumerate()
            .map(|(i, v)| (slot_center(i, n, left, right), value_y(*v, bounds.0, bounds.1, top, bottom)))
            .collect();
        for w in line.windows(2) {
            c.line(w[0].0, w[0].1, w[1].0, w[1].1, 2.5, TERRACOTTA, 1.0);
        }
        if let Some(&(x, y)) = line.last() {
            c.dot(x, y, 3.0, TERRACOTTA);
        }
    } else {
        for w in pts.windows(2) {
            c.line(w[0].0, w[0].1, w[1].0, w[1].1, 2.0, SLATE, 1.0);
        }
        let (x, y) = pts[n - 1];
        c.dot(x, y, 3.0, TERRACOTTA);
    }
    (c, bounds)
}

/// # Format Axis
///
/// A compact axis value for [chart].
fn axis_value(chart: Chart, v: f64) -> String {
    match chart {
        Chart::Turnover => format!("{:.2}%", v * 100.0),
        Chart::Listed => format!("{v:.0}"),
        _ if v.abs() >= 10_000.0 => crate::good_details::fmt_axis(v),
        _ if v.abs() >= 100.0 || chart == Chart::Volume => format!("{v:.0}"),
        _ => format!("{v:.2}"),
    }
}

/// # Card
///
/// A bordered print-style panel of equal width within its row.
fn card() -> impl Bundle {
    (
        Node {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_basis: px(0),
            min_width: px(0),
            padding: UiRect::axes(px(8), px(5)),
            border: UiRect::all(px(1)),
            row_gap: px(2),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(hex(PAPER_SHADE)),
    )
}

/// # Row
///
/// A horizontal row of overview panels.
fn row(flex: f32, min_height: f32) -> Node {
    Node {
        width: percent(100),
        column_gap: px(8),
        flex_grow: flex,
        flex_shrink: 0.0,
        min_height: px(min_height),
        ..default()
    }
}

/// # Tip
///
/// The hover explanation [i] of [OVERVIEW_TIPS].
fn tip(i: usize) -> StockTip {
    StockTip(OVERVIEW_TIP_BASE + i)
}

/// # Metric
///
/// Spawns a metric panel with a title, a value, and a detail line.
fn metric(p: &mut ChildSpawnerCommands, title: &str, value: String, detail: String, t: usize) {
    p.spawn((card(), tip(t))).with_children(|c| {
        c.spawn(label(title, 11.0, MUTED));
        c.spawn((label(value, 17.0, INK), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
        c.spawn((label(detail, 11.0, MUTED), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
    });
}

/// # Chart Panel
///
/// Spawns one chart with its title and axes.
fn chart_panel(p: &mut ChildSpawnerCommands, chart: Chart, title: String, t: usize, image: Handle<Image>, bounds: (f64, f64), days: &[StockOverviewDay]) {
    p.spawn(card()).with_children(|c| {
        c.spawn((tip(t), Node { flex_shrink: 0.0, overflow: Overflow::clip(), ..default() }))
            .with_child((label(title, 13.0, INK), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
        c.spawn(Node { flex_grow: 1.0, min_height: px(112), margin: UiRect::top(px(3)), column_gap: px(4), ..default() })
            .with_children(|plot| {
                plot.spawn(Node { width: px(48), position_type: PositionType::Relative, flex_shrink: 0.0, ..default() })
                    .with_children(|axis| {
                        // Top, middle, and bottom of the plot.
                        for k in [0, 2, 4] {
                            let frac = (M.2 + (OH as f32 - M.2 - M.3) * k as f32 / 4.0) / OH as f32;
                            let v = bounds.1 - (bounds.1 - bounds.0) * k as f64 / 4.0;
                            axis.spawn((
                                label(axis_value(chart, v), 10.0, INK),
                                TextLayout::new(Justify::Left, LineBreak::NoWrap),
                                Node { position_type: PositionType::Absolute, right: px(2), top: percent(frac * 100.0), margin: UiRect::top(px(-6)), ..default() },
                            ));
                        }
                    });
                plot.spawn((
                    ImageNode::new(image),
                    Node { flex_grow: 1.0, min_width: px(0), width: percent(100), height: percent(100), border: UiRect::all(px(1)), ..default() },
                    BorderColor::all(hex(INK)),
                ));
            });
        c.spawn(Node { margin: UiRect::left(px(52)), justify_content: JustifyContent::SpaceBetween, height: px(14), flex_shrink: 0.0, ..default() })
            .with_children(|axis| {
                if let (Some(first), Some(last)) = (days.first(), days.last()) {
                    axis.spawn(label(format!("Day {}", first.day), 10.0, MUTED));
                    if days.len() > 2 {
                        axis.spawn(label(format!("Day {}", days[(days.len() - 1) / 2].day), 10.0, MUTED));
                    }
                    if days.len() > 1 {
                        axis.spawn(label(format!("Day {}", last.day), 10.0, MUTED));
                    }
                }
            });
    });
}

/// # Ranking Panel
///
/// Spawns a ranking whose firms open in the Listings tab when clicked.
/// [kind] 0 and 1 show the price change, 2 shows today's volume.
fn ranking(p: &mut ChildSpawnerCommands, title: &str, rows: &[StockRow], kind: usize) {
    p.spawn(card()).with_children(|c| {
        c.spawn((tip(10 + kind), Node { flex_shrink: 0.0, border: UiRect::bottom(px(1)), padding: UiRect::bottom(px(2)), ..default() }, BorderColor::all(hex(INK))))
            .with_child(label(title, 13.0, INK));
        if rows.is_empty() {
            c.spawn(label("None today.", 12.0, MUTED));
        }
        for (i, r) in rows.iter().enumerate() {
            c.spawn((
                Button,
                UiAction::StockOverviewFirm(r.firm),
                Node {
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: px(6),
                    padding: UiRect::axes(px(4), px(1)),
                    flex_shrink: 0.0,
                    ..default()
                },
                BackgroundColor(hex(if i % 2 == 0 { CREAM } else { ROW_ALT })),
            ))
            .with_children(|line| {
                line.spawn(Node { flex_grow: 1.0, min_width: px(0), overflow: Overflow::clip(), ..default() })
                    .insert(bevy::picking::Pickable::IGNORE)
                    .with_child((label(format!("{}. {}", i + 1, r.name), 12.0, INK), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
                let (text, color) = match kind {
                    0 => (format!("{}   {}", fmt_price(r.price), fmt_change(r.change)), GREEN),
                    1 => (format!("{}   {}", fmt_price(r.price), fmt_change(r.change)), TERRACOTTA),
                    _ => (format!("{:.0} shares", r.volume), INK),
                };
                line.spawn((label(text, 12.0, color), TextLayout::new(Justify::Left, LineBreak::NoWrap)));
            });
        }
    });
}

/// # Format Turnover
///
/// Turnover as a percentage with two decimals, or "-" when unknown.
fn fmt_turnover(v: Option<f64>) -> String {
    match v {
        Some(t) if t.is_finite() => format!("{:.2}%", t * 100.0),
        _ => "-".into(),
    }
}

/// # Refresh Stock Overview
///
/// Shows the chosen tab and builds the Overview only while it is visible.
/// Unchanged frames do no drawing.
#[allow(clippy::too_many_arguments)]
pub fn refresh_stock_overview(
    mut commands: Commands,
    state: Res<StockMarketState>,
    mode: Res<State<crate::AppMode>>,
    snapshot: Res<SimSnapshot>,
    mut images: ResMut<Assets<Image>>,
    roots: Query<Entity, With<StockRoot>>,
    mut listings: Query<&mut Node, With<StockListingsView>>,
    overviews: Query<&ScrollPosition, With<StockOverviewRoot>>,
    mut mem: Local<OverviewMemory>,
) {
    let playing = *mode.get() == crate::AppMode::Playing;
    let open = state.open && playing;
    let visible = open && state.overview;
    let want = if state.overview { Display::None } else { Display::Flex };
    for mut node in listings.iter_mut() {
        if node.display != want {
            node.display = want;
        }
    }
    if !visible {
        mem.built = None;
        if let Some(e) = mem.root.take() {
            if overviews.get(e).is_ok() {
                commands.entity(e).despawn();
            }
        }
        mem.root = None;
        for h in mem.images.drain(..) {
            images.remove(&h);
        }
        return;
    }
    let Ok(screen) = roots.single() else { return };
    let Some(s) = snapshot.stock.as_ref() else { return };
    if mem.built.as_ref().is_some_and(|k| k.matches(screen, s.day, &s.overview))
        && mem.root.is_some_and(|e| overviews.get(e).is_ok())
    {
        return;
    }
    let mut scroll = ScrollPosition::default();
    if let Some(e) = mem.root.take() {
        if let Ok(old) = overviews.get(e) {
            scroll = old.clone();
            commands.entity(e).despawn();
        }
    }
    let days: &[StockOverviewDay] = &s.overview;
    let avg = average_volume(days);
    let o = build_overview(&s.rows, days);
    let today = days.last().copied().unwrap_or_default();
    let charts = [
        (Chart::Index, 0, format!("Equal-weight index: {}", fmt_price(today.index))),
        (Chart::MarketCap, 1, format!("Total listed market cap: {}", fmt_price(today.market_cap))),
        (Chart::Listed, 4, format!("Listed firms: {}", today.listed)),
        (Chart::Volume, 2, format!("Share volume: {:.0} (10-day avg {:.1})", today.volume, avg.last().copied().unwrap_or(0.0))),
        (Chart::Turnover, 3, format!("Turnover: {} (10-day {:.2}%)", fmt_turnover(today.turnover()), o.turnover_10.unwrap_or(0.0) * 100.0)),
    ];
    let mut drawn = Vec::new();
    for (i, (chart, t, title)) in charts.into_iter().enumerate() {
        let (canvas, bounds) = draw_chart(chart, days, &avg);
        let image = if let Some(h) = mem.images.get(i).cloned() {
            if let Some(mut img) = images.get_mut(&h) {
                *img = canvas.image();
            }
            h
        } else {
            let h = images.add(canvas.image());
            mem.images.push(h.clone());
            h
        };
        drawn.push((chart, t, title, image, bounds));
    }
    let mut content = commands.spawn((
        StockOverviewRoot,
        StockScroll,
        scroll,
        Node {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: px(0),
            row_gap: px(8),
            overflow: Overflow::scroll_y(),
            ..default()
        },
    ));
    content.with_children(|p| {
        p.spawn(row(0.0, 0.0)).with_children(|m| {
            metric(m, "Advancers / decliners today", format!("{} up / {} down", o.advancers, o.decliners), format!("{} unchanged", o.unchanged), 7);
            metric(m, "Last 30 days", format!("{} listed / {} delisted", o.listings_30, o.delistings_30), "Listings and delistings".into(), 6);
            metric(m, "Turnover today", fmt_turnover(today.turnover()), format!("{:.0} of {:.0} outstanding shares", today.volume, today.outstanding), 3);
            metric(m, "Aggregate dividend yield", fmt_percent(o.dividend_yield), "Last 30 days, weighted by market cap".into(), 8);
            metric(m, "Median P/E", o.median_pe.map_or_else(|| "-".into(), |v| format!("{v:.1}")), "Listed firms with positive earnings".into(), 9);
        });
        for (g, list) in drawn.chunks(3).enumerate() {
            p.spawn(row(1.0, 160.0)).with_children(|charts_row| {
                for (chart, t, title, image, bounds) in list {
                    chart_panel(charts_row, *chart, title.clone(), *t, image.clone(), *bounds, days);
                }
                if g == 1 {
                    charts_row.spawn((card(), tip(5))).with_children(|c| {
                        c.spawn(label("Listed firms by registry stage", 13.0, INK));
                        let total: usize = o.stages.iter().sum();
                        for (i, stage) in simpler_economy::game::econ_module::RegistryStage::ALL.iter().enumerate() {
                            let n = o.stages[i];
                            let frac = if total > 0 { n as f32 / total as f32 } else { 0.0 };
                            c.spawn(Node { align_items: AlignItems::Center, column_gap: px(8), flex_grow: 1.0, min_height: px(18), ..default() })
                                .with_children(|line| {
                                    line.spawn((label(stage.label(), 12.0, INK), Node { width: px(38), flex_shrink: 0.0, ..default() }));
                                    line.spawn((Node { flex_grow: 1.0, height: px(12), border: UiRect::all(px(1)), ..default() }, BorderColor::all(hex(PAPER_SHADE))))
                                        .with_child((Node { width: percent(frac * 100.0), height: percent(100), ..default() }, BackgroundColor(hex(SAGE))));
                                    line.spawn((label(n.to_string(), 12.0, INK), Node { width: px(30), flex_shrink: 0.0, justify_content: JustifyContent::FlexEnd, ..default() }, TextLayout::new(Justify::Left, LineBreak::NoWrap)));
                                });
                        }
                        c.spawn((label(format!("Last 30 days: +{} listings, -{} delistings", o.listings_30, o.delistings_30), 11.0, MUTED), tip(6)));
                    });
                }
            });
        }
        p.spawn(row(0.0, 0.0)).with_children(|r| {
            ranking(r, "Top gainers today", &o.gainers, 0);
            ranking(r, "Top losers today", &o.losers, 1);
            ranking(r, "Most traded today", &o.most_traded, 2);
        });
    });
    let e = content.id();
    commands.entity(screen).add_child(e);
    mem.root = Some(e);
    mem.built = Some(OverviewKey { screen, day: s.day, history: s.overview.clone() });
}
