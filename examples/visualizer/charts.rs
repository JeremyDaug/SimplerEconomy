//! Chart module for the visualizer.
//!
//! Every chart is a [`ChartSpec`] drawn by [`show`]. A spec holds the data and
//! a few options. [`show`] owns what all charts share: the collapse header,
//! the frame, the colors, the axes with their labels, the zero line, the day
//! x range, the y scale with negatives, the legend, the hover readout and the
//! click-to-select and click-to-hide of series. A change to any of those is
//! made once in this file and reaches every chart.
//!
//! There are two bodies. [`Body::Lines`] is one or more lines over days.
//! [`Body::Stack`] is layers stacked up from zero or down from zero. A special
//! case is an option on the spec, such as [`ChartSpec::y_range`],
//! [`ChartSpec::symmetric`] or [`ChartSpec::total`], not another draw path.

use std::collections::{BTreeSet, HashSet};

use eframe::egui;
use egui::{Color32, Pos2, Rect, Vec2};

/// Pop color, for pop-held amounts and the up side of a pop and firm split.
pub const POP: Color32 = Color32::from_rgb(80, 140, 255);
/// Firm color.
pub const FIRM: Color32 = Color32::from_rgb(80, 200, 120);
/// Institution color.
pub const INSTITUTION: Color32 = Color32::from_rgb(180, 110, 230);
/// Nation color.
pub const NATION: Color32 = Color32::from_rgb(230, 180, 60);
/// Pop color for the consumed or removed side.
pub const POP_USED: Color32 = Color32::from_rgb(230, 150, 60);
/// Firm color for the consumed or removed side.
pub const FIRM_USED: Color32 = Color32::from_rgb(200, 90, 160);
/// Money in.
pub const INCOME: Color32 = Color32::from_rgb(80, 200, 120);
/// Money out.
pub const EXPENSES: Color32 = Color32::from_rgb(255, 120, 80);
/// Goods and coin held.
pub const SAVINGS: Color32 = Color32::from_rgb(220, 180, 60);
/// Subsistence income.
pub const SUBSISTENCE: Color32 = Color32::from_rgb(80, 160, 255);
/// Time spent on subsistence.
pub const TIME_SUBSISTENCE: Color32 = Color32::from_rgb(80, 200, 120);
/// Time spent on craft.
pub const CRAFT: Color32 = Color32::from_rgb(220, 180, 60);
/// Time spent on labor.
pub const LABOR: Color32 = Color32::from_rgb(80, 160, 255);
/// Basic, common and luxury tiers of standard of living.
pub const TIER_BASIC: Color32 = Color32::from_rgb(70, 140, 220);
pub const TIER_COMMON: Color32 = Color32::from_rgb(80, 180, 90);
pub const TIER_LUXURY: Color32 = Color32::from_rgb(210, 170, 60);
/// Neutral single line.
pub const LINE: Color32 = Color32::from_rgb(80, 160, 255);
/// Second neutral single line.
pub const LINE_ALT: Color32 = Color32::from_rgb(180, 100, 220);

/// Colors cycled over series keys.
const PALETTE: [Color32; 8] = [
    Color32::from_rgb(80, 160, 255),
    Color32::from_rgb(255, 120, 80),
    Color32::from_rgb(80, 200, 120),
    Color32::from_rgb(220, 180, 60),
    Color32::from_rgb(180, 100, 220),
    Color32::from_rgb(60, 200, 200),
    Color32::from_rgb(220, 80, 140),
    Color32::from_rgb(160, 160, 160),
];

/// Alpha of every stacked fill.
const FILL_ALPHA: u8 = 170;
const FRAME_FILL: Color32 = Color32::from_gray(24);
const FRAME_STROKE: Color32 = Color32::from_gray(60);
const GUIDE: Color32 = Color32::from_gray(50);
const ZERO: Color32 = Color32::from_gray(110);
const CROSSHAIR: Color32 = Color32::from_gray(140);
const LABEL: Color32 = Color32::from_gray(180);
/// Space inside the frame for y labels, the top gap, the right gap and day labels.
const MARGIN_LEFT: f32 = 46.0;
const MARGIN_TOP: f32 = 6.0;
const MARGIN_RIGHT: f32 = 8.0;
const MARGIN_BOTTOM: f32 = 16.0;
/// Pixels from a line point that count as pointing at it.
const HOVER_RADIUS: f32 = 12.0;
const CLICK_RADIUS: f32 = 14.0;

