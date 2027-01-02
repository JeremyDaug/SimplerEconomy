//! # Expanded Good Details
//!
//! Pass 2 data screen for one good: header with the good's controls, KPI
//! strip, price history line chart over a daily volume / supply / demand
//! bar chart (both drawn as crisp RGBA images with native text axis
//! labels), and aligned tables for the actor breakdown, top actors, and
//! the processes that make or draw the good.
//!
//! Every number comes from the snapshot and its good detail, which the
//! sim thread builds only for the good being inspected.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::ui_widgets::Button;

use crate::frame::badge_color;
use crate::lens::{GoodPrefs, HiddenGoods, OVERRIDE_SWATCHES};
use crate::lens_ui::quote_of;
use crate::palette::{hex, CREAM, INK, PAPER_SHADE, SAGE, SLATE, TERRACOTTA};
use crate::sim_bridge::{ActorGoodRow, GoodDaySample, GoodDetailSnapshot, ProcessLink, SimSnapshot, ROLLING_WINDOW_DAYS};
use crate::UiAction;

const UP: u32 = 0x2E7D32;
const DOWN: u32 = 0xB3261E;
const MUTED: u32 = 0x5E5952;
const ROW_ALT: u32 = 0xEFE8D8;
const ACTIVE: u32 = 0xF1DFA8;

/// Plot image size in pixels (1:1 with UI pixels, so lines stay crisp).
pub const PLOT_W: usize = 1000;
pub const PRICE_PLOT_H: usize = 230;
pub const VOLUME_PLOT_H: usize = 170;
/// Width of the Y-axis label column beside each plot.
const Y_AXIS_W: f32 = 64.0;

/// # Timeframe
///
/// How many recent days the charts show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Timeframe {
    D30,
    #[default]
    D90,
    All,
}

impl Timeframe {
    pub fn days(self) -> Option<usize> {
        match self {
            Timeframe::D30 => Some(30),
            Timeframe::D90 => Some(90),
            Timeframe::All => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Timeframe::D30 => "30d",
            Timeframe::D90 => "90d",
            Timeframe::All => "All",
        }
    }
}

/// # Expanded Details
///
/// State of the Expanded Good Details screen.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpandedDetails {
    /// The good shown, or None while the screen is closed.
    pub good: Option<usize>,
    /// True when Back / Esc should return to the Market Lens.
    pub from_lens: bool,
    pub timeframe: Timeframe,
}

impl Default for ExpandedDetails {
    fn default() -> Self {
        ExpandedDetails { good: None, from_lens: false, timeframe: Timeframe::D90 }
    }
}

impl ExpandedDetails {
    pub fn is_open(&self) -> bool {
        self.good.is_some()
    }
}

/// The screen root.
#[derive(Component)]
pub struct ExpandedRoot;

/// The vertically scrollable body holding charts and tables.
#[derive(Component)]
pub struct ExpandedScroll;

/// Container rebuilt when the shown good or its structure changes.
#[derive(Component)]
pub struct ExpandedBody;

/// Which chart an image node shows.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind {
    Price,
    Volume,
}

/// A text label placed by the chart renderer (axis ticks).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartLabel {
    PriceY(usize),
    PriceX(usize),
    VolumeY(usize),
    VolumeX(usize),
}

/// Live text in the expanded screen, updated in place.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpandedText {
    Title,
    Badge,
    Subtitle,
    Kpi(usize),
    KpiSub(usize),
    PriceNote,
    VolumeNote,
    Status,
}

/// Elements whose highlight tracks state.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpandedMark {
    Pin,
    Hide,
    Timeframe(Timeframe),
    Swatch(u32),
    SwatchBox,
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

fn button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, width: f32, mark: Option<ExpandedMark>, owner: Option<GoodButton>) {
    let mut e = p.spawn((
        Button,
        action,
        Node {
            min_width: px(width),
            height: px(28),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(5)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(CREAM)),
    ));
    if let Some(m) = mark {
        e.insert(m);
    }
    if let Some(o) = owner {
        e.insert(o);
    }
    e.with_child(label(text, 14.0, INK));
}

// ---------- chart geometry (pure, unit tested) ----------

/// # Slice History
///
/// The samples a timeframe shows: the last 30 or 90 days, or all kept days.
pub fn slice_history(history: &[GoodDaySample], tf: Timeframe) -> &[GoodDaySample] {
    match tf.days() {
        Some(n) if history.len() > n => &history[history.len() - n..],
        _ => history,
    }
}

/// # Nice Bounds
///
/// Axis bounds covering the range with a little padding. Handles empty,
/// flat, and negative ranges; always returns max > min.
pub fn nice_bounds(lo: f64, hi: f64, include_zero: bool) -> (f64, f64) {
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 1.0);
    }
    let (mut lo, mut hi) = (lo.min(hi), lo.max(hi));
    if include_zero {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    if (hi - lo).abs() < 1e-12 {
        let pad = if hi.abs() > 1e-12 { hi.abs() * 0.1 } else { 1.0 };
        if !(include_zero && lo >= 0.0) {
            lo -= pad;
        }
        hi += pad;
    } else if !include_zero {
        let pad = (hi - lo) * 0.08;
        lo -= pad;
        hi += pad;
    } else {
        hi += (hi - lo) * 0.08;
    }
    (lo, hi)
}

/// Price axis bounds over the price and rolling average of the samples.
pub fn price_bounds(samples: &[GoodDaySample]) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for s in samples {
        for v in [s.price, s.rolling_avg] {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    if lo == f64::INFINITY {
        return (0.0, 1.0);
    }
    nice_bounds(lo, hi, false)
}

/// Volume axis bounds over volume, offered, and sought.
pub fn volume_bounds(samples: &[GoodDaySample]) -> (f64, f64) {
    let mut hi = 0.0f64;
    for s in samples {
        for v in [s.volume, s.offered, s.sought] {
            if v.is_finite() {
                hi = hi.max(v);
            }
        }
    }
    nice_bounds(0.0, hi, true)
}

/// X pixel of sample `i` of `n`, centered in its slot across the plot.
pub fn slot_center(i: usize, n: usize, left: f32, right: f32) -> f32 {
    let n = n.max(1) as f32;
    left + (right - left) * (i as f32 + 0.5) / n
}

/// Y pixel of value `v` between bounds, top at `top`.
pub fn value_y(v: f64, lo: f64, hi: f64, top: f32, bottom: f32) -> f32 {
    let t = if (hi - lo).abs() < 1e-12 { 0.5 } else { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32 };
    bottom - (bottom - top) * t
}

/// Formats an axis value compactly.
pub fn fmt_axis(v: f64) -> String {
    let a = v.abs();
    if a >= 10_000.0 {
        format!("{:.1}k", v / 1000.0)
    } else if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
}

fn fmt_units(v: f64) -> String {
    if v.abs() >= 10_000.0 {
        format!("{:.1}k", v / 1000.0)
    } else {
        format!("{v:.1}")
    }
}

// ---------- RGBA canvas ----------

/// A small RGBA canvas for chart plots.
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Largest chart texture side. Common GPU limits are 8192 or higher.
pub const MAX_CHART_SIDE: usize = 8192;

/// # Chart Side
///
/// Clamps a chart texture side to 1..=MAX_CHART_SIDE so a zero or huge
/// size cannot allocate an empty or oversized image.
pub fn chart_side(side: usize) -> usize {
    side.clamp(1, MAX_CHART_SIDE)
}

impl Canvas {
    pub fn new(w: usize, h: usize, bg: u32) -> Self {
        let w = chart_side(w);
        let h = chart_side(h);
        let [r, g, b] = rgb(bg);
        let mut px = vec![0u8; w * h * 4];
        for p in px.chunks_exact_mut(4) {
            p.copy_from_slice(&[r, g, b, 255]);
        }
        Canvas { w, h, px }
    }

    pub fn blend(&mut self, x: i64, y: i64, color: u32, alpha: f32) {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 || alpha <= 0.0 {
            return;
        }
        let a = alpha.min(1.0);
        let [r, g, b] = rgb(color);
        let i = (y as usize * self.w + x as usize) * 4;
        let mix = |dst: u8, src: u8| (dst as f32 * (1.0 - a) + src as f32 * a).round() as u8;
        self.px[i] = mix(self.px[i], r);
        self.px[i + 1] = mix(self.px[i + 1], g);
        self.px[i + 2] = mix(self.px[i + 2], b);
        self.px[i + 3] = 255;
    }

    pub fn fill_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: u32, alpha: f32) {
        let (xa, xb) = (x0.min(x1).floor() as i64, x0.max(x1).ceil() as i64);
        let (ya, yb) = (y0.min(y1).floor() as i64, y0.max(y1).ceil() as i64);
        for y in ya..yb {
            for x in xa..xb {
                self.blend(x, y, color, alpha);
            }
        }
    }

    /// Antialiased line segment of the given thickness.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: u32, alpha: f32) {
        let pad = thickness + 1.5;
        let xa = (x0.min(x1) - pad).floor() as i64;
        let xb = (x0.max(x1) + pad).ceil() as i64;
        let ya = (y0.min(y1) - pad).floor() as i64;
        let yb = (y0.max(y1) + pad).ceil() as i64;
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = dx * dx + dy * dy;
        for y in ya..=yb {
            for x in xa..=xb {
                let (px_, py_) = (x as f32 + 0.5, y as f32 + 0.5);
                let t = if len2 < 1e-6 { 0.0 } else { (((px_ - x0) * dx + (py_ - y0) * dy) / len2).clamp(0.0, 1.0) };
                let (cx, cy) = (x0 + t * dx, y0 + t * dy);
                let d = ((px_ - cx).powi(2) + (py_ - cy).powi(2)).sqrt();
                let cov = (thickness / 2.0 + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, cov * alpha);
                }
            }
        }
    }

    /// Dashed antialiased line.
    pub fn dashed(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: u32, dash: f32, gap: f32) {
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        if len < 1e-3 {
            return;
        }
        let (ux, uy) = ((x1 - x0) / len, (y1 - y0) / len);
        let mut s = 0.0;
        while s < len {
            let e = (s + dash).min(len);
            self.line(x0 + ux * s, y0 + uy * s, x0 + ux * e, y0 + uy * e, thickness, color, 1.0);
            s += dash + gap;
        }
    }

    pub fn dot(&mut self, x: f32, y: f32, radius: f32, color: u32) {
        self.line(x, y, x, y, radius * 2.0, color, 1.0);
    }

    pub fn image(&self) -> Image {
        let w = chart_side(self.w);
        let h = chart_side(self.h);
        let mut px = self.px.clone();
        let expected = w * h * 4;
        if px.len() != expected {
            px.resize(expected, 255);
        }
        Image::new(
            Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 },
            TextureDimension::D2,
            px,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        )
    }
}

