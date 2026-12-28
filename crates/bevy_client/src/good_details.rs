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

fn button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, width: f32, mark: Option<ExpandedMark>) {
    let mut e = p.spawn((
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
    ));
    if let Some(m) = mark {
        e.insert(m);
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

impl Canvas {
    pub fn new(w: usize, h: usize, bg: u32) -> Self {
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
        Image::new(
            Extent3d { width: self.w as u32, height: self.h as u32, depth_or_array_layers: 1 },
            TextureDimension::D2,
            self.px.clone(),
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
    spawn_expanded_screen(&mut commands, price.clone(), volume.clone());
    commands.insert_resource(ChartImages { price, volume });
}

/// Spawns the Expanded Good Details screen root (hidden until opened).
pub fn spawn_expanded_screen(commands: &mut Commands, price: Handle<Image>, volume: Handle<Image>) {
    commands
        .spawn((
            crate::ModeRoot(crate::AppMode::Playing),
            ExpandedRoot,
            GlobalZIndex(15),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(crate::FAVORITES_WIDTH),
                top: px(52),
                bottom: px(crate::frame::BOTTOM_BAR_HEIGHT),
                display: Display::None,
                flex_direction: FlexDirection::Column,
                padding: UiRect::axes(px(16), px(10)),
                row_gap: px(8),
                border: UiRect::right(px(2)),
                ..default()
            },
            BackgroundColor(hex(CREAM)),
            BorderColor::all(hex(INK)),
        ))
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
        c.spawn((label("", 12.0, MUTED), ExpandedText::KpiSub(i)));
    });
}

fn legend_item(p: &mut ChildSpawnerCommands, color: u32, text: &str, line: bool) {
    p.spawn(Node { align_items: AlignItems::Center, column_gap: px(4), ..default() }).with_children(|r| {
        r.spawn((
            Node { width: px(if line { 18 } else { 10 }), height: px(if line { 3 } else { 10 }), ..default() },
            BackgroundColor(hex(color)),
            bevy::picking::Pickable::IGNORE,
        ));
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
                    legend_item(r, color, "Daily price", true);
                    legend_item(r, SLATE, "Rolling avg (dashed)", true);
                }
                ChartKind::Volume => {
                    legend_item(r, color, "Volume traded", false);
                    legend_item(r, SAGE, "Offered (supply)", true);
                    legend_item(r, TERRACOTTA, "Sought (demand)", true);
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

/// Static aligned table with a header row. `numeric` marks columns
/// whose values are right-aligned.
fn table(p: &mut ChildSpawnerCommands, title: &str, header: &[&str], widths: &[f32], numeric: &[usize], wrap_col: Option<usize>, rows: &[Vec<Cell>], empty: &str) {
    p.spawn(Node { margin: UiRect::top(px(6)), ..default() }).with_child(label(title, 15.0, INK));
    p.spawn((
        Node { flex_direction: FlexDirection::Column, border: UiRect::all(px(1)), align_self: AlignSelf::FlexStart, ..default() },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|t| {
        let mut all: Vec<(Vec<Cell>, bool)> = vec![(header.iter().map(|s| (s.to_string(), INK)).collect(), true)];
        for r in rows {
            all.push((r.clone(), false));
        }
        for (i, (cells, is_header)) in all.into_iter().enumerate() {
            t.spawn((
                Node { border: UiRect::bottom(px(1)), ..default() },
                BorderColor::all(hex(PAPER_SHADE)),
                BackgroundColor(hex(if is_header { PAPER_SHADE } else if i % 2 == 0 { CREAM } else { ROW_ALT })),
            ))
            .with_children(|row| {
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
                    if wrap_col == Some(c) && !is_header {
                        cell.spawn((
                            Text::new(text),
                            TextFont { font_size: FontSize::Px(12.0), ..default() },
                            TextColor(hex(if is_header { INK } else { color })),
                            bevy::picking::Pickable::IGNORE,
                        ));
                    } else {
                        cell.spawn(label(text, 12.5, if is_header { INK } else { color }));
                    }
                    });
                }
            });
        }
        if rows.is_empty() {
            t.spawn((Node { padding: UiRect::axes(px(6), px(3)), ..default() }, BackgroundColor(hex(CREAM)))).with_child(label(empty, 12.5, MUTED));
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
/// Builds the whole expanded screen for one good.
pub fn build_expanded(
    p: &mut ChildSpawnerCommands,
    good: usize,
    prefs: &GoodPrefs,
    price: Handle<Image>,
    volume: Handle<Image>,
    detail: Option<&GoodDetailSnapshot>,
) {
    let color = badge_color(prefs, good);
    let fav = prefs.favorites.contains(&good);
    // Header.
    p.spawn((
        Node {
            width: percent(100),
            align_items: AlignItems::Center,
            column_gap: px(6),
            padding: UiRect::bottom(px(6)),
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BorderColor::all(hex(INK)),
    ))
    .with_children(|h| {
        button(h, "< Back", UiAction::CloseExpanded, 76.0, None);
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
        button(h, if fav { "Unpin favorite" } else { "Pin favorite" }, UiAction::ToggleFavorite(good), 110.0, Some(ExpandedMark::Pin));
        button(h, "Hide good", UiAction::ToggleHidden(good), 86.0, Some(ExpandedMark::Hide));
        h.spawn(label("Color", 12.0, MUTED));
        button(h, "Reset", UiAction::SetColor(good, None), 50.0, None);
        for c in OVERRIDE_SWATCHES {
            h.spawn((
                Button,
                UiAction::SetColor(good, Some(c)),
                ExpandedMark::Swatch(c),
                Node { width: px(24), height: px(24), border: UiRect::all(px(1)), flex_shrink: 0.0, ..default() },
                BorderColor::all(hex(INK)),
                BackgroundColor(hex(c)),
            ));
        }
        h.spawn(Node { width: px(6), ..default() });
        for tf in [Timeframe::D30, Timeframe::D90, Timeframe::All] {
            button(h, tf.label(), UiAction::SetTimeframe(tf), 44.0, Some(ExpandedMark::Timeframe(tf)));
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
        let Some(d) = detail else {
            s.spawn(label("Reading this good's detail from the simulation...", 13.0, MUTED));
            return;
        };
        let actor_w = [120.0, 62.0, 62.0, 76.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0];
        table(
            s,
            "Actor Breakdown",
            &["Actor type", "Buyers", "Sellers", "Held", "Offered", "Sought", "Bought", "Sold", "Made", "Used"],
            &actor_w,
            &[1, 2, 3, 4, 5, 6, 7, 8, 9],
            None,
            &actor_rows(d),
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
                        table(
                            c,
                            "Top Actors",
                            &["Role", "Actor", "Name", "Units"],
                            &[120.0, 90.0, 220.0, 80.0],
                            &[3],
                            None,
                            &top_rows(d),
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
                        let w = [128.0, 56.0, 290.0, 46.0, 42.0, 96.0];
                        let hdr = ["Process", "Amount", "Recipe (per run)", "Firms", "Pops", "Tech"];
                        table(c, "Produced By", &hdr, &w, &[1, 3, 4], Some(2), &process_rows(&d.produced_by), "No process makes this good");
                        table(c, "Consumed By", &hdr, &w, &[1, 3, 4], Some(2), &process_rows(&d.consumed_by), "No process draws this good");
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
    built: Option<(usize, bool, Option<(u64, usize, usize, usize)>)>,
    drawn: Option<(usize, Timeframe, u64, usize, u32)>,
}

/// # Refresh Expanded
///
/// Shows or hides the Expanded Good Details screen, rebuilds its body
/// when the good (or the arrival of its detail) changes, redraws the
/// charts when the data, timeframe, or color changes, and updates live
/// text in place.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn refresh_expanded(
    mut commands: Commands,
    snapshot: Res<SimSnapshot>,
    expanded: Res<ExpandedDetails>,
    prefs: Res<GoodPrefs>,
    hidden: Res<HiddenGoods>,
    mode: Res<State<crate::AppMode>>,
    charts: Option<Res<ChartImages>>,
    mut images: ResMut<Assets<Image>>,
    mut roots: Query<&mut Node, (With<ExpandedRoot>, Without<ExpandedScroll>, Without<ExpandedMark>, Without<ChartLabel>)>,
    bodies: Query<Entity, With<ExpandedBody>>,
    mut texts: Query<(&ExpandedText, &mut Text, &mut TextColor)>,
    mut marks: Query<(&ExpandedMark, &mut BackgroundColor, &mut Node), (Without<ExpandedRoot>, Without<ExpandedScroll>, Without<ChartLabel>)>,
    mut chart_labels: Query<(&ChartLabel, &mut Text, &mut Node), (Without<ExpandedText>, Without<ExpandedRoot>, Without<ExpandedScroll>, Without<ExpandedMark>)>,
    buttons: Query<(&UiAction, &Children, &ExpandedMark)>,
    mut button_texts: Query<&mut Text, (Without<ExpandedText>, Without<ChartLabel>)>,
    mut last: Local<ExpandedMemory>,
) {
    let Some(charts) = charts else { return };
    let playing = *mode.get() == crate::AppMode::Playing;
    let open = expanded.is_open() && playing;
    for mut node in roots.iter_mut() {
        let want = if open { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
    if !open {
        last.built = None;
        return;
    }
    let good = expanded.good.unwrap_or(0);
    let detail = snapshot.good_detail.as_ref().filter(|d| d.good == good);
    let shape = detail.map(|d| {
        (
            d.day,
            d.produced_by.len(),
            d.consumed_by.len(),
            d.top_holders.len() + d.top_producers.len() + d.top_consumers.len() + d.top_sellers.len(),
        )
    });
    let key = (good, detail.is_some(), shape);
    if last.built.as_ref() != Some(&key) {
        last.built = Some(key);
        for body in bodies.iter() {
            commands.entity(body).despawn_related::<Children>();
            commands.entity(body).with_children(|p| build_expanded(p, good, &prefs, charts.price.clone(), charts.volume.clone(), detail));
        }
        last.drawn = None;
    }

    let color = badge_color(&prefs, good);
    let history: &[GoodDaySample] = detail.map(|d| d.history.as_slice()).unwrap_or(&[]);
    let samples = slice_history(history, expanded.timeframe);
    let draw_key = (good, expanded.timeframe, snapshot.day, history.len(), color);
    if last.drawn.as_ref() != Some(&draw_key) {
        last.drawn = Some(draw_key);
        if let Some(mut img) = images.get_mut(&charts.price) {
            img.data = Some(draw_price_chart(samples, color).px);
        }
        if let Some(mut img) = images.get_mut(&charts.volume) {
            img.data = Some(draw_volume_chart(samples, color).px);
        }
    }

    // Axis labels.
    let n = samples.len();
    let (plo, phi) = price_bounds(samples);
    let (vlo, vhi) = volume_bounds(samples);
    let ticks = x_ticks(n);
    let left = M.0 + 4.0;
    let right = PLOT_W as f32 - M.1 - 4.0;
    for (kind, mut t, mut node) in chart_labels.iter_mut() {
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
        if t.0 != text {
            t.0 = text;
        }
        if let Some(lx) = left_px {
            let want = px(lx);
            if node.left != want {
                node.left = want;
            }
        }
    }

    // Header and KPI text.
    let quote = quote_of(&snapshot, good);
    let name = detail.map(|d| d.name.clone()).or_else(|| quote.map(|q| q.name.clone())).unwrap_or_else(|| format!("good {good}"));
    let auction = detail.map(|d| d.is_auctioned).unwrap_or_else(|| snapshot.auction_goods.iter().any(|q| q.good == good));
    let cur = snapshot.currency_name.clone();
    let off = hidden.is_hidden(good);
    for (kind, mut t, mut c) in texts.iter_mut() {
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
            ExpandedText::VolumeNote => (format!("timeframe {}", expanded.timeframe.label()), MUTED),
            ExpandedText::Status => (
                if detail.is_none() {
                    "Waiting for the simulation thread to send this good's detail...".to_string()
                } else if off {
                    "This good is hidden from the chart and ticker.".to_string()
                } else {
                    String::new()
                },
                MUTED,
            ),
        };
        if t.0 != s {
            t.0 = s;
        }
        let want = hex(col);
        if c.0 != want {
            c.0 = want;
        }
    }
    let fav = prefs.favorites.contains(&good);
    for (action, children, mark) in buttons.iter() {
        let s = match (*mark, *action) {
            (ExpandedMark::Pin, _) => Some(if fav { "Unpin favorite" } else { "Pin favorite" }),
            (ExpandedMark::Hide, _) => Some(if off { "Show good" } else { "Hide good" }),
            _ => None,
        };
        if let Some(s) = s {
            for c in children.iter() {
                if let Ok(mut t) = button_texts.get_mut(c) {
                    if t.0 != s {
                        t.0 = s.into();
                    }
                }
            }
        }
    }
    for (mark, mut bg, mut node) in marks.iter_mut() {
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
                let want = hex(if tf == expanded.timeframe { ACTIVE } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
            ExpandedMark::Swatch(c) => {
                let active = prefs.colors.get(&good) == Some(&c);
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
        for d in [None, Some(&detail)] {
            let mut world = spawn_in_world(|p| build_expanded(p, 3, &prefs, Handle::default(), Handle::default(), d));
            let texts: Vec<String> = world.query::<&Text>().iter(&world).map(|t| t.0.clone()).collect();
            assert!(texts.iter().any(|t| t == "< Back"), "{texts:?}");
            assert!(texts.iter().any(|t| t == "Price History"));
            assert_eq!(world.query::<&ChartKind>().iter(&world).count(), 2);
            if d.is_some() {
                assert!(texts.iter().any(|t| t == "Actor Breakdown"));
                assert!(texts.iter().any(|t| t == "Bakery  #1"));
                assert!(texts.iter().any(|t| t == "Bake"));
            }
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