/// What a click on a chart line meant.
pub enum ChartAction {
    Select(usize),
    Hide(usize),
}

/// # Color For
///
/// The palette color for series `key`. The same key keeps its color when
/// other series are hidden.
pub fn color_for(key: usize) -> Color32 {
    PALETTE[key % PALETTE.len()]
}

/// Collapsed charts and sections, and every chart key drawn so far.
///
/// Keys are `scope/name`. The scope, the part before the first `/`, groups a
/// window's charts so one window can collapse or expand all of its own.
#[derive(Default)]
pub struct ChartState {
    collapsed: HashSet<String>,
    seen: BTreeSet<String>,
}

impl ChartState {
    /// # Is Collapsed
    ///
    /// True when `key` is collapsed.
    pub fn is_collapsed(&self, key: &str) -> bool {
        self.collapsed.contains(key)
    }

    /// # Toggle
    ///
    /// Flips `key` between collapsed and open.
    pub fn toggle(&mut self, key: &str) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_string());
        }
    }

    /// # Note Seen
    ///
    /// Remembers `key` as drawn, so [`Self::collapse_scope`] can reach it.
    pub fn note_seen(&mut self, key: &str) {
        if !self.seen.contains(key) {
            self.seen.insert(key.to_string());
        }
    }

    /// # Collapse Scope
    ///
    /// Collapses every chart drawn so far under `scope`. Sections stay as
    /// they are, since a collapsed section hides its charts anyway.
    pub fn collapse_scope(&mut self, scope: &str) {
        let prefix = format!("{scope}/");
        let section = format!("{scope}/section/");
        for key in self.seen.iter().filter(|k| k.starts_with(&prefix) && !k.starts_with(&section)) {
            self.collapsed.insert(key.clone());
        }
    }

    /// # Expand Scope
    ///
    /// Opens every chart and section under `scope`.
    pub fn expand_scope(&mut self, scope: &str) {
        let prefix = format!("{scope}/");
        self.collapsed.retain(|k| !k.starts_with(&prefix));
    }
}

/// One line over days.
pub struct Series {
    /// Id a click reports. Also picks the palette color.
    pub key: usize,
    /// Name shown when the pointer is on the line.
    pub name: String,
    pub color: Color32,
    /// Day and value, oldest first.
    pub points: Vec<(u64, f64)>,
}

impl Series {
    /// # New
    ///
    /// A series for `key` in its palette color.
    pub fn new(key: usize, name: impl Into<String>, points: Vec<(u64, f64)>) -> Self {
        Self { key, name: name.into(), color: color_for(key), points }
    }

    /// # Colored
    ///
    /// The same series in `color`.
    pub fn colored(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }
}

/// Which side of zero a layer stacks on.
#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Up,
    Down,
}

/// One band of a stack. Its values line up with the stack's days.
pub struct Layer {
    pub name: &'static str,
    pub color: Color32,
    pub side: Side,
    pub values: Vec<f64>,
}

impl Layer {
    /// # New
    ///
    /// A layer from any run of values.
    pub fn new(name: &'static str, color: Color32, side: Side, values: impl IntoIterator<Item = f64>) -> Self {
        Self { name, color, side, values: values.into_iter().collect() }
    }
}

/// What a chart draws.
pub enum Body {
    Lines(Vec<Series>),
    Stack { days: Vec<u64>, layers: Vec<Layer> },
}

/// How values read on the axis and in the hover readout.
#[derive(Clone, Copy, PartialEq)]
pub enum Fmt {
    /// Decimals chosen from the size of the number.
    Auto,
    /// Value times 100 and a percent sign.
    Percent,
}

/// One chart: its data and options.
pub struct ChartSpec {
    /// Collapse key, `scope/name`. Unique across the app.
    pub key: String,
    pub title: String,
    pub size: Vec2,
    pub body: Body,
    /// Fixed y range. A stack uses only the top and always starts at zero.
    pub y_range: Option<(f64, f64)>,
    /// A stack with a down side gives both sides one scale.
    pub symmetric: bool,
    /// Left-click selects the nearest line and right-click hides it.
    pub clickable: bool,
    pub fmt: Fmt,
    /// A stack's hover readout ends with the sum of its up layers under this name.
    pub total: Option<&'static str>,
}