/// Plot margins inside the chart image: left, right, top, bottom.
const M: (f32, f32, f32, f32) = (8.0, 8.0, 10.0, 10.0);

fn plot_frame(c: &mut Canvas) {
    let (l, r, t, b) = M;
    let (w, h) = (c.w as f32, c.h as f32);
    // Horizontal gridlines at 0, 25, 50, 75, 100%.
    for k in 0..=4 {
        let y = t + (h - t - b) * k as f32 / 4.0;
        let ink = if k == 4 { INK } else { 0xCFC4AC };
        c.line(l, y, w - r, y, if k == 4 { 1.4 } else { 1.0 }, ink, 1.0);
    }
    // Axes.
    c.line(l, t, l, h - b, 1.4, INK, 1.0);
    c.line(w - r, t, w - r, h - b, 1.0, 0xCFC4AC, 1.0);
}

/// Day tick positions (sample index) for the X axis: start, middle, end.
pub fn x_ticks(n: usize) -> Vec<usize> {
    match n {
        0 => vec![],
        1 => vec![0],
        2 => vec![0, 1],
        _ => vec![0, (n - 1) / 2, n - 1],
    }
}

/// # Draw Price Chart
///
/// Daily price line in the good's ink color, with the rolling average as
/// a dashed muted line and a light wash under the price.
pub fn draw_price_chart(samples: &[GoodDaySample], color: u32) -> Canvas {
    let mut c = Canvas::new(PLOT_W, PRICE_PLOT_H, CREAM);
    plot_frame(&mut c);
    let (l, r, t, b) = M;
    let (w, h) = (PLOT_W as f32, PRICE_PLOT_H as f32);
    let (left, right, top, bottom) = (l + 4.0, w - r - 4.0, t + 4.0, h - b);
    let n = samples.len();
    if n == 0 {
        return c;
    }
    let (lo, hi) = price_bounds(samples);
    let pts: Vec<(f32, f32)> = samples
        .iter()
        .enumerate()
        .map(|(i, s)| (slot_center(i, n, left, right), value_y(s.price, lo, hi, top, bottom)))
        .collect();
    // Wash under the daily price.
    for i in 0..n.saturating_sub(1) {
        let (x0, y0) = pts[i];
        let (x1, y1) = pts[i + 1];
        let steps = ((x1 - x0).ceil() as usize).max(1);
        for k in 0..steps {
            let f0 = k as f32 / steps as f32;
            let f1 = (k + 1) as f32 / steps as f32;
            let xa = x0 + (x1 - x0) * f0;
            let xb = x0 + (x1 - x0) * f1;
            let ya = y0 + (y1 - y0) * f0;
            c.fill_rect(xa, ya, xb, bottom, color, 0.10);
        }
    }
    // Rolling average, dashed.
    let avg: Vec<(f32, f32)> = samples
        .iter()
        .enumerate()
        .map(|(i, s)| (slot_center(i, n, left, right), value_y(s.rolling_avg, lo, hi, top, bottom)))
        .collect();
    for i in 0..n.saturating_sub(1) {
        c.dashed(avg[i].0, avg[i].1, avg[i + 1].0, avg[i + 1].1, 1.8, SLATE, 7.0, 5.0);
    }
    for i in 0..n.saturating_sub(1) {
        c.line(pts[i].0, pts[i].1, pts[i + 1].0, pts[i + 1].1, 2.2, color, 1.0);
    }
    let (x, y) = pts[n - 1];
    c.dot(x, y, if n == 1 { 4.0 } else { 3.5 }, color);
    for i in x_ticks(n) {
        let x = slot_center(i, n, left, right);
        c.line(x, bottom, x, bottom + 5.0, 1.2, INK, 1.0);
    }
    c
}

/// # Draw Volume Chart
///
/// Daily volume bars, with offered (supply) and sought (demand) as thin
/// lines, on the same day slots as the price chart.
pub fn draw_volume_chart(samples: &[GoodDaySample], color: u32) -> Canvas {
    let mut c = Canvas::new(PLOT_W, VOLUME_PLOT_H, CREAM);
    plot_frame(&mut c);
    let (l, r, t, b) = M;
    let (w, h) = (PLOT_W as f32, VOLUME_PLOT_H as f32);
    let (left, right, top, bottom) = (l + 4.0, w - r - 4.0, t + 4.0, h - b);
    let n = samples.len();
    if n == 0 {
        return c;
    }
    let (lo, hi) = volume_bounds(samples);
    let slot = (right - left) / n as f32;
    let bar_w = (slot * 0.66).clamp(1.0, 22.0);
    for (i, s) in samples.iter().enumerate() {
        let x = slot_center(i, n, left, right);
        let y = value_y(s.volume, lo, hi, top, bottom);
        if s.volume > 0.0 {
            c.fill_rect(x - bar_w / 2.0, y, x + bar_w / 2.0, bottom, color, 0.55);
            c.line(x - bar_w / 2.0, y, x + bar_w / 2.0, y, 1.0, color, 1.0);
        }
    }
    let series = |f: fn(&GoodDaySample) -> f64| -> Vec<(f32, f32)> {
        samples.iter().enumerate().map(|(i, s)| (slot_center(i, n, left, right), value_y(f(s), lo, hi, top, bottom))).collect()
    };
    for (pts, ink) in [(series(|s| s.offered), SAGE), (series(|s| s.sought), TERRACOTTA)] {
        for i in 0..n.saturating_sub(1) {
            c.line(pts[i].0, pts[i].1, pts[i + 1].0, pts[i + 1].1, 1.6, ink, 1.0);
        }
        if n == 1 {
            c.dot(pts[0].0, pts[0].1, 3.0, ink);
        }
    }
    for i in x_ticks(n) {
        let x = slot_center(i, n, left, right);
        c.line(x, bottom, x, bottom + 5.0, 1.2, INK, 1.0);
    }
    c
}

// ---------- UI ----------

/// Chart image handles owned by the expanded screen.
#[derive(Resource, Clone)]
pub struct ChartImages {
    pub price: Handle<Image>,
    pub volume: Handle<Image>,
}

/// Creates the chart images and spawns the screen.
pub fn setup_expanded(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let price = images.add(Canvas::new(PLOT_W, PRICE_PLOT_H, CREAM).image());
    let volume = images.add(Canvas::new(PLOT_W, VOLUME_PLOT_H, CREAM).image());
    // The screen itself is spawned only while it is open (refresh_expanded).
    commands.insert_resource(ChartImages { price, volume });
}

/// The Expanded Good Details screen root bundle.
pub fn expanded_root_bundle() -> impl Bundle {
    (
        crate::ModeRoot(crate::AppMode::Playing),
        ExpandedRoot,
        GlobalZIndex(15),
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
    )
}

/// Spawns the Expanded Good Details screen root (shown; it only exists
/// while the screen is open).
pub fn spawn_expanded_screen(commands: &mut Commands, price: Handle<Image>, volume: Handle<Image>) {
    commands
        .spawn(expanded_root_bundle())
        .with_children(|p| {
            p.spawn((
                ExpandedBody,
                Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, min_height: px(0), row_gap: px(8), ..default() },
            ));
        });
    let _ = (price, volume);
}

fn swatch(p: &mut ChildSpawnerCommands, color: u32, size: f32) {
    p.spawn((
        Node { width: px(size), height: px(size), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(color)),
        ExpandedMark::SwatchBox,
        bevy::picking::Pickable::IGNORE,
    ));
}

/// A small compass rose drawn from UI nodes: a decorative cartographic accent.
fn compass(p: &mut ChildSpawnerCommands) {
    p.spawn((
        Node { width: px(26), height: px(26), justify_content: JustifyContent::Center, align_items: AlignItems::Center, flex_shrink: 0.0, ..default() },
        bevy::picking::Pickable::IGNORE,
    ))
    .with_children(|c| {
        c.spawn((
            Node {
                position_type: PositionType::Absolute,
                width: px(22),
                height: px(22),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(percent(50)),
                ..default()
            },
            BorderColor::all(hex(SLATE)),
            bevy::picking::Pickable::IGNORE,
        ));
        c.spawn((
            Node { position_type: PositionType::Absolute, width: px(2), height: px(18), ..default() },
            BackgroundColor(hex(TERRACOTTA)),
            bevy::picking::Pickable::IGNORE,
        ));
        c.spawn((
            Node { position_type: PositionType::Absolute, width: px(18), height: px(2), ..default() },
            BackgroundColor(hex(SLATE)),
            bevy::picking::Pickable::IGNORE,
        ));
    });
}

fn kpi_card(p: &mut ChildSpawnerCommands, title: &str, i: usize) {
    p.spawn((
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            padding: UiRect::axes(px(10), px(6)),
            row_gap: px(2),
            border: UiRect::all(px(1)),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(if i % 2 == 0 { ROW_ALT } else { PAPER_SHADE })),
    ))
    .with_children(|c| {
        c.spawn(label(title, 12.0, MUTED));
        c.spawn((label("-", 22.0, INK), ExpandedText::Kpi(i)));
        c.spawn((
            Text::new(""),
            TextFont { font_size: FontSize::Px(11.0), ..default() },
            TextColor(hex(MUTED)),
            bevy::picking::Pickable::IGNORE,
            ExpandedText::KpiSub(i),
        ));
    });
}

fn legend_item(p: &mut ChildSpawnerCommands, color: u32, text: &str, line: bool, good_colored: bool) {
    p.spawn(Node { align_items: AlignItems::Center, column_gap: px(4), ..default() }).with_children(|r| {
        let mut swatch = r.spawn((
            Node { width: px(if line { 18 } else { 10 }), height: px(if line { 3 } else { 10 }), ..default() },
            BackgroundColor(hex(color)),
            bevy::picking::Pickable::IGNORE,
        ));
        if good_colored {
            swatch.insert(GoodSwatch);
        }
        r.spawn(label(text, 12.0, INK));
    });
}

/// One chart block: title + legend, Y labels column, plot image, and X
/// labels underneath.
fn chart_block(p: &mut ChildSpawnerCommands, title: &str, kind: ChartKind, image: Handle<Image>, color: u32, note: ExpandedText) {
    let h = match kind {
        ChartKind::Price => PRICE_PLOT_H,
        ChartKind::Volume => VOLUME_PLOT_H,
    };
    p.spawn(Node { align_items: AlignItems::Center, column_gap: px(14), margin: UiRect::top(px(4)), ..default() })
        .with_children(|r| {
            r.spawn(label(title, 15.0, INK));
            match kind {
                ChartKind::Price => {
                    legend_item(r, color, "Daily price", true, true);
                    legend_item(r, SLATE, "Rolling avg (dashed)", true, false);
                }
                ChartKind::Volume => {
                    legend_item(r, color, "Volume traded", false, true);
                    legend_item(r, SAGE, "Offered (supply)", true, false);
                    legend_item(r, TERRACOTTA, "Sought (demand)", true, false);
                }
            }
            r.spawn((label("", 12.0, MUTED), note));
        });
    p.spawn(Node { column_gap: px(6), ..default() }).with_children(|row| {
        row.spawn(Node { width: px(Y_AXIS_W), height: px(h as f32), position_type: PositionType::Relative, flex_shrink: 0.0, ..default() })
            .with_children(|y| {
                for k in 0..5 {
                    let kind_label = match kind {
                        ChartKind::Price => ChartLabel::PriceY(k),
                        ChartKind::Volume => ChartLabel::VolumeY(k),
                    };
                    let top = M.2 + (h as f32 - M.2 - M.3) * k as f32 / 4.0 - 7.0;
                    y.spawn((
                        label("", 11.0, INK),
                        kind_label,
                        Node { position_type: PositionType::Absolute, right: px(2), top: px(top), ..default() },
                    ));
                }
            });
        row.spawn(Node { flex_direction: FlexDirection::Column, ..default() }).with_children(|col| {
            col.spawn((
                ImageNode::new(image),
                kind,
                Node { width: px(PLOT_W as f32), height: px(h as f32), border: UiRect::all(px(1)), ..default() },
                BorderColor::all(hex(INK)),
            ));
            col.spawn(Node { width: px(PLOT_W as f32), height: px(16), position_type: PositionType::Relative, ..default() })
                .with_children(|x| {
                    for k in 0..3 {
                        let kind_label = match kind {
                            ChartKind::Price => ChartLabel::PriceX(k),
                            ChartKind::Volume => ChartLabel::VolumeX(k),
                        };
                        x.spawn((
                            label("", 11.0, INK),
                            kind_label,
                            Node { position_type: PositionType::Absolute, left: px(0), top: px(1), ..default() },
                        ));
                    }
                });
        });
    });
}

type Cell = (String, u32);

/// Rows kept in the Top Actors pool: four lists of at most
/// [crate::sim_bridge::TOP_ACTOR_ROWS] actors each.
pub const TOP_ROW_POOL: usize = 4 * crate::sim_bridge::TOP_ACTOR_ROWS;
/// Rows kept in the Actor Breakdown table: Pops, Firms, Government,
/// Institutions, Foreign Market, and All.
const ACTOR_ROW_POOL: usize = 6;

/// Which table a pooled row or cell belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableKind {
    Actors,
    Top,
    Produced,
    Consumed,
}

/// A pooled table row, shown or hidden as the data needs.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableRow {
    pub table: TableKind,
    pub row: usize,
}

/// One text cell of a pooled table row, updated in place.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableCell {
    pub table: TableKind,
    pub row: usize,
    pub col: usize,
}

/// The "nothing to show" line under a pooled table, shown while it has no rows.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableEmpty(pub TableKind);

/// Holds the process rows of one process table. The rows are spawned once
/// per good, when its detail first arrives.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessHost(pub TableKind);

/// Marks a legend swatch painted in the good's color.
#[derive(Component)]
pub struct GoodSwatch;

/// Buttons on the expanded screen whose action names a good. They are
/// retargeted in place when the screen switches to another good.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoodButton {
    Pin,
    Hide,
    ResetColor,
    Swatch(u32),
}

impl GoodButton {
    fn action(self, good: usize) -> UiAction {
        match self {
            GoodButton::Pin => UiAction::ToggleFavorite(good),
            GoodButton::Hide => UiAction::ToggleHidden(good),
            GoodButton::ResetColor => UiAction::SetColor(good, None),
            GoodButton::Swatch(c) => UiAction::SetColor(good, Some(c)),
        }
    }
}