impl ChartSpec {
    /// # Lines
    ///
    /// A line chart of `series`.
    pub fn lines(key: impl Into<String>, title: impl Into<String>, series: Vec<Series>) -> Self {
        Self::with_body(key, title, Body::Lines(series))
    }

    /// # Stack
    ///
    /// A stacked chart of `layers` over `days`.
    pub fn stack(key: impl Into<String>, title: impl Into<String>, days: Vec<u64>, layers: Vec<Layer>) -> Self {
        Self::with_body(key, title, Body::Stack { days, layers })
    }

    fn with_body(key: impl Into<String>, title: impl Into<String>, body: Body) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            size: Vec2::new(320.0, 180.0),
            body,
            y_range: None,
            symmetric: false,
            clickable: false,
            fmt: Fmt::Auto,
            total: None,
        }
    }

    pub fn size(mut self, size: Vec2) -> Self {
        self.size = size;
        self
    }

    pub fn y_range(mut self, lo: f64, hi: f64) -> Self {
        self.y_range = Some((lo, hi));
        self
    }

    pub fn symmetric(mut self) -> Self {
        self.symmetric = true;
        self
    }

    pub fn clickable(mut self) -> Self {
        self.clickable = true;
        self
    }

    pub fn percent(mut self) -> Self {
        self.fmt = Fmt::Percent;
        self
    }

    pub fn total(mut self, name: &'static str) -> Self {
        self.total = Some(name);
        self
    }
}

/// Maps values to screen y. Above zero and below zero may scale differently.
struct YMap {
    zero: f32,
    up: f32,
    down: f32,
    /// Largest value above zero and the most below it, as positive numbers.
    hi: f64,
    lo: f64,
    /// Values a guide line and label are drawn at.
    ticks: Vec<f64>,
}

impl YMap {
    fn up_y(&self, v: f64) -> f32 {
        self.zero - v as f32 * self.up
    }

    fn down_y(&self, v: f64) -> f32 {
        self.zero + v as f32 * self.down
    }

    fn y(&self, v: f64) -> f32 {
        if v >= 0.0 { self.up_y(v) } else { self.down_y(-v) }
    }

    fn span(&self) -> f64 {
        self.hi + self.lo
    }
}

/// # Show
///
/// Draws `spec` under its collapse header and reports a click on a line.
///
/// The header is a collapse button, the title and, for a stack, a colored
/// legend. A collapsed chart keeps its width and draws nothing else. An open
/// chart is drawn by [`paint`]. Only a clickable chart reports a click.
pub fn show(ui: &mut egui::Ui, state: &mut ChartState, spec: ChartSpec) -> Option<ChartAction> {
    state.note_seen(&spec.key);
    let open = !state.is_collapsed(&spec.key);
    let mut action = None;
    ui.vertical(|ui| {
        ui.set_min_width(spec.size.x);
        ui.horizontal(|ui| {
            let button = ui.small_button(if open { "−" } else { "+" });
            if button.on_hover_text(if open { "Collapse this chart" } else { "Expand this chart" }).clicked() {
                state.toggle(&spec.key);
            }
            ui.label(&spec.title);
            if let Body::Stack { layers, .. } = &spec.body {
                for layer in layers {
                    ui.colored_label(layer.color, layer.name);
                }
            }
        });
        if open {
            action = paint(ui, &spec);
        }
    });
    action
}

/// # Paint
///
/// Draws the frame, scale, guides, body and hover of `spec`.
fn paint(ui: &mut egui::Ui, spec: &ChartSpec) -> Option<ChartAction> {
    let sense = if spec.clickable { egui::Sense::click() } else { egui::Sense::hover() };
    let (response, painter) = ui.allocate_painter(spec.size, sense);
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, FRAME_FILL);
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, FRAME_STROKE), egui::StrokeKind::Inside);
    let plot = Rect::from_min_max(
        rect.left_top() + Vec2::new(MARGIN_LEFT, MARGIN_TOP),
        rect.right_bottom() - Vec2::new(MARGIN_RIGHT, MARGIN_BOTTOM),
    );
    let (day_lo, day_hi) = match day_range(&spec.body) {
        Some(range) => range,
        None => return None,
    };
    let ymap = y_map(spec, plot);
    paint_guides(&painter, plot, &ymap, spec.fmt);
    paint_day_axis(&painter, plot, day_lo, day_hi);
    match &spec.body {
        Body::Lines(series) => paint_lines(&painter, plot, &ymap, series, day_lo, day_hi),
        Body::Stack { days, layers } => paint_stack(&painter, plot, &ymap, days, layers, day_lo, day_hi),
    }
    let pointer = response.hover_pos().filter(|p| plot.contains(*p));
    if let Some(pointer) = pointer {
        paint_hover(&painter, plot, &ymap, spec, pointer, day_lo, day_hi);
    }
    if spec.clickable {
        if let (Body::Lines(series), Some(click)) = (&spec.body, response.interact_pointer_pos()) {
            if let Some(key) = nearest_series(series, &ymap, plot, click, day_lo, day_hi, CLICK_RADIUS).map(|n| n.series.key) {
                if response.secondary_clicked() {
                    return Some(ChartAction::Hide(key));
                }
                if response.clicked() {
                    return Some(ChartAction::Select(key));
                }
            }
        }
    }
    None
}

/// # Day Range
///
/// The first and last day over everything in `body`, so every series shares
/// one x range. `None` when there is no data.
fn day_range(body: &Body) -> Option<(u64, u64)> {
    match body {
        Body::Lines(series) => {
            let lo = series.iter().filter_map(|s| s.points.first()).map(|p| p.0).min()?;
            let hi = series.iter().filter_map(|s| s.points.last()).map(|p| p.0).max()?;
            Some((lo, hi))
        }
        Body::Stack { days, .. } => Some((*days.first()?, *days.last()?)),
    }
}

/// # Day X
///
/// The x of `day` in `plot` for the range `lo` to `hi`. A one-day range sits
/// at the left edge.
fn day_x(plot: Rect, day: u64, lo: u64, hi: u64) -> f32 {
    let span = hi.saturating_sub(lo).max(1) as f32;
    plot.left() + (day.saturating_sub(lo) as f32 / span) * plot.width()
}

/// # Y Map
///
/// Picks the y scale. Lines run from the lower of zero and their minimum to
/// their maximum, or the fixed range. A stack runs up from zero by its tallest
/// up stack and, with a down side, down by its tallest down stack, or by the
/// same amount when symmetric.
fn y_map(spec: &ChartSpec, plot: Rect) -> YMap {
    match &spec.body {
        Body::Lines(series) => {
            let values = series.iter().flat_map(|s| s.points.iter().map(|p| p.1));
            let (lo, hi) = match spec.y_range {
                Some(range) => range,
                None => {
                    let hi = values.clone().fold(0.01_f64, f64::max);
                    let lo = values.fold(0.0_f64, f64::min);
                    (lo, hi)
                }
            };
            let span = (hi - lo).max(0.01);
            let px = plot.height() / span as f32;
            let zero = plot.bottom() - (-lo.min(0.0)) as f32 * px;
            let ticks = (0..=3).map(|k| lo + span * k as f64 / 3.0).collect();
            YMap { zero, up: px, down: px, hi: hi.max(0.0), lo: (-lo).max(0.0), ticks }
        }
        Body::Stack { days, layers } => {
            let sums = |side: Side| -> f64 {
                (0..days.len())
                    .map(|k| {
                        layers.iter().filter(|l| l.side == side)
                            .map(|l| l.values.get(k).copied().unwrap_or(0.0).max(0.0))
                            .sum::<f64>()
                    })
                    .fold(0.01, f64::max)
            };
            let has_down = layers.iter().any(|l| l.side == Side::Down);
            let mut max_up = spec.y_range.map(|r| r.1).unwrap_or_else(|| sums(Side::Up));
            let mut max_dn = if has_down { sums(Side::Down) } else { 0.0 };
            if spec.symmetric && has_down {
                max_up = max_up.max(max_dn);
                max_dn = max_up;
            }
            let zero = if has_down { (plot.top() + plot.bottom()) * 0.5 } else { plot.bottom() };
            let up = (zero - plot.top()) / max_up as f32;
            let down = if has_down { (plot.bottom() - zero) / max_dn as f32 } else { 0.0 };
            let mut ticks = vec![0.0, max_up * 0.5, max_up];
            if has_down {
                ticks.extend([-max_dn * 0.5, -max_dn]);
            }
            YMap { zero, up, down, hi: max_up, lo: max_dn, ticks }
        }
    }
}