/// Spawns one table row. `tag` marks pooled rows and their cells.
#[allow(clippy::too_many_arguments)]
fn table_row(
    t: &mut ChildSpawnerCommands,
    i: usize,
    cells: Vec<Cell>,
    is_header: bool,
    widths: &[f32],
    numeric: &[usize],
    wrap_col: Option<usize>,
    tag: Option<(TableKind, usize)>,
    hidden: bool,
) {
    let mut row = t.spawn((
        Node {
            border: UiRect::bottom(px(1)),
            display: if hidden { Display::None } else { Display::Flex },
            ..default()
        },
        BorderColor::all(hex(PAPER_SHADE)),
        BackgroundColor(hex(if is_header { PAPER_SHADE } else if i % 2 == 0 { CREAM } else { ROW_ALT })),
    ));
    if let Some((table, r)) = tag {
        row.insert(TableRow { table, row: r });
    }
    row.with_children(|row| {
        for (c, (text, color)) in cells.into_iter().enumerate() {
            let w = widths.get(c).copied().unwrap_or(100.0);
            row.spawn(Node {
                width: px(w),
                flex_shrink: 0.0,
                padding: UiRect::axes(px(6), px(3)),
                justify_content: if numeric.contains(&c) { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|cell| {
                let color = hex(if is_header { INK } else { color });
                let mut e = if wrap_col == Some(c) && !is_header {
                    cell.spawn((
                        Text::new(text),
                        TextFont { font_size: FontSize::Px(12.0), ..default() },
                        TextColor(color),
                        bevy::picking::Pickable::IGNORE,
                    ))
                } else {
                    cell.spawn((
                        Text::new(text),
                        TextLayout::no_wrap(),
                        TextFont { font_size: FontSize::Px(12.5), ..default() },
                        TextColor(color),
                        bevy::picking::Pickable::IGNORE,
                    ))
                };
                if let Some((table, r)) = tag {
                    e.insert(TableCell { table, row: r, col: c });
                }
            });
        }
    });
}

fn table_title(p: &mut ChildSpawnerCommands, title: &str) {
    p.spawn(Node { margin: UiRect::top(px(6)), ..default() }).with_child(label(title, 15.0, INK));
}

fn empty_line(t: &mut ChildSpawnerCommands, kind: TableKind, empty: &str) {
    t.spawn((
        TableEmpty(kind),
        Node { padding: UiRect::axes(px(6), px(3)), display: Display::None, ..default() },
        BackgroundColor(hex(CREAM)),
    ))
    .with_child(label(empty, 12.5, MUTED));
}

/// # Pooled Table
///
/// A table whose header and `pool` body rows are spawned once. Body rows
/// are filled, shown, or hidden in place by [refresh_expanded].
#[allow(clippy::too_many_arguments)]
fn pooled_table(p: &mut ChildSpawnerCommands, kind: TableKind, title: &str, header: &[&str], widths: &[f32], numeric: &[usize], pool: usize, empty: &str) {
    table_title(p, title);
    p.spawn((
        Node { flex_direction: FlexDirection::Column, border: UiRect::all(px(1)), align_self: AlignSelf::FlexStart, ..default() },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|t| {
        let head: Vec<Cell> = header.iter().map(|s| (s.to_string(), INK)).collect();
        table_row(t, 0, head, true, widths, numeric, None, None, false);
        let blank: Vec<Cell> = header.iter().map(|_| (String::new(), INK)).collect();
        for r in 0..pool {
            table_row(t, r + 1, blank.clone(), false, widths, numeric, None, Some((kind, r)), true);
        }
        empty_line(t, kind, empty);
    });
}

/// # Process Table
///
/// A process table with its header and an empty [ProcessHost]; its rows
/// are spawned once per good by [fill_processes].
fn process_table(p: &mut ChildSpawnerCommands, kind: TableKind, title: &str, empty: &str) {
    let w = [128.0, 56.0, 290.0, 46.0, 42.0, 96.0];
    let hdr = ["Process", "Amount", "Recipe (per run)", "Firms", "Pops", "Tech"];
    table_title(p, title);
    p.spawn((
        Node { flex_direction: FlexDirection::Column, border: UiRect::all(px(1)), align_self: AlignSelf::FlexStart, ..default() },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|t| {
        let head: Vec<Cell> = hdr.iter().map(|s| (s.to_string(), INK)).collect();
        table_row(t, 0, head, true, &w, &[1, 3, 4], None, None, false);
        t.spawn((ProcessHost(kind), Node { flex_direction: FlexDirection::Column, ..default() }));
        empty_line(t, kind, empty);
    });
}

/// # Fill Processes
///
/// Spawns the rows of one process table into its host. Called once per
/// good, since the processes that make or draw a good never change.
fn fill_processes(commands: &mut Commands, host: Entity, kind: TableKind, list: &[ProcessLink]) {
    let w = [128.0, 56.0, 290.0, 46.0, 42.0, 96.0];
    let rows = process_rows(list);
    commands.entity(host).despawn_related::<Children>();
    commands.entity(host).with_children(|t| {
        for (r, cells) in rows.into_iter().enumerate() {
            table_row(t, r + 1, cells, false, &w, &[1, 3, 4], Some(2), Some((kind, r)), false);
        }
    });
}


fn opt(v: Option<f64>) -> String {
    v.map(fmt_units).unwrap_or_else(|| "-".into())
}

fn actor_rows(d: &GoodDetailSnapshot) -> Vec<Vec<Cell>> {
    let mut rows: Vec<Vec<Cell>> = d
        .actors
        .iter()
        .map(|a| {
            let foreign = a.kind == "Foreign Market";
            vec![
                (a.kind.clone(), INK),
                (a.buyers.to_string(), INK),
                (a.sellers.to_string(), INK),
                (if foreign { "-".into() } else { fmt_units(a.inventory) }, INK),
                (opt(a.offered), INK),
                (opt(a.sought), INK),
                (if foreign { opt(a.exported) } else { opt(a.bought) }, INK),
                (if foreign { opt(a.imported) } else { opt(a.sold) }, INK),
                (opt(a.produced), INK),
                (opt(a.consumed), INK),
            ]
        })
        .collect();
    rows.push(vec![
        ("All".into(), INK),
        (d.actors.iter().map(|a| a.buyers).sum::<u32>().to_string(), INK),
        (d.actors.iter().map(|a| a.sellers).sum::<u32>().to_string(), INK),
        (fmt_units(d.total_inventory), INK),
        (fmt_units(d.offered), INK),
        (fmt_units(d.sought), INK),
        (fmt_units(d.actors.iter().filter_map(|a| a.bought).sum::<f64>()), INK),
        (fmt_units(d.actors.iter().filter_map(|a| a.sold).sum::<f64>()), INK),
        (fmt_units(d.production), INK),
        (fmt_units(d.consumption), INK),
    ]);
    rows
}

fn top_rows(d: &GoodDetailSnapshot) -> Vec<Vec<Cell>> {
    let mut rows = Vec::new();
    let lists: [(&str, &Vec<ActorGoodRow>); 4] = [
        ("Holder", &d.top_holders),
        ("Producer today", &d.top_producers),
        ("Consumer (pop)", &d.top_consumers),
        ("Seller in deals", &d.top_sellers),
    ];
    for (role, list) in lists {
        for a in list {
            rows.push(vec![(role.to_string(), INK), (a.actor.clone(), INK), (format!("{}  #{}", a.name, a.id), INK), (fmt_units(a.amount), INK)]);
        }
    }
    rows
}

fn process_rows(list: &[ProcessLink]) -> Vec<Vec<Cell>> {
    list.iter()
        .map(|l| {
            vec![
                (l.name.clone(), INK),
                (fmt_units(l.amount), INK),
                (l.recipe.clone(), INK),
                (l.active_firms.to_string(), INK),
                (l.active_pops.to_string(), INK),
                (l.tech.clone().unwrap_or_else(|| "-".into()), MUTED),
            ]
        })
        .collect()
}

/// # Build Expanded Body
///
/// Builds the whole expanded screen skeleton once: header, KPI strip,
/// both charts, the pooled Actor Breakdown and Top Actors tables, and
/// the empty process tables. Numbers are filled in place afterwards.
pub fn build_expanded(
    p: &mut ChildSpawnerCommands,
    good: usize,
    prefs: &GoodPrefs,
    price: Handle<Image>,
    volume: Handle<Image>,
) {
    let color = badge_color(prefs, good);
    let fav = prefs.favorites.contains(&good);
    // Header.
    p.spawn((
        Node {
            width: percent(100),
            align_items: AlignItems::Center,
            flex_wrap: FlexWrap::Wrap,
            column_gap: px(3),
            row_gap: px(4),
            padding: UiRect::bottom(px(6)),
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|h| {
        button(h, "< Back", UiAction::CloseExpanded, 76.0, None, None);
        compass(h);
        swatch(h, color, 18.0);
        h.spawn((label("", 26.0, INK), ExpandedText::Title));
        h.spawn((
            Node { padding: UiRect::axes(px(6), px(2)), border: UiRect::all(px(1)), ..default() },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(PAPER_SHADE)),
        ))
        .with_child((label("", 12.0, INK), ExpandedText::Badge));
        h.spawn((label("", 12.0, MUTED), ExpandedText::Subtitle));
        h.spawn(Node { flex_grow: 1.0, ..default() });
        button(h, if fav { "Unpin favorite" } else { "Pin favorite" }, UiAction::ToggleFavorite(good), 110.0, Some(ExpandedMark::Pin), Some(GoodButton::Pin));
        button(h, "Hide good", UiAction::ToggleHidden(good), 86.0, Some(ExpandedMark::Hide), Some(GoodButton::Hide));
        h.spawn(label("Color", 12.0, MUTED));
        button(h, "Reset", UiAction::SetColor(good, None), 50.0, None, Some(GoodButton::ResetColor));
        for c in OVERRIDE_SWATCHES {
            h.spawn((
                Button,
                UiAction::SetColor(good, Some(c)),
                GoodButton::Swatch(c),
                ExpandedMark::Swatch(c),
                Node { width: px(24), height: px(24), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
                BorderColor::all(hex(INK)),
                BackgroundColor(hex(c)),
            ));
        }
        h.spawn(Node { width: px(6), ..default() });
        for tf in [Timeframe::D30, Timeframe::D90, Timeframe::All] {
            button(h, tf.label(), UiAction::SetTimeframe(tf), 44.0, Some(ExpandedMark::Timeframe(tf)), None);
        }
    });
    // KPI strip.
    p.spawn(Node { width: percent(100), column_gap: px(8), ..default() }).with_children(|k| {
        let titles = [
            "Current Price".to_string(),
            format!("{ROLLING_WINDOW_DAYS}d Avg & Trend"),
            "Daily Volume".to_string(),
            "Offered / Sought".to_string(),
            "Sold / Bought Share".to_string(),
            "Total Stock Held".to_string(),
        ];
        for (i, t) in titles.iter().enumerate() {
            kpi_card(k, t, i);
        }
    });
    p.spawn((label("", 12.0, MUTED), ExpandedText::Status));
    // Charts and tables scroll together.
    p.spawn((
        ExpandedScroll,
        ScrollPosition::default(),
        Node {
            width: percent(100),
            flex_grow: 1.0,
            min_height: px(0),
            flex_direction: FlexDirection::Column,
            row_gap: px(4),
            overflow: Overflow::scroll_y(),
            padding: UiRect::right(px(8)),
            ..default()
        },
    ))
    .with_children(|s| {
        chart_block(s, "Price History", ChartKind::Price, price, color, ExpandedText::PriceNote);
        chart_block(s, "Daily Volume, Supply & Demand", ChartKind::Volume, volume, color, ExpandedText::VolumeNote);
        let actor_w = [120.0, 62.0, 62.0, 76.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0];
        pooled_table(
            s,
            TableKind::Actors,
            "Actor Breakdown",
            &["Actor type", "Buyers", "Sellers", "Held", "Offered", "Sought", "Bought", "Sold", "Made", "Used"],
            &actor_w,
            &[1, 2, 3, 4, 5, 6, 7, 8, 9],
            ACTOR_ROW_POOL,
            "No actor records",
        );
        s.spawn(label(
            "Foreign Market: Bought = units exported across the border, Sold = units imported.  \"-\" = the market keeps no such record for that actor type.",
            11.0,
            MUTED,
        ));
        s.spawn(Node { width: percent(100), column_gap: px(20), align_items: AlignItems::FlexStart, ..default() })
            .with_children(|cols| {
                cols.spawn(Node { flex_direction: FlexDirection::Column, row_gap: px(2), flex_shrink: 0.0, ..default() })
                    .with_children(|c| {
                        pooled_table(
                            c,
                            TableKind::Top,
                            "Top Actors",
                            &["Role", "Actor", "Name", "Units"],
                            &[120.0, 90.0, 220.0, 80.0],
                            &[3],
                            TOP_ROW_POOL,
                            "No actor holds, makes, or consumes this good yet",
                        );
                        c.spawn(Node { max_width: px(510), ..default() }).with_child((
                            Text::new("Holders ranked by units held; producers by units made today; consumers by pops' recorded consumption; deal sellers only when deals are on."),
                            TextFont { font_size: FontSize::Px(11.0), ..default() },
                            TextColor(hex(MUTED)),
                            bevy::picking::Pickable::IGNORE,
                        ));
                    });
                cols.spawn(Node { flex_direction: FlexDirection::Column, row_gap: px(2), flex_grow: 1.0, min_width: px(0), ..default() })
                    .with_children(|c| {
                        process_table(c, TableKind::Produced, "Produced By", "No process makes this good");
                        process_table(c, TableKind::Consumed, "Consumed By", "No process draws this good");
                    });
            });
    });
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

/// KPI value, sub-line, and sub-line color for card `i`.
pub fn kpi(i: usize, d: &GoodDetailSnapshot, cur: &str) -> (String, String, u32) {
    match i {
        0 => (format!("{:.3} {cur}", d.price), format!("spot price on day {}", d.day), INK),
        1 => (
            format!("{:.3} {cur}", d.rolling_price),
            format!("{} over {ROLLING_WINDOW_DAYS}d", crate::lens_ui::trend_text(d.trend_pct)),
            trend_color(d.trend_pct),
        ),
        2 => (fmt_units(d.volume), format!("{:.1} avg / day over {ROLLING_WINDOW_DAYS}d", d.rolling_volume), INK),
        3 => (
            format!("{} / {}", fmt_units(d.offered), fmt_units(d.sought)),
            format!("wanted {:.1}  |  unmet {:.1}/day  |  short {}d", d.wanted, d.unmet, d.short_days),
            INK,
        ),
        4 => (format!("{:.0}% / {:.0}%", d.salability, d.availability), "of offered sold / of sought bought".into(), INK),
        _ => (fmt_units(d.total_inventory), format!("market carry-over {:.1}  |  maker firms {}", d.stock, d.makers), INK),
    }
}

#[derive(Default)]
pub struct ExpandedMemory {
    /// Good whose skeleton is on screen, or None while closed or unbuilt.
    built: Option<usize>,
    /// Good whose process rows have been spawned.
    processes: Option<usize>,
    drawn: Option<(usize, Timeframe, u64, usize, u32)>,
    /// Frames still to run after an input changed.
    settle: u8,
}

/// Writes `s` into a text component only when it changed.
fn set_text(t: &mut Text, s: &str) {
    if t.0 != s {
        t.0 = s.to_string();
    }
}

/// # Refresh Expanded
///
/// Shows or hides the Expanded Good Details screen. The skeleton is built
/// once when the screen opens and kept while it stays open: switching to
/// another good retargets its buttons in place, and each new day only
/// redraws the two chart images (reusing their assets) and rewrites text
/// in place, so no entity is despawned and the scroll position stays put.
/// The scroll position returns to the top only when the screen opens or
/// switches to a different good.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
/// Queries and resources [refresh_expanded] reads and writes, grouped so
/// the system stays within Bevy's system parameter limit.
#[derive(bevy::ecs::system::SystemParam)]
pub struct ExpandedUi<'w, 's> {
    snapshot: Res<'w, SimSnapshot>,
    expanded: Res<'w, ExpandedDetails>,
    prefs: Res<'w, GoodPrefs>,
    hidden: Res<'w, HiddenGoods>,
    mode: Res<'w, State<crate::AppMode>>,
    charts: Option<Res<'w, ChartImages>>,
    images: ResMut<'w, Assets<Image>>,
    root_entities: Query<'w, 's, Entity, With<ExpandedRoot>>,
    roots: Query<'w, 's, &'static mut Node, (With<ExpandedRoot>, Without<ExpandedScroll>, Without<ExpandedMark>, Without<ChartLabel>, Without<TableRow>, Without<TableEmpty>)>,
    bodies: Query<'w, 's, Entity, With<ExpandedBody>>,
    texts: Query<'w, 's, (&'static ExpandedText, &'static mut Text, &'static mut TextColor)>,
    marks: Query<'w, 's, (&'static ExpandedMark, &'static mut BackgroundColor, &'static mut Node), (Without<ExpandedRoot>, Without<ExpandedScroll>, Without<ChartLabel>, Without<TableRow>, Without<TableEmpty>)>,
    chart_labels: Query<'w, 's, (&'static ChartLabel, &'static mut Text, &'static mut Node), (Without<ExpandedText>, Without<ExpandedRoot>, Without<ExpandedScroll>, Without<ExpandedMark>, Without<TableRow>, Without<TableEmpty>)>,
    buttons: Query<'w, 's, (&'static Children, &'static ExpandedMark)>,
    button_texts: Query<'w, 's, &'static mut Text, (Without<ExpandedText>, Without<ChartLabel>, Without<TableCell>)>,
    good_buttons: Query<'w, 's, (&'static GoodButton, &'static mut UiAction)>,
    swatches: Query<'w, 's, &'static mut BackgroundColor, (With<GoodSwatch>, Without<ExpandedMark>)>,
    cells: Query<'w, 's, (&'static TableCell, &'static mut Text, &'static mut TextColor), (Without<ExpandedText>, Without<ChartLabel>)>,
    rows: Query<'w, 's, (&'static TableRow, &'static mut Node), (Without<ExpandedRoot>, Without<ExpandedScroll>, Without<ExpandedMark>, Without<ChartLabel>, Without<TableEmpty>)>,
    empties: Query<'w, 's, (&'static TableEmpty, &'static mut Node), (Without<ExpandedRoot>, Without<ExpandedScroll>, Without<ExpandedMark>, Without<ChartLabel>, Without<TableRow>)>,
    hosts: Query<'w, 's, (Entity, &'static ProcessHost)>,
    scrolls: Query<'w, 's, &'static mut ScrollPosition, With<ExpandedScroll>>,
}

pub fn refresh_expanded(
    mut commands: Commands,
    mut ui: ExpandedUi,
    mut last: Local<ExpandedMemory>,
) {
    let Some(charts) = ui.charts.as_ref() else { return };
    let playing = *ui.mode.get() == crate::AppMode::Playing;
    let open = ui.expanded.is_open() && playing;
    // Unload the screen's UI subtree while it is closed; the chart image
    // handles stay in ChartImages so reopening reuses them.
    if !open {
        for root in ui.root_entities.iter() {
            commands.entity(root).despawn();
        }
        last.built = None;
        return;
    }
    if ui.root_entities.is_empty() {
        // Spawn the root with its skeleton already built, so opening takes
        // the same frames as before.
        let good = ui.expanded.good.unwrap_or(0);
        let prefs = ui.prefs.as_ref();
        let (price, volume) = (charts.price.clone(), charts.volume.clone());
        commands
            .spawn(expanded_root_bundle())
            .with_children(|p| {
                p.spawn((
                    ExpandedBody,
                    Node { flex_direction: FlexDirection::Column, flex_grow: 1.0, min_height: px(0), row_gap: px(8), ..default() },
                ))
                .with_children(|b| build_expanded(b, good, prefs, price, volume));
            });
        last.built = Some(good);
        last.processes = None;
        last.drawn = None;
        last.settle = 2;
    }
    for mut node in ui.roots.iter_mut() {
        let want = if open { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
    // While open, the screen only changes with its inputs. Rebuilds spawn
    // children through commands (skeleton, process rows), so keep running
    // for two more frames after any change.
    let inputs_changed = ui.snapshot.is_changed()
        || ui.expanded.is_changed()
        || ui.prefs.is_changed()
        || ui.hidden.is_changed()
        || ui.mode.is_changed()
        || last.built.is_none();
    if inputs_changed {
        last.settle = 2;
    } else if last.settle > 0 {
        last.settle -= 1;
    } else {
        return;
    }
    let good = ui.expanded.good.unwrap_or(0);
    let detail = ui.snapshot.good_detail.as_ref().filter(|d| d.good == good);

    // Build the skeleton once per opening.
    let opening = last.built.is_none();
    if opening {
        for body in ui.bodies.iter() {
            commands.entity(body).despawn_related::<Children>();
            commands.entity(body).with_children(|p| build_expanded(p, good, &ui.prefs, charts.price.clone(), charts.volume.clone()));
        }
        last.processes = None;
        last.drawn = None;
    } else if last.built != Some(good) {
        // Another good: retarget the per-good ui.buttons; the process ui.rows
        // are respawned once its detail arrives.
        for (owner, mut action) in ui.good_buttons.iter_mut() {
            let want = owner.action(good);
            if *action != want {
                *action = want;
            }
        }
        if last.processes != Some(good) {
            last.processes = None;
        }
    }
    let switched = !opening && last.built != Some(good);
    if switched {
        // Drop the previous good's process ui.rows until this good's detail arrives.
        for (host, _) in ui.hosts.iter() {
            commands.entity(host).despawn_related::<Children>();
        }
    }
    last.built = Some(good);
    if opening || switched {
        for mut scroll in ui.scrolls.iter_mut() {
            if scroll.0 != Vec2::ZERO {
                scroll.0 = Vec2::ZERO;
            }
        }
    }

    // Process ui.rows: spawned once per good when its detail is available.
    if let Some(d) = detail
        && !opening
        && last.processes != Some(good)
    {
        let mut filled = false;
        for (host, kind) in ui.hosts.iter() {
            let list = match kind.0 {
                TableKind::Consumed => &d.consumed_by,
                _ => &d.produced_by,
            };
            fill_processes(&mut commands, host, kind.0, list);
            filled = true;
        }
        if filled {
            last.processes = Some(good);
        }
    }

    let color = badge_color(&ui.prefs, good);
    for mut bg in ui.swatches.iter_mut() {
        if bg.0 != hex(color) {
            bg.0 = hex(color);
        }
    }
    let history: &[GoodDaySample] = detail.map(|d| d.history.as_slice()).unwrap_or(&[]);
    let samples = slice_history(history, ui.expanded.timeframe);
    let draw_key = (good, ui.expanded.timeframe, ui.snapshot.day, history.len(), color);
    if last.drawn.as_ref() != Some(&draw_key) {
        last.drawn = Some(draw_key);
        for (handle, px) in [
            (&charts.price, draw_price_chart(samples, color).px),
            (&charts.volume, draw_volume_chart(samples, color).px),
        ] {
            if let Some(mut img) = ui.images.get_mut(handle) {
                match img.data.as_mut() {
                    Some(data) if data.len() == px.len() => data.copy_from_slice(&px),
                    _ => img.data = Some(px),
                }
            }
        }
    }

    // Axis labels.
    let n = samples.len();
    let (plo, phi) = price_bounds(samples);
    let (vlo, vhi) = volume_bounds(samples);
    let ticks = x_ticks(n);
    let left = M.0 + 4.0;
    let right = PLOT_W as f32 - M.1 - 4.0;
    for (kind, mut t, mut node) in ui.chart_labels.iter_mut() {
        let (text, left_px) = match *kind {
            ChartLabel::PriceY(k) | ChartLabel::VolumeY(k) => {
                let (lo, hi) = if matches!(kind, ChartLabel::PriceY(_)) { (plo, phi) } else { (vlo, vhi) };
                let v = hi - (hi - lo) * k as f64 / 4.0;
                (if n == 0 { String::new() } else { fmt_axis(v) }, None)
            }
            ChartLabel::PriceX(k) | ChartLabel::VolumeX(k) => match ticks.get(k) {
                Some(&i) => {
                    let x = slot_center(i, n, left, right);
                    let s = format!("Day {}", samples[i].day);
                    let approx_w = s.len() as f32 * 6.2;
                    let lx = if ticks.len() == 1 {
                        x - approx_w / 2.0
                    } else if k == 0 {
                        x - 4.0
                    } else if i == n - 1 {
                        x - approx_w + 4.0
                    } else {
                        x - approx_w / 2.0
                    };
                    (s, Some(lx.clamp(0.0, PLOT_W as f32 - approx_w)))
                }
                None => (String::new(), None),
            },
        };
        set_text(&mut t, &text);
        if let Some(lx) = left_px {
            let want = px(lx);
            if node.left != want {
                node.left = want;
            }
        }
    }

    // Header and KPI text.
    let quote = quote_of(&ui.snapshot, good);
    let name = detail.map(|d| d.name.clone()).or_else(|| quote.map(|q| q.name.clone())).unwrap_or_else(|| format!("good {good}"));
    let auction = detail.map(|d| d.is_auctioned).unwrap_or_else(|| ui.snapshot.auction_goods.iter().any(|q| q.good == good));
    let cur = ui.snapshot.currency_name.clone();
    let off = ui.hidden.is_hidden(good);
    for (kind, mut t, mut c) in ui.texts.iter_mut() {
        let (s, col) = match *kind {
            ExpandedText::Title => (name.clone(), INK),
            ExpandedText::Badge => (if auction { "Stock Market (auction)".to_string() } else { "Open Market".to_string() }, INK),
            ExpandedText::Subtitle => (format!("Good #{good}  |  {} days recorded", history.len()), MUTED),
            ExpandedText::Kpi(i) => match detail {
                Some(d) => (kpi(i, d, &cur).0, INK),
                None => ("-".into(), INK),
            },
            ExpandedText::KpiSub(i) => match detail {
                Some(d) => {
                    let (_, sub, col) = kpi(i, d, &cur);
                    (sub, col)
                }
                None => (String::new(), MUTED),
            },
            ExpandedText::PriceNote => (
                if n < 2 {
                    format!("{n} day recorded: the line needs at least 2 days")
                } else {
                    format!("{} days, Day {} to Day {}", n, samples[0].day, samples[n - 1].day)
                },
                MUTED,
            ),
            ExpandedText::VolumeNote => (format!("timeframe {}", ui.expanded.timeframe.label()), MUTED),
            ExpandedText::Status => (
                if detail.is_none() {
                    "Waiting for the simulation thread to send this good's detail...".to_string()
                } else if off {
                    "This good is ui.hidden from the chart and ticker.".to_string()
                } else {
                    String::new()
                },
                MUTED,
            ),
        };
        set_text(&mut t, &s);
        let want = hex(col);
        if c.0 != want {
            c.0 = want;
        }
    }

    // Tables: pooled ui.rows are rewritten and shown or ui.hidden in place.
    let actors = detail.map(actor_rows).unwrap_or_default();
    let tops = detail.map(top_rows).unwrap_or_default();
    let produced = detail.map(|d| process_rows(&d.produced_by)).unwrap_or_default();
    let consumed = detail.map(|d| process_rows(&d.consumed_by)).unwrap_or_default();
    let rows_of = |kind: TableKind| -> &[Vec<Cell>] {
        match kind {
            TableKind::Actors => &actors,
            TableKind::Top => &tops,
            TableKind::Produced => &produced,
            TableKind::Consumed => &consumed,
        }
    };
    let processes_ready = last.processes == Some(good);
    for (cell, mut t, mut c) in ui.cells.iter_mut() {
        let Some((text, col)) = rows_of(cell.table).get(cell.row).and_then(|r| r.get(cell.col)) else { continue };
        set_text(&mut t, text);
        let want = hex(*col);
        if c.0 != want {
            c.0 = want;
        }
    }
    for (row, mut node) in ui.rows.iter_mut() {
        let shown = row.row < rows_of(row.table).len();
        let want = if shown { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
    for (empty, mut node) in ui.empties.iter_mut() {
        let is_process = matches!(empty.0, TableKind::Produced | TableKind::Consumed);
        let known = detail.is_some() && (!is_process || processes_ready);
        let want = if known && rows_of(empty.0).is_empty() { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }

    let fav = ui.prefs.favorites.contains(&good);
    for (children, mark) in ui.buttons.iter() {
        let s = match *mark {
            ExpandedMark::Pin => Some(if fav { "Unpin favorite" } else { "Pin favorite" }),
            ExpandedMark::Hide => Some(if off { "Show good" } else { "Hide good" }),
            _ => None,
        };
        if let Some(s) = s {
            for c in children.iter() {
                if let Ok(mut t) = ui.button_texts.get_mut(c) {
                    set_text(&mut t, s);
                }
            }
        }
    }
    for (mark, mut bg, mut node) in ui.marks.iter_mut() {
        match *mark {
            ExpandedMark::Pin => {
                let want = hex(if fav { ACTIVE } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
            ExpandedMark::Hide => {
                let want = hex(if off { PAPER_SHADE } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
            ExpandedMark::Timeframe(tf) => {
                let want = hex(if tf == ui.expanded.timeframe { ACTIVE } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
            ExpandedMark::Swatch(c) => {
                let active = ui.prefs.colors.get(&good) == Some(&c);
                let want = UiRect::all(px(if active { 3 } else { 1 }));
                if node.border != want {
                    node.border = want;
                }
            }
            ExpandedMark::SwatchBox => {
                if bg.0 != hex(color) {
                    bg.0 = hex(color);
                }
            }
        }
    }
}

/// Scrolls the expanded body with the mouse wheel while it is open.
pub fn scroll_expanded(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    expanded: Res<ExpandedDetails>,
    mut scrolls: Query<(&mut ScrollPosition, &ComputedNode), With<ExpandedScroll>>,
) {
    let mut dy = 0.0;
    for w in wheel.read() {
        dy += match w.unit {
            bevy::input::mouse::MouseScrollUnit::Line => w.y * 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => w.y,
        };
    }
    if dy == 0.0 || !expanded.is_open() {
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

    fn sample(day: u64, price: f64, volume: f64) -> GoodDaySample {
        GoodDaySample { day, price, rolling_avg: price, volume, offered: volume * 1.5, sought: volume * 1.2, ..default() }
    }

    #[test]
    fn timeframe_slicing_keeps_the_latest_days() {
        let h: Vec<GoodDaySample> = (0..120).map(|d| sample(d, 1.0, 1.0)).collect();
        assert_eq!(slice_history(&h, Timeframe::D30).len(), 30);
        assert_eq!(slice_history(&h, Timeframe::D30)[0].day, 90);
        assert_eq!(slice_history(&h, Timeframe::D90).len(), 90);
        assert_eq!(slice_history(&h, Timeframe::All).len(), 120);
        let short: Vec<GoodDaySample> = (0..5).map(|d| sample(d, 1.0, 1.0)).collect();
        assert_eq!(slice_history(&short, Timeframe::D30).len(), 5);
    }

    #[test]
    fn bounds_handle_empty_flat_and_normal_ranges() {
        assert_eq!(price_bounds(&[]), (0.0, 1.0));
        let (lo, hi) = price_bounds(&[sample(0, 5.0, 0.0)]);
        assert!(lo < 5.0 && hi > 5.0, "{lo} {hi}");
        let (lo, hi) = price_bounds(&[sample(0, 2.0, 0.0), sample(1, 4.0, 0.0)]);
        assert!(lo < 2.0 && hi > 4.0);
        let (lo, hi) = volume_bounds(&[]);
        assert_eq!(lo, 0.0);
        assert!(hi > 0.0);
        let (lo, hi) = volume_bounds(&[sample(0, 1.0, 10.0)]);
        assert_eq!(lo, 0.0);
        assert!(hi >= 15.0);
        let (lo, hi) = nice_bounds(f64::NAN, 1.0, false);
        assert!(lo < hi);
    }

    #[test]
    fn charts_draw_for_empty_single_and_many_points() {
        for n in [0usize, 1, 2, 45, 200] {
            let h: Vec<GoodDaySample> = (0..n).map(|d| sample(d as u64, 1.0 + (d % 7) as f64 * 0.3, (d % 5) as f64)).collect();
            let p = draw_price_chart(&h, TERRACOTTA);
            let v = draw_volume_chart(&h, TERRACOTTA);
            assert_eq!(p.px.len(), PLOT_W * PRICE_PLOT_H * 4);
            assert_eq!(v.px.len(), PLOT_W * VOLUME_PLOT_H * 4);
            if n >= 2 {
                let ink = rgb(TERRACOTTA);
                let has_ink = p.px.chunks_exact(4).any(|px| px[0] == ink[0] && px[1] == ink[1] && px[2] == ink[2]);
                assert!(has_ink, "price line drawn for {n} points");
            }
        }
    }

    #[test]
    fn slot_centers_align_between_charts() {
        let a = slot_center(3, 10, 10.0, 990.0);
        assert!(slot_center(0, 10, 10.0, 990.0) < a);
        assert!(value_y(1.0, 0.0, 1.0, 10.0, 100.0) < value_y(0.0, 0.0, 1.0, 10.0, 100.0));
        assert_eq!(x_ticks(0).len(), 0);
        assert_eq!(x_ticks(1), vec![0]);
        assert_eq!(x_ticks(50), vec![0, 24, 49]);
    }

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

    #[test]
    fn expanded_good_details_spawns_without_duplicate_components() {
        let prefs = GoodPrefs::default();
        let detail = GoodDetailSnapshot {
            good: 3,
            name: "Bread".into(),
            actors: vec![crate::sim_bridge::ActorBreakdownRow { kind: "Pops".into(), ..default() }],
            top_holders: vec![ActorGoodRow { actor: "Firm".into(), id: 1, name: "Bakery".into(), amount: 4.0 }],
            produced_by: vec![ProcessLink { name: "Bake".into(), recipe: "1 flour -> 1 bread".into(), ..default() }],
            ..default()
        };
        let _ = &detail;
        for d in [None::<&GoodDetailSnapshot>] {
            let mut world = spawn_in_world(|p| build_expanded(p, 3, &prefs, Handle::default(), Handle::default()));
            let texts: Vec<String> = world.query::<&Text>().iter(&world).map(|t| t.0.clone()).collect();
            assert!(texts.iter().any(|t| t == "< Back"), "{texts:?}");
            assert!(texts.iter().any(|t| t == "Price History"));
            assert_eq!(world.query::<&ChartKind>().iter(&world).count(), 2);
            assert!(texts.iter().any(|t| t == "Actor Breakdown"));
            assert!(texts.iter().any(|t| t == "Top Actors"));
            assert!(texts.iter().any(|t| t == "Produced By"));
            let _ = d;
            let labels = world.query::<&Text>().iter(&world).count();
            let ignored = world.query::<(&Text, &bevy::picking::Pickable)>().iter(&world).count();
            assert_eq!(labels, ignored);
        }
        let mut world = World::new();
        let mut queue = bevy::ecs::world::CommandQueue::default();
        {
            let mut commands = Commands::new(&mut queue, &world);
            spawn_expanded_screen(&mut commands, Handle::default(), Handle::default());
        }
        queue.apply(&mut world);
        assert_eq!(world.query::<&ExpandedRoot>().iter(&world).count(), 1);
    }
}

#[cfg(test)]
mod in_place_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    fn detail(day: u64, price: f64, holders: &[(&str, usize)], firms: u32) -> GoodDetailSnapshot {
        GoodDetailSnapshot {
            good: 3,
            name: "Bread".into(),
            day,
            price,
            history: (0..=day).map(|d| GoodDaySample { day: d, price: price + (d % 3) as f64, rolling_avg: price, volume: 2.0, offered: 3.0, sought: 2.5, ..default() }).collect(),
            actors: vec![crate::sim_bridge::ActorBreakdownRow { kind: "Pops".into(), buyers: day as u32, ..default() }],
            top_holders: holders.iter().map(|(n, id)| ActorGoodRow { actor: "Firm".into(), id: *id, name: n.to_string(), amount: 4.0 + *id as f64 }).collect(),
            produced_by: vec![ProcessLink { process: 1, name: "Bake".into(), recipe: "1 flour -> 1 bread".into(), active_firms: firms, active_pops: 1, ..default() }],
            ..default()
        }
    }

    fn entities(world: &mut World) -> Vec<Entity> {
        let mut q = world.query::<Entity>();
        let mut v: Vec<Entity> = q.iter(world).collect();
        v.sort();
        v
    }

    fn texts(world: &mut World) -> Vec<String> {
        world.query::<&Text>().iter(world).map(|t| t.0.clone()).collect()
    }

    /// Runs the refresh through one schedule so its `Local` memory persists
    /// between frames, as it does in the app.
    fn refresh(world: &mut World) {
        let id = world.get_resource::<RefreshSchedule>().map(|s| s.0);
        let id = match id {
            Some(id) => id,
            None => {
                let mut schedule = Schedule::new(RefreshLabel);
                schedule.add_systems(refresh_expanded);
                let mut schedules = bevy::ecs::schedule::Schedules::default();
                
                schedules.insert(schedule);
                world.insert_resource(schedules);
                world.insert_resource(RefreshSchedule(()));
                ()
            }
        };
        let _ = id;
        world.run_schedule(RefreshLabel);
    }

    #[derive(Resource)]
    struct RefreshSchedule(());

    #[derive(bevy::ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
    struct RefreshLabel;

    #[test]
    fn new_day_updates_good_details_in_place_and_keeps_scroll() {
        let mut world = World::new();
        world.insert_resource(Assets::<Image>::default());
        world.insert_resource(State::new(crate::AppMode::Playing));
        world.insert_resource(GoodPrefs::default());
        world.insert_resource(HiddenGoods::default());
        world.insert_resource(ExpandedDetails { good: Some(3), from_lens: false, timeframe: Timeframe::All });
        let mut snap = SimSnapshot { day: 5, good_detail: Some(detail(5, 2.0, &[("Bakery", 1), ("Mill", 2)], 2)), ..default() };
        world.insert_resource(snap.clone());
        world.run_system_once(setup_expanded).unwrap();
        refresh(&mut world);
        // Process rows arrive through commands on the frame the detail does.
        refresh(&mut world);
        let t = texts(&mut world);
        assert!(t.iter().any(|s| s == "Bakery  #1"), "{t:?}");
        assert!(t.iter().any(|s| s == "Bake"), "{t:?}");
        let before = entities(&mut world);
        let images_before = world.resource::<Assets<Image>>().len();
        let chart_ids: Vec<AssetId<Image>> = {
            let c = world.resource::<ChartImages>();
            vec![c.price.id(), c.volume.id()]
        };
        let kpi_before: Vec<String> = world.query::<(&ExpandedText, &Text)>().iter(&world).filter(|(k, _)| matches!(k, ExpandedText::Kpi(_))).map(|(_, t)| t.0.clone()).collect();

        // The player scrolls down, then a new day arrives with different data.
        for mut s in world.query_filtered::<&mut ScrollPosition, With<ExpandedScroll>>().iter_mut(&mut world) {
            s.0.y = 120.0;
        }
        snap.day = 6;
        snap.good_detail = Some(detail(6, 7.5, &[("Mill", 2)], 5));
        world.insert_resource(snap.clone());
        refresh(&mut world);
        refresh(&mut world);

        assert_eq!(before, entities(&mut world), "no entity despawned or spawned on a new day");
        assert_eq!(images_before, world.resource::<Assets<Image>>().len(), "chart images reused");
        let c = world.resource::<ChartImages>();
        assert_eq!(chart_ids, vec![c.price.id(), c.volume.id()]);
        let scroll = world.query_filtered::<&ScrollPosition, With<ExpandedScroll>>().single(&world).unwrap().0.y;
        assert_eq!(scroll, 120.0, "scroll position kept across days");
        let t = texts(&mut world);
        assert!(t.iter().any(|s| s == "Mill  #2"), "{t:?}");
        assert!(!t.iter().any(|s| s == "Bakery  #1"), "stale holder row hidden and rewritten: {t:?}");
        assert!(t.iter().any(|s| s == "5"), "process firm count updated: {t:?}");
        let kpi_after: Vec<String> = world.query::<(&ExpandedText, &Text)>().iter(&world).filter(|(k, _)| matches!(k, ExpandedText::Kpi(_))).map(|(_, t)| t.0.clone()).collect();
        assert_ne!(kpi_before, kpi_after, "KPI values updated");

        // Switching to another good keeps the skeleton but resets the scroll.
        world.resource_mut::<ExpandedDetails>().good = Some(4);
        snap.good_detail = Some(GoodDetailSnapshot { good: 4, name: "Flour".into(), ..detail(6, 1.0, &[], 0) });
        world.insert_resource(snap.clone());
        refresh(&mut world);
        refresh(&mut world);
        let scroll = world.query_filtered::<&ScrollPosition, With<ExpandedScroll>>().single(&world).unwrap().0.y;
        assert_eq!(scroll, 0.0, "scroll resets when switching good");
        let pin: Vec<UiAction> = world.query::<(&GoodButton, &UiAction)>().iter(&world).filter(|(b, _)| **b == GoodButton::Pin).map(|(_, a)| *a).collect();
        assert_eq!(pin, vec![UiAction::ToggleFavorite(4)], "buttons retargeted to the new good");
        assert!(texts(&mut world).iter().any(|s| s == "Flour"));

        // Closing and reopening rebuilds once and starts at the top.
        world.resource_mut::<ExpandedDetails>().good = None;
        refresh(&mut world);
        world.resource_mut::<ExpandedDetails>().good = Some(4);
        refresh(&mut world);
        refresh(&mut world);
        assert!(texts(&mut world).iter().any(|s| s == "Price History"));
    }
}

#[cfg(test)]
mod chart_size_tests {
    use super::*;

    #[test]
    fn chart_side_clamps_zero_and_huge_sizes() {
        assert_eq!(chart_side(0), 1);
        assert_eq!(chart_side(1), 1);
        assert_eq!(chart_side(1100), 1100);
        assert_eq!(chart_side(MAX_CHART_SIDE), MAX_CHART_SIDE);
        assert_eq!(chart_side(MAX_CHART_SIDE + 1), MAX_CHART_SIDE);
        assert_eq!(chart_side(usize::MAX), MAX_CHART_SIDE);
    }

    #[test]
    fn canvas_image_uses_clamped_nonzero_size() {
        let zero = Canvas::new(0, 0, CREAM);
        assert_eq!((zero.w, zero.h), (1, 1));
        assert_eq!(zero.px.len(), 4);
        let image = zero.image();
        assert_eq!(image.texture_descriptor.size.width, 1);
        assert_eq!(image.texture_descriptor.size.height, 1);

        let huge = Canvas::new(usize::MAX, 4, CREAM);
        assert_eq!(huge.w, MAX_CHART_SIDE);
        assert_eq!(huge.h, 4);
        assert_eq!(huge.px.len(), MAX_CHART_SIDE * 4 * 4);
    }
}