/// # Paint Guides
///
/// Guide lines and y labels at the scale's ticks, and a brighter line at zero
/// when the scale goes below it.
fn paint_guides(painter: &egui::Painter, plot: Rect, ymap: &YMap, fmt: Fmt) {
    for &tick in &ymap.ticks {
        let y = ymap.y(tick);
        painter.line_segment(
            [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            egui::Stroke::new(1.0, GUIDE),
        );
        painter.text(
            Pos2::new(plot.left() - 3.0, y),
            egui::Align2::RIGHT_CENTER,
            format_axis(tick, ymap.span(), fmt),
            egui::FontId::proportional(9.0),
            LABEL,
        );
    }
    if ymap.lo > 0.0 {
        painter.line_segment(
            [Pos2::new(plot.left(), ymap.zero), Pos2::new(plot.right(), ymap.zero)],
            egui::Stroke::new(1.0, ZERO),
        );
    }
}

/// # Paint Day Axis
///
/// Day numbers under `plot`: the first day, the last, and three between,
/// placed by day.
fn paint_day_axis(painter: &egui::Painter, plot: Rect, lo: u64, hi: u64) {
    let ticks = if hi > lo { 4 } else { 0 };
    for k in 0..=ticks {
        let day = if ticks == 0 { lo } else { lo + ((hi - lo) as f64 * k as f64 / ticks as f64).round() as u64 };
        painter.text(
            Pos2::new(day_x(plot, day, lo, hi), plot.bottom() + 2.0),
            egui::Align2::CENTER_TOP,
            format!("{day}"),
            egui::FontId::proportional(9.0),
            LABEL,
        );
    }
}

/// # Paint Lines
///
/// Each series as a polyline. One series is drawn thicker.
fn paint_lines(painter: &egui::Painter, plot: Rect, ymap: &YMap, series: &[Series], lo: u64, hi: u64) {
    let width = if series.len() == 1 { 2.0 } else { 1.5 };
    for s in series {
        let points: Vec<Pos2> = s.points.iter()
            .map(|(day, v)| Pos2::new(day_x(plot, *day, lo, hi), ymap.y(*v)))
            .collect();
        if points.len() >= 2 {
            painter.add(egui::Shape::line(points, egui::Stroke::new(width, s.color)));
        }
    }
}

/// # Paint Stack
///
/// Each layer as a mesh of quads between neighboring days. Up layers stack above zero
/// in order and down layers below it.
fn paint_stack(painter: &egui::Painter, plot: Rect, ymap: &YMap, days: &[u64], layers: &[Layer], lo: u64, hi: u64) {
    for side in [Side::Up, Side::Down] {
        let y_of = |v: f64| if side == Side::Up { ymap.up_y(v) } else { ymap.down_y(v) };
        let mut base = vec![0.0_f64; days.len()];
        for layer in layers.iter().filter(|l| l.side == side) {
            let top: Vec<f64> = (0..days.len())
                .map(|k| base[k] + layer.values.get(k).copied().unwrap_or(0.0).max(0.0))
                .collect();
            let fill = fill_color(layer.color);
            // One mesh per layer, so neighboring days do not leave seams.
            let mut mesh = egui::Mesh::default();
            for k in 0..days.len() {
                let x = day_x(plot, days[k], lo, hi);
                mesh.colored_vertex(Pos2::new(x, y_of(base[k])), fill);
                mesh.colored_vertex(Pos2::new(x, y_of(top[k])), fill);
            }
            for k in 0..days.len().saturating_sub(1) {
                let i = (2 * k) as u32;
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i + 1, i + 3, i + 2);
            }
            painter.add(egui::Shape::mesh(mesh));
            base = top;
        }
    }
}

/// # Fill Color
///
/// `color` at the one alpha every stacked fill uses.
fn fill_color(color: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), FILL_ALPHA)
}

/// A line point found by [`nearest_series`].
struct Near<'a> {
    series: &'a Series,
    index: usize,
    point: Pos2,
}

/// # Nearest Series
///
/// The point of any line within `radius` of `at`, the closest if several.
/// Lines are tested at their points, not along their segments.
fn nearest_series<'a>(
    series: &'a [Series], ymap: &YMap, plot: Rect, at: Pos2, lo: u64, hi: u64, radius: f32,
) -> Option<Near<'a>> {
    let mut best: Option<(f32, Near<'a>)> = None;
    for s in series {
        for (index, (day, v)) in s.points.iter().enumerate() {
            let point = Pos2::new(day_x(plot, *day, lo, hi), ymap.y(*v));
            let d = at.distance(point);
            if d < radius && best.as_ref().map(|(bd, _)| d < *bd).unwrap_or(true) {
                best = Some((d, Near { series: s, index, point }));
            }
        }
    }
    best.map(|(_, n)| n)
}

/// # Paint Hover
///
/// The readout for the pointer. A stack, or a chart with one line, shows a
/// crosshair at the nearest day and every value that day. A chart with many
/// lines names the line under the pointer.
fn paint_hover(painter: &egui::Painter, plot: Rect, ymap: &YMap, spec: &ChartSpec, pointer: Pos2, lo: u64, hi: u64) {
    let font = egui::FontId::proportional(11.0);
    match &spec.body {
        Body::Lines(series) if series.len() != 1 => {
            if let Some(near) = nearest_series(series, ymap, plot, pointer, lo, hi, HOVER_RADIUS) {
                let (day, value) = near.series.points[near.index];
                painter.circle_filled(near.point, 3.0, Color32::WHITE);
                painter.text(
                    pointer + Vec2::new(8.0, -14.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{}: {}  (day {})", near.series.name, format_value(value, spec.fmt), day),
                    font,
                    Color32::WHITE,
                );
            }
        }
        Body::Lines(series) => {
            let Some(only) = series.first() else { return };
            let nearest = only.points.iter()
                .min_by(|a, b| {
                    let da = (day_x(plot, a.0, lo, hi) - pointer.x).abs();
                    let db = (day_x(plot, b.0, lo, hi) - pointer.x).abs();
                    da.total_cmp(&db)
                });
            if let Some((day, value)) = nearest {
                crosshair(painter, plot, day_x(plot, *day, lo, hi));
                painter.text(
                    pointer + Vec2::new(8.0, -12.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("Day {}  {}", day, format_value(*value, spec.fmt)),
                    font,
                    Color32::WHITE,
                );
            }
        }
        Body::Stack { days, layers } => {
            let Some(k) = (0..days.len()).min_by(|a, b| {
                let da = (day_x(plot, days[*a], lo, hi) - pointer.x).abs();
                let db = (day_x(plot, days[*b], lo, hi) - pointer.x).abs();
                da.total_cmp(&db)
            }) else {
                return;
            };
            crosshair(painter, plot, day_x(plot, days[k], lo, hi));
            let mut lines = vec![format!("day {}", days[k])];
            let mut up_sum = 0.0;
            for layer in layers {
                let v = layer.values.get(k).copied().unwrap_or(0.0);
                if layer.side == Side::Up {
                    up_sum += v;
                }
                lines.push(format!("{} {}", layer.name, format_value(v, spec.fmt)));
            }
            if let Some(name) = spec.total {
                lines.push(format!("{} {}", name, format_value(up_sum, Fmt::Auto)));
            }
            painter.text(
                pointer + Vec2::new(8.0, -14.0),
                egui::Align2::LEFT_BOTTOM,
                lines.join("\n"),
                font,
                Color32::WHITE,
            );
        }
    }
}

/// # Crosshair
///
/// A vertical line at `x` across `plot`.
fn crosshair(painter: &egui::Painter, plot: Rect, x: f32) {
    painter.line_segment(
        [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
        egui::Stroke::new(1.0, CROSSHAIR),
    );
}

/// # Format Axis
///
/// An axis label for `v` on a scale `span` tall: fewer decimals as the span grows.
fn format_axis(v: f64, span: f64, fmt: Fmt) -> String {
    match fmt {
        Fmt::Percent => format!("{:.0}%", v * 100.0),
        Fmt::Auto => {
            let decimals = if span >= 100.0 { 0 } else if span >= 10.0 { 1 } else if span >= 1.0 { 2 } else if span >= 0.1 { 3 } else { 4 };
            format!("{:.*}", decimals, v)
        }
    }
}

/// # Format Value
///
/// A readout for `v`: fewer decimals as the number grows.
fn format_value(v: f64, fmt: Fmt) -> String {
    match fmt {
        Fmt::Percent => format!("{:.0}%", v * 100.0),
        Fmt::Auto => {
            let a = v.abs();
            let decimals = if a >= 1000.0 { 0 } else if a >= 10.0 { 2 } else if a >= 1.0 { 3 } else { 4 };
            format!("{:.*}", decimals, v)
        }
    }
}
