//! # Tech Tree
//!
//! Pass 2 data screen showing the world's technology tree as a printed
//! chart: the lowest tier sits at the bottom and each higher tier one row
//! up, every industry gets its own soft vertical color band, dotted
//! horizontal rules separate the tiers, and smooth cubic curves run from
//! the top of each prerequisite card up to the bottom of the tech it
//! unlocks, ending in an arrowhead.
//!
//! Bands, tier rules, curves, and arrowheads are rasterized (anti-aliased)
//! onto one RGBA image shown behind absolutely positioned tech cards, so
//! the drawing and the cards share one pixel grid and scroll together.
//!
//! Tech data comes from [SimSnapshot::techs], read from the sim's
//! [`simpler_economy::game::techtree::TechTree`]: a tech's tier is 0 with
//! no parents, else one more than its highest parent, and its industry is
//! its first category tag.

use std::collections::{BTreeMap, BTreeSet};

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::ui_widgets::Button;

use crate::palette::{hex, CREAM, INK, OCHRE, PAPER_SHADE, SAGE, TERRACOTTA};
use crate::sim_bridge::{SimSnapshot, TechSnapshot, TechStatus};
use crate::UiAction;

// ---------- palette ----------

const PARCHMENT: u32 = 0xF5EFE1;
const MUTED: u32 = 0x5E5952;
/// Soft warm grey ink for curves whose prerequisite is not yet discovered.
const FAINT_INK: u32 = 0xA39B8C;
/// Dotted tier rules.
const RULE_INK: u32 = 0x6E665B;
/// Highlight for the selected tech's prerequisite and unlock curves.
const HIGHLIGHT: u32 = TERRACOTTA;

/// Soft matte washes for industry bands, cycled in column order.
pub const BAND_WASHES: [u32; 8] = [
    0xDCE3D2, // sage
    0xEFE3C2, // ochre
    0xD6E0E6, // dusty blue
    0xEDD9CC, // terracotta
    0xE1DCE6, // lavender grey
    0xEAE0CC, // warm sand
    0xD9E4DF, // pale teal
    0xE9DCD9, // dusty rose
];

// ---------- layout constants (logical px) ----------

/// Smallest Tech Tree zoom. Low enough to fit the full comprehensive
/// tree (about 8,500 px wide) into the chart viewport.
pub const MIN_ZOOM: f32 = 0.1;

pub const CARD_W: f32 = 168.0;
pub const CARD_H: f32 = 94.0;
const CARD_GAP: f32 = 16.0;
const BAND_PAD: f32 = 16.0;
const MIN_BAND_W: f32 = 180.0;
/// Height of one tier row.
pub const TIER_H: f32 = 156.0;
/// Left margin holding the tier labels.
pub const LEFT_MARGIN: f32 = 72.0;
/// Top strip holding the industry headers.
pub const HEADER_H: f32 = 54.0;
const BOTTOM_PAD: f32 = 22.0;
const RIGHT_PAD: f32 = 18.0;

/// # Tech Tree State
///
/// Whether the Tech Tree screen is open, which tech is selected, the
/// canvas pan/zoom, and the user's industry category ordering and
/// visibility toggles.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct TechTreeState {
    pub open: bool,
    pub selected: Option<usize>,
    /// Canvas offset in logical pixels inside the chart viewport.
    pub pan: Vec2,
    /// Canvas scale factor ([MIN_ZOOM]..=2.0).
    pub zoom: f32,
    /// User-ordered industry names.
    pub category_order: Vec<String>,
    /// Industries currently hidden from the chart.
    pub hidden_categories: BTreeSet<String>,
    /// Request a fresh default pan (bottom-aligned) on next layout pass.
    pub reset_pending: bool,
    /// Tech to center on the next layout pass, after following a detail link.
    pub center_pending: Option<usize>,
}

impl Default for TechTreeState {
    fn default() -> Self {
        Self {
            open: false,
            selected: None,
            pan: Vec2::ZERO,
            zoom: 1.0,
            category_order: Vec::new(),
            hidden_categories: BTreeSet::new(),
            reset_pending: false,
            center_pending: None,
        }
    }
}

impl TechTreeState {
    /// Ensures `category_order` contains every industry in `techs`,
    /// preserving any existing user order and dropping industries no
    /// longer in the world.
    pub fn sync_categories(&mut self, techs: &[TechSnapshot]) {
        let default_order = industry_order(techs);
        let present: BTreeSet<&str> = default_order.iter().map(String::as_str).collect();
        self.category_order.retain(|c| present.contains(c.as_str()));
        for name in &default_order {
            if !self.category_order.contains(name) {
                self.category_order.push(name.clone());
            }
        }
        self.hidden_categories.retain(|c| present.contains(c.as_str()));
    }

    /// Visible industries in the user's current order.
    pub fn visible_industries(&self, techs: &[TechSnapshot]) -> Vec<String> {
        let default_order = industry_order(techs);
        let source = if self.category_order.is_empty() { &default_order } else { &self.category_order };
        source
            .iter()
            .filter(|name| !self.hidden_categories.contains(*name))
            .cloned()
            .collect()
    }

    /// Moves category at `idx` left (`-1`) or right (`+1`).
    pub fn move_category(&mut self, idx: usize, delta: i8) {
        if idx >= self.category_order.len() || delta == 0 {
            return;
        }
        let target = if delta < 0 {
            idx.saturating_sub(1)
        } else {
            (idx + 1).min(self.category_order.len().saturating_sub(1))
        };
        if target != idx {
            self.category_order.swap(idx, target);
        }
    }

    /// Hides or shows the category at `idx`.
    pub fn toggle_category(&mut self, idx: usize) {
        let Some(name) = self.category_order.get(idx).cloned() else { return };
        if !self.hidden_categories.remove(&name) {
            self.hidden_categories.insert(name);
        }
    }

    /// Shows every category.
    pub fn show_all_categories(&mut self) {
        self.hidden_categories.clear();
    }

    /// Resets pan and zoom to the default view.
    pub fn reset_view(&mut self) {
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.reset_pending = true;
        self.center_pending = None;
    }

    /// # Begin Open
    ///
    /// Opens the screen and returns to the default view (zoom 1, bottom of
    /// the chart), so a zoom left over from an earlier visit cannot leave
    /// the chart out of view.
    pub fn begin_open(&mut self) {
        self.open = true;
        self.reset_view();
    }
}

/// Reusable canvas image handle, kept while the screen is unloaded.
#[derive(Resource, Debug, Clone)]
pub struct TechTreeCanvas {
    pub image: Handle<Image>,
}

/// The screen root.
#[derive(Component)]
pub struct TechTreeRoot;

/// The scrollable viewport holding the chart.
#[derive(Component)]
pub struct TechTreeScroll;

/// The scrollable Tech details panel.
#[derive(Component)]
pub struct TechInspector;

/// Research and holder section of the Tech details panel.
#[derive(Component)]
pub struct TechInspectorKnowledge;

/// Text showing the selected tech's research or holders.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TechKnowledgeText {
    Research,
    Holders,
}

/// A prerequisite or unlock link inside the Tech details panel.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TechLink(pub usize);

/// The chart content (canvas image plus cards and labels).
#[derive(Component)]
pub struct TechTreeContent;

/// The canvas image node.
#[derive(Component)]
pub struct TechTreeImage;

/// One tech card.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TechCard(pub usize);

/// Text inside a tech card.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TechCardText {
    Name(usize),
    Badge(usize),
    Info(usize),
}

/// The status badge background of a card.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TechBadge(pub usize);

/// Text in the inspector panel.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorText {
    Title,
    Status,
    Meta,
    Description,
    Section(InspectorSection),
    Empty(InspectorSection),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorSection {
    Prerequisites,
    Unlocks,
    Processes,
    Goods,
    Effects,
}

/// The inspector's status badge (holds the [InspectorText::Status] text).
#[derive(Component)]
pub struct InspectorStatusBadge;

/// Hosts for the clickable prerequisite / unlock chips, rebuilt on selection.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectorChips(pub InspectorSection);

/// Header summary line.
#[derive(Component)]
pub struct TechTreeSummary;

/// Current Tech Tree zoom level in the header.
#[derive(Component)]
pub struct TechTreeZoomLabel;

/// Host for the industry category reorder & visibility controls.
#[derive(Component)]
pub struct TechTreeCategoriesBar;

// ---------- layout ----------

/// One industry column.
#[derive(Clone, Debug, PartialEq)]
pub struct IndustryBand {
    pub name: String,
    pub x0: f32,
    pub x1: f32,
    pub wash: u32,
}

/// One placed tech card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardRect {
    pub tech: usize,
    pub tier: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl CardRect {
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn top(&self) -> f32 {
        self.y
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// A dotted horizontal rule between two adjacent tiers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TierRule {
    /// The tier below the rule.
    pub lower_tier: usize,
    pub y: f32,
}

/// # Tech Tree Layout
///
/// Where every card, industry band, and tier rule goes on the chart, in
/// chart pixels (y grows downward).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TechLayout {
    pub width: f32,
    pub height: f32,
    pub max_tier: usize,
    pub bands: Vec<IndustryBand>,
    pub cards: Vec<CardRect>,
    pub rules: Vec<TierRule>,
    /// Vertical center of each tier row, indexed by tier.
    pub tier_centers: Vec<f32>,
}

impl TechLayout {
    pub fn card(&self, tech: usize) -> Option<&CardRect> {
        self.cards.iter().find(|c| c.tech == tech)
    }
}

/// Industry column of a tech: its first category tag, or "General".
pub fn industry_of(t: &TechSnapshot) -> String {
    t.industry().to_string()
}

/// Orders industries: those whose lowest tech sits lowest in the tree
/// first, then by the lowest tech id, so foundational industries are on the left.
pub fn industry_order(techs: &[TechSnapshot]) -> Vec<String> {
    let mut keys: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for t in techs {
        let k = keys.entry(industry_of(t)).or_insert((usize::MAX, usize::MAX));
        k.0 = k.0.min(t.tier);
        k.1 = k.1.min(t.id);
    }
    let mut v: Vec<(String, (usize, usize))> = keys.into_iter().collect();
    v.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    v.into_iter().map(|(n, _)| n).collect()
}

/// # Compute Layout
///
/// Places techs by tier (lowest tier at the bottom) and industry column.
/// Techs sharing an industry and tier sit side by side, centered in their
/// band; a band is wide enough for its busiest tier and its header label.
pub fn compute_layout(techs: &[TechSnapshot]) -> TechLayout {
    compute_layout_with(techs, &industry_order(techs))
}

/// # Compute Layout With
///
/// Places only techs whose industry is in `industries`, laying out
/// columns in the exact order given by `industries`.
pub fn compute_layout_with(techs: &[TechSnapshot], industries: &[String]) -> TechLayout {
    let visible_set: BTreeSet<&str> = industries.iter().map(String::as_str).collect();
    let visible_techs: Vec<&TechSnapshot> = techs
        .iter()
        .filter(|t| visible_set.contains(industry_of(t).as_str()))
        .collect();
    let max_tier = visible_techs.iter().map(|t| t.tier).max().unwrap_or(0);
    let tiers = max_tier + 1;

    // Group ids by (industry index, tier), ordered by id.
    let mut groups: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    let mut sorted = visible_techs;
    sorted.sort_by_key(|t| t.id);
    for t in sorted {
        let Some(ind) = industries.iter().position(|n| *n == industry_of(t)) else { continue };
        groups.entry((ind, t.tier)).or_default().push(t.id);
    }

    let mut bands = Vec::new();
    let mut x = LEFT_MARGIN;
    for (i, name) in industries.iter().enumerate() {
        let busiest = (0..tiers).map(|tier| groups.get(&(i, tier)).map_or(0, Vec::len)).max().unwrap_or(0).max(1);
        let cards_w = busiest as f32 * CARD_W + (busiest as f32 - 1.0) * CARD_GAP + 2.0 * BAND_PAD;
        // Header label: about 8.6 px per character at 16 px, plus padding.
        let label_w = pretty_industry(name).chars().count() as f32 * 8.6 + 28.0;
        let w = cards_w.max(label_w).max(MIN_BAND_W);
        bands.push(IndustryBand { name: name.clone(), x0: x, x1: x + w, wash: BAND_WASHES[i % BAND_WASHES.len()] });
        x += w;
    }
    let width = x + RIGHT_PAD;
    let height = HEADER_H + tiers as f32 * TIER_H + BOTTOM_PAD;

    // Tier t row: counted from the top, so tier 0 is the lowest row.
    let row_top = |tier: usize| HEADER_H + (max_tier - tier) as f32 * TIER_H;
    let tier_centers: Vec<f32> = (0..tiers).map(|t| row_top(t) + TIER_H / 2.0).collect();

    let tier_of: BTreeMap<usize, usize> = techs.iter().map(|t| (t.id, t.tier)).collect();
    let mut cards = Vec::new();
    for ((ind, tier), ids) in &groups {
        let band = &bands[*ind];
        let n = ids.len() as f32;
        let total = n * CARD_W + (n - 1.0) * CARD_GAP;
        let start = (band.x0 + band.x1) / 2.0 - total / 2.0;
        for (k, id) in ids.iter().enumerate() {
            cards.push(CardRect {
                tech: *id,
                tier: tier_of[id],
                x: start + k as f32 * (CARD_W + CARD_GAP),
                y: row_top(*tier) + (TIER_H - CARD_H) / 2.0,
                w: CARD_W,
                h: CARD_H,
            });
        }
    }
    cards.sort_by_key(|c| c.tech);

    // Rules between adjacent tiers, and one under the top header and above the bottom pad.
    let mut rules = Vec::new();
    for lower in 0..max_tier {
        rules.push(TierRule { lower_tier: lower, y: row_top(lower) });
    }
    TechLayout { width, height, max_tier, bands, cards, rules, tier_centers }
}

/// "metallurgy" -> "Metallurgy", "steel_tools" -> "Steel tools".
pub fn pretty_industry(name: &str) -> String {
    let s = name.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

/// "steel toolmaking" -> "Steel toolmaking".
pub fn pretty_name(name: &str) -> String {
    pretty_industry(name)
}

// ---------- raster canvas ----------

/// RGBA canvas for the chart backdrop.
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

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.w + x) * 4;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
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

    /// Antialiased line segment of the given thickness, as round-capped stroke.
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

    /// Round dotted horizontal line: dots every `step` px.
    pub fn dotted_hline(&mut self, x0: f32, x1: f32, y: f32, radius: f32, step: f32, color: u32) {
        let mut x = x0;
        while x <= x1 {
            self.line(x, y, x, y, radius * 2.0, color, 1.0);
            x += step;
        }
    }

    /// Antialiased cubic Bezier stroke, sampled densely and drawn as segments.
    pub fn bezier(&mut self, p: [Vec2; 4], thickness: f32, color: u32, alpha: f32) {
        let len = (p[1] - p[0]).length() + (p[2] - p[1]).length() + (p[3] - p[2]).length();
        let steps = (len / 2.0).ceil().clamp(8.0, 600.0) as usize;
        let mut prev = p[0];
        for i in 1..=steps {
            let next = cubic(p, i as f32 / steps as f32);
            self.line(prev.x, prev.y, next.x, next.y, thickness, color, alpha);
            prev = next;
        }
    }

    /// Antialiased filled triangle.
    pub fn triangle(&mut self, a: Vec2, b: Vec2, c: Vec2, color: u32, alpha: f32) {
        let xa = a.x.min(b.x).min(c.x).floor() as i64 - 1;
        let xb = a.x.max(b.x).max(c.x).ceil() as i64 + 1;
        let ya = a.y.min(b.y).min(c.y).floor() as i64 - 1;
        let yb = a.y.max(b.y).max(c.y).ceil() as i64 + 1;
        let edge = |p: Vec2, q: Vec2, r: Vec2| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
        let area = edge(a, b, c);
        if area.abs() < 1e-4 {
            return;
        }
        // Distance to each edge, signed so inside is positive.
        let sign = area.signum();
        let dist = |p: Vec2, q: Vec2, r: Vec2| sign * edge(p, q, r) / (q - p).length().max(1e-4);
        for y in ya..=yb {
            for x in xa..=xb {
                let r = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let d = dist(a, b, r).min(dist(b, c, r)).min(dist(c, a, r));
                let cov = (d + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, cov * alpha);
                }
            }
        }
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

pub fn cubic(p: [Vec2; 4], t: f32) -> Vec2 {
    let u = 1.0 - t;
    p[0] * (u * u * u) + p[1] * (3.0 * u * u * t) + p[2] * (3.0 * u * t * t) + p[3] * (t * t * t)
}

/// One prerequisite curve: from `from` (prerequisite) to `to` (the tech it unlocks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
}

pub fn edges_of(techs: &[TechSnapshot]) -> Vec<Edge> {
    let ids: BTreeSet<usize> = techs.iter().map(|t| t.id).collect();
    let mut edges = Vec::new();
    for t in techs {
        for &p in &t.parents {
            if ids.contains(&p) {
                edges.push(Edge { from: p, to: t.id });
            }
        }
    }
    edges
}

/// Horizontal span (chart px) beyond which an unselected prerequisite curve
/// is drawn only as short stubs at its two cards. On the comprehensive tree
/// many prerequisites sit in distant industry columns, and their curves run
/// nearly horizontally across the whole chart.
pub const LONG_EDGE_SPAN: f32 = 720.0;
/// Length of the stub drawn at each end of a long prerequisite link.
const EDGE_STUB: f32 = 26.0;

/// # Is Long Edge
///
/// Whether the prerequisite curve from `from` to `to` spans more than
/// [LONG_EDGE_SPAN] horizontally.
pub fn is_long_edge(from: &CardRect, to: &CardRect) -> bool {
    (from.cx() - to.cx()).abs() > LONG_EDGE_SPAN
}

/// Control points of the curve from the top of `from` to the bottom of `to`.
/// The end stops short of the card so the arrowhead tip touches it.
pub fn edge_curve(from: &CardRect, to: &CardRect, arrow_len: f32) -> [Vec2; 4] {
    let p0 = Vec2::new(from.cx(), from.top());
    let end = Vec2::new(to.cx(), to.bottom());
    // Arrive vertically: the arrow points straight up into the card.
    let p3 = end + Vec2::new(0.0, arrow_len);
    let dy = (p0.y - p3.y).max(1.0);
    let bend = (dy * 0.5).clamp(18.0, 90.0);
    [p0, p0 - Vec2::new(0.0, bend), p3 + Vec2::new(0.0, bend), p3]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeStyle {
    /// Prerequisite discovered: solid dark ink.
    Satisfied,
    /// Prerequisite not yet discovered: soft warm grey.
    Pending,
    /// On the selected tech's prerequisite or unlock path.
    Highlight,
}

pub fn edge_style(edge: Edge, techs: &[TechSnapshot], selected: Option<usize>) -> EdgeStyle {
    if selected.is_some_and(|s| s == edge.from || s == edge.to) {
        return EdgeStyle::Highlight;
    }
    let from_known = techs.iter().find(|t| t.id == edge.from).is_some_and(|t| t.status == TechStatus::Discovered);
    if from_known { EdgeStyle::Satisfied } else { EdgeStyle::Pending }
}

/// # Default Chart Pan
///
/// Pan that shows the bottom of the chart (the lowest tiers, where the
/// early and available techs sit), centered horizontally when the scaled
/// chart fits in the viewport and otherwise aligned to the left.
///
/// `pan` places the unscaled top-left; the chart is scaled about its
/// center, so the result offsets by the half size the scale removes.
pub fn default_chart_pan(chart: Vec2, zoom: f32, view: Vec2) -> Vec2 {
    let (w, h) = (chart.x, chart.y);
    let pan_x = ((view.x - w * zoom) * 0.5).max(12.0) + w * (zoom - 1.0) * 0.5;
    let pan_y = if h * zoom <= view.y - 16.0 {
        ((view.y - h * zoom) * 0.5).max(8.0)
    } else {
        (view.y - h * zoom - 8.0).min(8.0)
    } + h * (zoom - 1.0) * 0.5;
    Vec2::new(pan_x, pan_y)
}

/// # Pan After Zoom
///
/// Pan after the zoom changes from `old_zoom` to `new_zoom` that keeps the
/// chart point under the viewport center where it is, so zooming out from
/// the bottom-left default view does not slide the chart off screen.
/// `chart` and `view` are the chart and viewport sizes in logical px.
pub fn pan_after_zoom(pan: Vec2, old_zoom: f32, new_zoom: f32, chart: Vec2, view: Vec2) -> Vec2 {
    if old_zoom <= 0.0 {
        return pan;
    }
    let center = chart * 0.5;
    let view_center = view * 0.5;
    view_center - center - (view_center - pan - center) * (new_zoom / old_zoom)
}

/// # Clamp Chart Pan
///
/// Pan kept so the scaled chart stays within the viewport: centered on an
/// axis where the scaled chart is smaller than the viewport, and otherwise
/// kept covering the viewport so no blank shows past a chart edge.
///
/// `pan` places the unscaled top-left; the chart is scaled about its
/// center, so the clamp works on the scaled edges and converts back.
pub fn clamp_chart_pan(pan: Vec2, zoom: f32, chart: Vec2, view: Vec2) -> Vec2 {
    let axis = |pan: f32, size: f32, view: f32| {
        let shift = size * (1.0 - zoom) * 0.5;
        let scaled = size * zoom;
        let edge = pan + shift;
        let edge = if scaled <= view {
            (view - scaled) * 0.5
        } else {
            edge.clamp(view - scaled, 0.0)
        };
        edge - shift
    };
    Vec2::new(axis(pan.x, chart.x, view.x), axis(pan.y, chart.y, view.y))
}

/// # Draw Chart
///
/// Rasterizes industry bands, dotted tier rules, and prerequisite curves
/// with arrowheads for `layout`.
pub fn draw_chart(layout: &TechLayout, techs: &[TechSnapshot], selected: Option<usize>) -> Canvas {
    let w = layout.width.ceil().max(1.0) as usize;
    let h = layout.height.ceil().max(1.0) as usize;
    let mut c = Canvas::new(w, h, PARCHMENT);

    // Industry bands and thin separators.
    for band in &layout.bands {
        c.fill_rect(band.x0, HEADER_H - 10.0, band.x1, layout.height, band.wash, 1.0);
    }
    for band in &layout.bands {
        c.line(band.x0, HEADER_H - 10.0, band.x0, layout.height, 1.0, RULE_INK, 0.35);
    }
    if let Some(last) = layout.bands.last() {
        c.line(last.x1, HEADER_H - 10.0, last.x1, layout.height, 1.0, RULE_INK, 0.35);
    }
    // Header strip rule.
    c.line(LEFT_MARGIN * 0.3, HEADER_H - 10.0, layout.width - RIGHT_PAD * 0.4, HEADER_H - 10.0, 1.2, INK, 0.55);

    // Dotted tier rules across the whole chart.
    for rule in &layout.rules {
        c.dotted_hline(LEFT_MARGIN * 0.25, layout.width - RIGHT_PAD * 0.4, rule.y, 1.5, 9.0, RULE_INK);
    }

    // Curves: plain ones first, highlighted ones on top.
    let edges = edges_of(techs);
    let mut ordered: Vec<(Edge, EdgeStyle)> = edges.iter().map(|&e| (e, edge_style(e, techs, selected))).collect();
    ordered.sort_by_key(|(_, s)| *s == EdgeStyle::Highlight);
    for (edge, style) in ordered {
        let (Some(from), Some(to)) = (layout.card(edge.from), layout.card(edge.to)) else { continue };
        let (color, thickness, alpha) = match style {
            EdgeStyle::Satisfied => (INK, 2.2, 0.9),
            EdgeStyle::Pending => (FAINT_INK, 1.8, 0.95),
            EdgeStyle::Highlight => (HIGHLIGHT, 3.4, 1.0),
        };
        let arrow_len = if style == EdgeStyle::Highlight { 13.0 } else { 11.0 };
        let arrow_half = if style == EdgeStyle::Highlight { 6.5 } else { 5.5 };
        // Long cross-chart links: short stubs at both cards unless the link is on the selected path.
        if style != EdgeStyle::Highlight && is_long_edge(from, to) {
            let top = from.top();
            c.line(from.cx(), top, from.cx(), top - EDGE_STUB, thickness, color, alpha);
            c.line(from.cx(), top - EDGE_STUB, from.cx(), top - EDGE_STUB, thickness + 3.0, color, alpha);
            let bottom = to.bottom();
            c.line(to.cx(), bottom + arrow_len, to.cx(), bottom + arrow_len + EDGE_STUB, thickness, color, alpha);
            let tip = Vec2::new(to.cx(), bottom + 0.5);
            let base = tip + Vec2::new(0.0, arrow_len);
            c.triangle(tip, base + Vec2::new(arrow_half, 0.0), base - Vec2::new(arrow_half, 0.0), color, alpha);
            continue;
        }
        let p = edge_curve(from, to, arrow_len);
        c.bezier(p, thickness, color, alpha);
        // Arrowhead: tip at the child card's bottom edge, pointing up.
        let tip = Vec2::new(to.cx(), to.bottom() + 0.5);
        let back = p[3];
        let dir = (tip - back).normalize_or(Vec2::NEG_Y);
        let side = Vec2::new(-dir.y, dir.x);
        let base = tip - dir * arrow_len;
        c.triangle(tip, base + side * arrow_half, base - side * arrow_half, color, alpha);
        // Small dot where the curve leaves the prerequisite.
        c.line(p[0].x, p[0].y, p[0].x, p[0].y, thickness + 2.0, color, alpha);
    }
    c
}

// ---------- status styling ----------

pub fn status_colors(status: TechStatus) -> (u32, u32) {
    // (badge background, badge text)
    match status {
        TechStatus::Discovered => (SAGE, CREAM),
        TechStatus::Available => (OCHRE, INK),
        TechStatus::Locked => (0xCFC6B4, MUTED),
    }
}

fn card_fill(status: TechStatus) -> u32 {
    match status {
        TechStatus::Discovered => 0xFBF7EC,
        TechStatus::Available => 0xFBF4E0,
        TechStatus::Locked => 0xE9E2D2,
    }
}

fn fmt_num(v: f64) -> String {
    if v >= 1000.0 {
        let s = format!("{:.0}", v);
        let mut out = String::new();
        for (i, ch) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }
        out
    } else if (v - v.round()).abs() < 0.05 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// Card info line: tier and cost, plus progress when any is gathered.
pub fn card_info(t: &TechSnapshot) -> String {
    if t.start {
        return format!("Tier {}  ·  from the start", t.tier);
    }
    if t.status == TechStatus::Discovered {
        return match t.unlocked_day {
            Some(d) => format!("Tier {}  ·  day {d}", t.tier),
            None => format!("Tier {}  ·  cost {}", t.tier, fmt_num(t.cost)),
        };
    }
    let progress = t.market_experience.max(t.best_firm_experience);
    if progress > 0.0 && t.cost > 0.0 {
        format!("Tier {}  ·  {} / {}", t.tier, fmt_num(progress), fmt_num(t.cost))
    } else {
        format!("Tier {}  ·  cost {}", t.tier, fmt_num(t.cost))
    }
}

// ---------- spawning ----------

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
            width: px(width),
            height: px(34),
            border: UiRect::all(px(2)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(8)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(CREAM)),
    ))
    .with_child((Text::new(text.to_string()), TextLayout::no_wrap(), TextFont { font_size: FontSize::Px(15.0), ..default() }, TextColor(hex(INK))));
}

/// Startup: create the reusable canvas image. The screen itself is spawned
/// only while it is open.
pub fn setup_tech_tree(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let image = images.add(Canvas::new(4, 4, PARCHMENT).image());
    commands.insert_resource(TechTreeCanvas { image });
}

pub fn tech_tree_root_bundle() -> impl Bundle {
    (
        crate::ModeRoot(crate::AppMode::Playing),
        TechTreeRoot,
        GlobalZIndex(25),
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            right: px(crate::FAVORITES_WIDTH),
            top: px(crate::framing::CONTENT_TOP),
            bottom: px(crate::frame::BOTTOM_BAR_HEIGHT),
            flex_direction: FlexDirection::Column,
            padding: UiRect::axes(px(16), px(10)),
            row_gap: px(8),
            border: UiRect::right(px(2)),
            ..default()
        },
        BackgroundColor(hex(PARCHMENT)),
        BorderColor::all(hex(INK)),
    )
}

fn legend_item(p: &mut ChildSpawnerCommands, status: TechStatus) {
    let (bg, fg) = status_colors(status);
    p.spawn(Node { align_items: AlignItems::Center, column_gap: px(5), ..default() }).with_children(|l| {
        l.spawn((
            Node { padding: UiRect::axes(px(6), px(1)), border: UiRect::all(px(1)), ..default() },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(bg)),
        ))
        .with_child(label(status.label(), 11.0, fg));
    });
}

fn spawn_card(p: &mut ChildSpawnerCommands, rect: &CardRect, t: &TechSnapshot, selected: bool) {
    let (bg, fg) = status_colors(t.status);
    p.spawn((
        Button,
        UiAction::SelectTech(t.id),
        TechCard(t.id),
        Node {
            position_type: PositionType::Absolute,
            left: px(rect.x),
            top: px(rect.y),
            width: px(rect.w),
            height: px(rect.h),
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            row_gap: px(4),
            padding: UiRect::axes(px(6), px(4)),
            border: UiRect::all(px(if selected { 3 } else { 2 })),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(hex(if selected { HIGHLIGHT } else { INK })),
        BackgroundColor(hex(card_fill(t.status))),
    ))
    .with_children(|c| {
        // Wrap long names onto two lines inside the card instead of clipping them.
        c.spawn((
            label(pretty_name(&t.name), 15.0, if t.status == TechStatus::Locked { MUTED } else { INK }),
            TechCardText::Name(t.id),
            TextLayout::justify(Justify::Center),
            Node { width: percent(100), ..default() },
        ));
        c.spawn((
            TechBadge(t.id),
            Node { padding: UiRect::axes(px(6), px(1)), border: UiRect::all(px(1)), ..default() },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(bg)),
        ))
        .with_child((label(t.status.label(), 11.0, fg), TechCardText::Badge(t.id)));
        c.spawn((label(card_info(t), 11.0, MUTED), TechCardText::Info(t.id), TextLayout::no_wrap()));
    });
}

/// Spawns the chart content: canvas image, industry headers, tier labels, cards.
pub fn build_chart(p: &mut ChildSpawnerCommands, layout: &TechLayout, techs: &[TechSnapshot], image: Handle<Image>, selected: Option<usize>) {
    p.spawn((
        TechTreeImage,
        ImageNode::new(image),
        bevy::picking::Pickable::IGNORE,
        Node { position_type: PositionType::Absolute, left: px(0), top: px(0), width: px(layout.width), height: px(layout.height), ..default() },
    ));
    for band in &layout.bands {
        p.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(band.x0),
                top: px(8),
                width: px(band.x1 - band.x0),
                height: px(HEADER_H - 20.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            bevy::picking::Pickable::IGNORE,
        ))
        .with_child((label(pretty_industry(&band.name), 17.0, INK), TextLayout::no_wrap()));
    }
    p.spawn((
        Node { position_type: PositionType::Absolute, left: px(6), top: px(8), width: px(LEFT_MARGIN - 12.0), height: px(HEADER_H - 20.0), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() },
        bevy::picking::Pickable::IGNORE,
    ))
    .with_child(label("Industry", 12.0, MUTED));
    for (tier, cy) in layout.tier_centers.iter().enumerate() {
        p.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(4),
                top: px(cy - 12.0),
                width: px(LEFT_MARGIN - 12.0),
                height: px(24),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            bevy::picking::Pickable::IGNORE,
        ))
        .with_child(label(format!("Tier {tier}"), 14.0, INK));
    }
    for rect in &layout.cards {
        if let Some(t) = techs.iter().find(|t| t.id == rect.tech) {
            spawn_card(p, rect, t, selected == Some(t.id));
        }
    }
}

fn section_title(p: &mut ChildSpawnerCommands, title: &str, section: InspectorSection) {
    p.spawn((
        Node { margin: UiRect::top(px(6)), padding: UiRect::bottom(px(2)), border: UiRect::bottom(px(1)), width: percent(100), ..default() },
        BorderColor::all(hex(RULE_INK)),
    ))
    .with_child((label(title, 13.0, MUTED), InspectorText::Section(section)));
}

fn build_inspector(p: &mut ChildSpawnerCommands) {
    p.spawn((
        TechInspector,
        ScrollPosition::default(),
        Node {
            width: px(312),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            row_gap: px(4),
            padding: UiRect::all(px(12)),
            border: UiRect::all(px(2)),
            min_height: px(0),
            overflow: Overflow::scroll_y(),
            ..default()
        },
        BackgroundColor(hex(CREAM)),
        BorderColor::all(hex(INK)),
    ))
    .with_children(|outer| {
        // Keep the contents at their natural height so the panel can scroll.
        outer.spawn(Node { width: percent(100), flex_direction: FlexDirection::Column, row_gap: px(4), flex_shrink: 0.0, ..default() })
            .with_children(|d| {
        d.spawn((label("Tech details", 20.0, INK), InspectorText::Title));
        d.spawn((
            Node { align_self: AlignSelf::FlexStart, padding: UiRect::axes(px(6), px(1)), border: UiRect::all(px(1)), display: Display::None, ..default() },
            BorderColor::all(hex(INK)),
            BackgroundColor(hex(PAPER_SHADE)),
            InspectorStatusBadge,
        ))
        .with_child((label("", 12.0, INK), InspectorText::Status));
        d.spawn((label("Click a tech card to trace its prerequisites and unlocks.", 13.0, MUTED), InspectorText::Meta));
        d.spawn((label("", 13.0, INK), InspectorText::Description));
        d.spawn((
            TechInspectorKnowledge,
            Node { width: percent(100), flex_direction: FlexDirection::Column, row_gap: px(3), display: Display::None, margin: UiRect::top(px(6)), ..default() },
        ))
        .with_children(|k| {
            k.spawn((Node { padding: UiRect::bottom(px(2)), border: UiRect::bottom(px(1)), width: percent(100), ..default() }, BorderColor::all(hex(RULE_INK))))
                .with_child(label("Most research", 13.0, MUTED));
            k.spawn((label("", 12.0, INK), TechKnowledgeText::Research));
            k.spawn((Node { margin: UiRect::top(px(6)), padding: UiRect::bottom(px(2)), border: UiRect::bottom(px(1)), width: percent(100), ..default() }, BorderColor::all(hex(RULE_INK))))
                .with_child(label("Held by", 13.0, MUTED));
            k.spawn((label("", 12.0, INK), TechKnowledgeText::Holders));
        });
        for (title, section, empty) in [
            ("Prerequisites", InspectorSection::Prerequisites, "None: a root tech"),
            ("Unlocks", InspectorSection::Unlocks, "No further techs"),
            ("Unlocked processes", InspectorSection::Processes, "No processes"),
            ("Unlocked goods", InspectorSection::Goods, "No goods"),
            ("Effects", InspectorSection::Effects, "No desire changes"),
        ] {
            section_title(d, title, section);
            d.spawn((InspectorChips(section), Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6), width: percent(100), ..default() }));
            d.spawn((label(empty, 12.0, MUTED), InspectorText::Empty(section)));
        }
            });
    });
}

fn small_cat_button(p: &mut ChildSpawnerCommands, text: &str, action: UiAction, bg: u32, fg: u32) {
    p.spawn((
        Button,
        action,
        Node {
            height: px(24),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(6)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(bg)),
    ))
    .with_child((Text::new(text.to_string()), TextLayout::no_wrap(), TextFont { font_size: FontSize::Px(12.0), ..default() }, TextColor(hex(fg)), bevy::picking::Pickable::IGNORE));
}

fn build_categories_bar(p: &mut ChildSpawnerCommands, order: &[String], hidden: &BTreeSet<String>) {
    p.spawn(label("Categories:", 12.0, MUTED));
    for (idx, name) in order.iter().enumerate() {
        let is_hidden = hidden.contains(name);
        p.spawn((
            Node {
                align_items: AlignItems::Center,
                column_gap: px(2),
                padding: UiRect::axes(px(3), px(2)),
                border: UiRect::all(px(1)),
                ..default()
            },
            BorderColor::all(hex(if is_hidden { FAINT_INK } else { RULE_INK })),
            BackgroundColor(hex(if is_hidden { PAPER_SHADE } else { CREAM })),
        ))
        .with_children(|g| {
            small_cat_button(g, "<", UiAction::TechCategoryMove(idx, -1), CREAM, INK);
            let title = if is_hidden {
                format!("{} (off)", pretty_industry(name))
            } else {
                pretty_industry(name)
            };
            small_cat_button(
                g,
                &title,
                UiAction::TechCategoryToggle(idx),
                if is_hidden { PAPER_SHADE } else { BAND_WASHES[idx % BAND_WASHES.len()] },
                if is_hidden { MUTED } else { INK },
            );
            small_cat_button(g, ">", UiAction::TechCategoryMove(idx, 1), CREAM, INK);
        });
    }
    if !hidden.is_empty() {
        small_cat_button(p, "Show All", UiAction::TechCategoriesShowAll, CREAM, INK);
    }
    p.spawn(Node { flex_grow: 1.0, ..default() });
    p.spawn(label("Drag to pan  |  Wheel: zoom  |  Shift+Wheel: scroll  |  Alt+Wheel: scroll sideways", 11.0, MUTED));
}

/// Spawns the whole Tech Tree screen.
pub fn spawn_tech_tree_screen(
    commands: &mut Commands,
    layout: &TechLayout,
    techs: &[TechSnapshot],
    image: Handle<Image>,
    selected: Option<usize>,
    pan: Vec2,
    zoom: f32,
    order: &[String],
    hidden: &BTreeSet<String>,
) {
    commands.spawn(tech_tree_root_bundle()).with_children(|root| {
        // Header.
        root.spawn((
            Node { width: percent(100), align_items: AlignItems::Center, column_gap: px(6), padding: UiRect::bottom(px(6)), border: UiRect::bottom(px(2)), ..default() },
            BorderColor::all(hex(INK)),
        ))
        .with_children(|h| {
            button(h, "< Back", UiAction::CloseTechTree, 76.0);
            h.spawn((
                label("Tech Tree", 26.0, INK),
                // The full tree's summary is long; keep the title on one line.
                TextLayout::no_wrap(),
            ));
            h.spawn((label("", 13.0, MUTED), TechTreeSummary, Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0), ..default() }));
            h.spawn(Node { align_items: AlignItems::Center, column_gap: px(4), flex_shrink: 0.0, ..default() })
                .with_children(|z| {
                    for (text, factor) in [("-", 0.8), ("+", 1.25)] {
                        if factor > 1.0 {
                            z.spawn((
                                Node { width: px(52), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() },
                                children![(Text::new(format!("{:.0}%", zoom * 100.0)), TextLayout::no_wrap(), TextFont { font_size: FontSize::Px(14.0), ..default() }, TextColor(hex(INK)), TechTreeZoomLabel)],
                            ));
                        }
                        let mut b = z.spawn((
                            Button,
                            UiAction::TechZoom(factor > 1.0),
                            Node {
                                width: px(32),
                                height: px(34),
                                border: UiRect::all(px(2)),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                flex_shrink: 0.0,
                                ..default()
                            },
                            BorderColor::all(hex(INK)),
                            BackgroundColor(hex(CREAM)),
                        ));
                        b.with_child((Text::new(text), TextLayout::no_wrap(), TextFont { font_size: FontSize::Px(20.0), ..default() }, TextColor(hex(INK)), bevy::picking::Pickable::IGNORE));
                    }
                });
            button(h, "Reset View", UiAction::TechResetView, 98.0);
            legend_item(h, TechStatus::Discovered);
            legend_item(h, TechStatus::Available);
            legend_item(h, TechStatus::Locked);
        });
        // Category reorder + hide/show bar.
        root.spawn((
            TechTreeCategoriesBar,
            Node {
                width: percent(100),
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center,
                column_gap: px(6),
                row_gap: px(4),
                padding: UiRect::axes(px(4), px(4)),
                border: UiRect::bottom(px(1)),
                ..default()
            },
            BorderColor::all(hex(RULE_INK)),
            BackgroundColor(hex(CREAM)),
        ))
        .with_children(|bar| build_categories_bar(bar, order, hidden));
        root.spawn(Node { width: percent(100), flex_grow: 1.0, min_height: px(0), column_gap: px(10), ..default() }).with_children(|body| {
            body.spawn((
                TechTreeScroll,
                ScrollPosition::default(),
                Node {
                    flex_grow: 1.0,
                    min_width: px(0),
                    height: percent(100),
                    overflow: Overflow::clip(),
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BorderColor::all(hex(RULE_INK)),
                BackgroundColor(hex(PARCHMENT)),
            ))
            .with_children(|s| {
                s.spawn((
                    TechTreeContent,
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(pan.x),
                        top: px(pan.y),
                        width: px(layout.width),
                        height: px(layout.height),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    UiTransform { scale: Vec2::splat(zoom), ..default() },
                ))
                .with_children(|c| build_chart(c, layout, techs, image, selected));
            });
            build_inspector(body);
        });
    });
}

// ---------- refresh ----------

/// # Tech Tree Memory
///
/// What the Tech Tree screen currently shows, and its last scroll
/// position, kept in a resource so it survives the screen unloading.
#[derive(Resource, Default)]
pub struct TechTreeMemory {
    spawned: bool,
    /// Tech ids and tiers the chart was laid out for.
    structure: Vec<(usize, usize)>,
    /// Visible industries in order, as last laid out.
    visible_industries: Vec<String>,
    /// Full category order + hidden set last rendered in the category bar.
    categories_bar_sig: (Vec<String>, BTreeSet<String>),
    layout: TechLayout,
    /// Per-tech status signature last drawn.
    statuses: Vec<(usize, TechStatus, String)>,
    selected: Option<usize>,
    inspector_for: Option<(Option<usize>, Vec<(usize, TechStatus)>)>,
    /// Position at the bottom (lowest tiers) once layout is measured.
    bottom_pending: bool,
    was_open: bool,
}

fn structure_of(techs: &[TechSnapshot]) -> Vec<(usize, usize)> {
    techs.iter().map(|t| (t.id, t.tier)).collect()
}

fn statuses_of(techs: &[TechSnapshot]) -> Vec<(usize, TechStatus, String)> {
    techs.iter().map(|t| (t.id, t.status, card_info(t))).collect()
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct TechTreeUi<'w, 's> {
    snapshot: Res<'w, SimSnapshot>,
    state: ResMut<'w, TechTreeState>,
    mode: Res<'w, State<crate::AppMode>>,
    canvas: Option<Res<'w, TechTreeCanvas>>,
    images: ResMut<'w, Assets<Image>>,
    roots: Query<'w, 's, Entity, With<TechTreeRoot>>,
    contents: Query<'w, 's, (Entity, &'static mut Node, &'static mut UiTransform), (With<TechTreeContent>, Without<TechCard>, Without<InspectorText>, Without<InspectorStatusBadge>)>,
    cat_bars: Query<'w, 's, Entity, With<TechTreeCategoriesBar>>,
    scrolls: Query<'w, 's, &'static ComputedNode, With<TechTreeScroll>>,
    cards: Query<'w, 's, (&'static TechCard, &'static mut BackgroundColor, &'static mut BorderColor, &'static mut Node), (Without<InspectorStatusBadge>, Without<InspectorText>)>,
    badges: Query<'w, 's, (&'static TechBadge, &'static mut BackgroundColor), (Without<TechCard>, Without<InspectorStatusBadge>)>,
    card_texts: Query<'w, 's, (&'static TechCardText, &'static mut Text, &'static mut TextColor), (Without<InspectorText>, Without<TechTreeSummary>)>,
    inspector_texts: Query<'w, 's, (&'static InspectorText, &'static mut Text, &'static mut TextColor, &'static mut Node), Without<InspectorStatusBadge>>,
    status_badge: Query<'w, 's, (&'static mut BackgroundColor, &'static mut Node), With<InspectorStatusBadge>>,
    chips: Query<'w, 's, (Entity, &'static InspectorChips)>,
    summaries: Query<'w, 's, &'static mut Text, (With<TechTreeSummary>, Without<TechCardText>, Without<InspectorText>)>,
    zoom_labels: Query<'w, 's, &'static mut Text, (With<TechTreeZoomLabel>, Without<TechTreeSummary>, Without<TechCardText>, Without<InspectorText>)>,
}

fn set_text(t: &mut Text, s: &str) {
    if t.0 != s {
        t.0 = s.to_string();
    }
}

fn chip(p: &mut ChildSpawnerCommands, t: &TechSnapshot) {
    let (bg, _) = status_colors(t.status);
    p.spawn((
        Button,
        UiAction::SelectTech(t.id),
        TechLink(t.id),
        Node { align_items: AlignItems::Center, column_gap: px(5), padding: UiRect::axes(px(7), px(3)), border: UiRect::all(px(1)), ..default() },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(CREAM)),
    ))
    .with_children(|c| {
        c.spawn((Node { width: px(9), height: px(9), border: UiRect::all(px(1)), ..default() }, BorderColor::all(hex(INK)), BackgroundColor(hex(bg)), bevy::picking::Pickable::IGNORE));
        c.spawn((Text::new(pretty_name(&t.name)), TextFont { font_size: FontSize::Px(13.0), ..default() }, TextColor(hex(INK)), bevy::picking::Pickable::IGNORE));
    });
}

fn plain_chip(p: &mut ChildSpawnerCommands, text: &str) {
    p.spawn((
        Node { padding: UiRect::axes(px(7), px(3)), border: UiRect::all(px(1)), ..default() },
        BorderColor::all(hex(RULE_INK)),
        BackgroundColor(hex(PAPER_SHADE)),
        bevy::picking::Pickable::IGNORE,
    ))
    .with_child(label(text.replace('_', " "), 13.0, INK));
}

/// # Refresh Tech Tree
///
/// Spawns the Tech Tree screen while it is open and despawns its UI
/// subtree when it closes, keeping the canvas image handle. While open,
/// the chart is laid out only when the set of techs changes; new days
/// update card badges, info lines, and curves in place, and the scroll
/// position is left alone.
#[allow(clippy::too_many_arguments)]
pub fn refresh_tech_tree(mut commands: Commands, mut ui: TechTreeUi, mut mem: ResMut<TechTreeMemory>) {
    let Some(canvas) = ui.canvas.as_ref().map(|c| c.image.clone()) else { return };
    let playing = *ui.mode.get() == crate::AppMode::Playing;
    if !playing && ui.state.open {
        ui.state.open = false;
    }
    let open = ui.state.open && playing;
    if !open {
        for root in ui.roots.iter() {
            commands.entity(root).despawn();
        }
        mem.spawned = false;
        mem.was_open = false;
        if ui.state.center_pending.is_some() {
            ui.state.center_pending = None;
        }
        return;
    }
    let techs = &ui.snapshot.techs;
    ui.state.sync_categories(techs);
    let visible_industries = ui.state.visible_industries(techs);
    let selected = ui.state.selected.filter(|s| techs.iter().any(|t| t.id == *s));
    let opening = !mem.was_open;
    mem.was_open = true;

    let structure = structure_of(techs);
    let statuses = statuses_of(techs);
    let bar_sig = (ui.state.category_order.clone(), ui.state.hidden_categories.clone());

    if ui.roots.is_empty() {
        let layout = compute_layout_with(techs, &visible_industries);
        let chart = draw_chart(&layout, techs, selected);
        if let Some(mut img) = ui.images.get_mut(&canvas) {
            *img = chart.image();
        }
        spawn_tech_tree_screen(
            &mut commands,
            &layout,
            techs,
            canvas.clone(),
            selected,
            ui.state.pan,
            ui.state.zoom,
            &ui.state.category_order,
            &ui.state.hidden_categories,
        );
        mem.spawned = true;
        mem.structure = structure;
        mem.visible_industries = visible_industries;
        mem.categories_bar_sig = bar_sig;
        mem.layout = layout;
        mem.statuses = statuses;
        mem.selected = selected;
        mem.inspector_for = None;
        mem.bottom_pending = opening || ui.state.reset_pending;
        ui.state.reset_pending = false;
        return;
    }

    if bar_sig != mem.categories_bar_sig {
        mem.categories_bar_sig = bar_sig;
        for bar in ui.cat_bars.iter() {
            commands.entity(bar).despawn_related::<Children>();
            let order = ui.state.category_order.clone();
            let hidden = ui.state.hidden_categories.clone();
            commands.entity(bar).with_children(|p| build_categories_bar(p, &order, &hidden));
        }
    }

    let mut redraw = false;
    if structure != mem.structure || visible_industries != mem.visible_industries {
        // Tech set or visible industry order changed: lay out again.
        let layout = compute_layout_with(techs, &visible_industries);
        let pan = ui.state.pan;
        let zoom = ui.state.zoom;
        for (content, _, _) in ui.contents.iter() {
            commands.entity(content).despawn_related::<Children>();
            commands.entity(content).insert((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(pan.x),
                    top: px(pan.y),
                    width: px(layout.width),
                    height: px(layout.height),
                    flex_shrink: 0.0,
                    ..default()
                },
                UiTransform { scale: Vec2::splat(zoom), ..default() },
            ));
            let image = canvas.clone();
            let sel = selected;
            commands.entity(content).with_children(|c| build_chart(c, &layout, techs, image, sel));
        }
        mem.layout = layout;
        mem.structure = structure;
        mem.visible_industries = visible_industries;
        mem.bottom_pending = true;
        redraw = true;
    } else if statuses != mem.statuses || selected != mem.selected {
        // Update cards in place.
        for (card, mut bg, mut border, mut node) in ui.cards.iter_mut() {
            if let Some(t) = techs.iter().find(|t| t.id == card.0) {
                let want_bg = hex(card_fill(t.status));
                if bg.0 != want_bg {
                    bg.0 = want_bg;
                }
                let sel = selected == Some(t.id);
                let want_border = BorderColor::all(hex(if sel { HIGHLIGHT } else { INK }));
                if *border != want_border {
                    *border = want_border;
                }
                let want_w = px(if sel { 3 } else { 2 });
                if node.border != UiRect::all(want_w) {
                    node.border = UiRect::all(want_w);
                }
            }
        }
        for (badge, mut bg) in ui.badges.iter_mut() {
            if let Some(t) = techs.iter().find(|t| t.id == badge.0) {
                let want = hex(status_colors(t.status).0);
                if bg.0 != want {
                    bg.0 = want;
                }
            }
        }
        for (kind, mut text, mut color) in ui.card_texts.iter_mut() {
            let id = match *kind {
                TechCardText::Name(id) | TechCardText::Badge(id) | TechCardText::Info(id) => id,
            };
            let Some(t) = techs.iter().find(|t| t.id == id) else { continue };
            match *kind {
                TechCardText::Name(_) => {
                    let want = hex(if t.status == TechStatus::Locked { MUTED } else { INK });
                    if color.0 != want {
                        color.0 = want;
                    }
                }
                TechCardText::Badge(_) => {
                    set_text(&mut text, t.status.label());
                    let want = hex(status_colors(t.status).1);
                    if color.0 != want {
                        color.0 = want;
                    }
                }
                TechCardText::Info(_) => set_text(&mut text, &card_info(t)),
            }
        }
        redraw = true;
    }
    if redraw {
        let chart = draw_chart(&mem.layout, techs, selected);
        if let Some(mut img) = ui.images.get_mut(&canvas) {
            *img = chart.image();
        }
        mem.statuses = statuses;
        mem.selected = selected;
    }

    if ui.state.reset_pending {
        mem.bottom_pending = true;
        ui.state.reset_pending = false;
    }

    // Start at the bottom (and centered horizontally if smaller than viewport) once measured.
    if mem.bottom_pending {
        for computed in ui.scrolls.iter() {
            let view_w = computed.size.x * computed.inverse_scale_factor;
            let view_h = computed.size.y * computed.inverse_scale_factor;
            if view_h > 1.0 {
                // Pan places the unscaled top-left; the chart is scaled about
                // its center, so offset by the half size the scale removes.
                let chart = Vec2::new(mem.layout.width, mem.layout.height);
                ui.state.pan = default_chart_pan(chart, ui.state.zoom, Vec2::new(view_w, view_h));
                mem.bottom_pending = false;
            }
        }
    }

    if let Some(id) = ui.state.center_pending {
        if let Some(card) = mem.layout.card(id).copied() {
            for computed in ui.scrolls.iter() {
                let view = computed.size * computed.inverse_scale_factor;
                if view.x > 1.0 && view.y > 1.0 {
                    let chart = Vec2::new(mem.layout.width, mem.layout.height);
                    ui.state.pan = pan_to_center(&card, ui.state.zoom, chart, view);
                    mem.bottom_pending = false;
                    ui.state.center_pending = None;
                }
            }
        } else {
            ui.state.center_pending = None;
        }
    }

    for computed in ui.scrolls.iter() {
        let view = Vec2::new(computed.size.x, computed.size.y) * computed.inverse_scale_factor;
        if view.x > 1.0 && view.y > 1.0 {
            let chart = Vec2::new(mem.layout.width, mem.layout.height);
            ui.state.pan = clamp_chart_pan(ui.state.pan, ui.state.zoom, chart, view);
        }
    }

    for (_, mut node, mut tf) in ui.contents.iter_mut() {
        node.left = px(ui.state.pan.x);
        node.top = px(ui.state.pan.y);
        tf.scale = Vec2::splat(ui.state.zoom);
    }

    // Summary.
    let count = |s: TechStatus| techs.iter().filter(|t| t.status == s).count();
    let summary = format!(
        "{} techs  ·  {} tiers  ·  {} industries  ·  {} discovered, {} available, {} locked",
        techs.len(),
        if techs.is_empty() { 0 } else { mem.layout.max_tier + 1 },
        mem.layout.bands.len(),
        count(TechStatus::Discovered),
        count(TechStatus::Available),
        count(TechStatus::Locked)
    );
    for mut t in ui.summaries.iter_mut() {
        set_text(&mut t, &summary);
    }
    let zoom_label = format!("{:.0}%", ui.state.zoom * 100.0);
    for mut t in ui.zoom_labels.iter_mut() {
        set_text(&mut t, &zoom_label);
    }

    // Inspector, rebuilt only when the selection or statuses change.
    let key = (selected, techs.iter().map(|t| (t.id, t.status)).collect::<Vec<_>>());
    if mem.inspector_for.as_ref() != Some(&key) {
        mem.inspector_for = Some(key);
        let sel = selected.and_then(|s| techs.iter().find(|t| t.id == s));
        for (kind, mut text, mut color, mut node) in ui.inspector_texts.iter_mut() {
            match (*kind, sel) {
                (InspectorText::Title, Some(t)) => set_text(&mut text, &pretty_name(&t.name)),
                (InspectorText::Title, None) => set_text(&mut text, "Tech details"),
                (InspectorText::Status, Some(t)) => {
                    set_text(&mut text, t.status.label());
                    color.0 = hex(status_colors(t.status).1);
                    node.display = Display::Flex;
                }
                (InspectorText::Status, None) => node.display = Display::None,
                (InspectorText::Meta, Some(t)) => {
                    let mut lines = vec![
                        format!("Tier {}  ·  Industry: {}", t.tier, pretty_industry(t.industry())),
                    ];
                    if t.categories.len() > 1 {
                        let all: Vec<String> = t.categories.iter().map(|c| pretty_industry(c)).collect();
                        lines.push(format!("Categories: {}", all.join(", ")));
                    }
                    if t.start {
                        lines.push("Known from the start".into());
                    } else {
                        lines.push(format!("Cost: {} experience", fmt_num(t.cost)));
                    }
                    let mut held = Vec::new();
                    if t.market_known {
                        held.push("market".to_string());
                    }
                    if t.firms_knowing > 0 {
                        held.push(format!("{} firm{}", t.firms_knowing, if t.firms_knowing == 1 { "" } else { "s" }));
                    }
                    if !held.is_empty() {
                        let day = t.unlocked_day.map(|d| format!(" (first on day {d})")).unwrap_or_default();
                        lines.push(format!("Known by: {}{day}", held.join(", ")));
                    } else if !t.start {
                        let progress = t.market_experience.max(t.best_firm_experience);
                        lines.push(format!("Progress: {} / {}", fmt_num(progress), fmt_num(t.cost)));
                        if t.spread > 0.0 {
                            lines.push(format!("Spreading to the market: {:.0}%", (t.spread * 100.0).min(100.0)));
                        }
                    }
                    set_text(&mut text, &lines.join("\n"));
                }
                (InspectorText::Meta, None) => set_text(&mut text, "Click a tech card to trace its prerequisites and unlocks."),
                (InspectorText::Description, Some(t)) => set_text(&mut text, &t.description),
                (InspectorText::Description, None) => set_text(&mut text, ""),
                (InspectorText::Empty(section), sel) => {
                    let empty = match sel {
                        None => true,
                        Some(t) => match section {
                            InspectorSection::Prerequisites => t.parents.is_empty(),
                            InspectorSection::Unlocks => t.children.is_empty(),
                            InspectorSection::Processes => t.processes.is_empty(),
                            InspectorSection::Goods => t.goods.is_empty(),
                            InspectorSection::Effects => t.effects.is_empty(),
                        },
                    };
                    node.display = if empty && sel.is_some() { Display::Flex } else { Display::None };
                }
                (InspectorText::Section(_), _) => {}
            }
        }
        // Status badge colors.
        for (mut bg, mut node) in ui.status_badge.iter_mut() {
            if let Some(t) = sel {
                let (b, _) = status_colors(t.status);
                bg.0 = hex(b);
                node.display = Display::Flex;
            } else {
                node.display = Display::None;
            }
        }
        for (host, chips) in ui.chips.iter() {
            commands.entity(host).despawn_related::<Children>();
            let Some(t) = sel else { continue };
            let section = chips.0;
            commands.entity(host).with_children(|p| match section {
                InspectorSection::Prerequisites => {
                    for id in &t.parents {
                        if let Some(o) = techs.iter().find(|o| o.id == *id) {
                            chip(p, o);
                        }
                    }
                }
                InspectorSection::Unlocks => {
                    for id in &t.children {
                        if let Some(o) = techs.iter().find(|o| o.id == *id) {
                            chip(p, o);
                        }
                    }
                }
                InspectorSection::Processes => {
                    for n in &t.processes {
                        plain_chip(p, n);
                    }
                }
                InspectorSection::Goods => {
                    for n in &t.goods {
                        plain_chip(p, n);
                    }
                }
                InspectorSection::Effects => {
                    for n in &t.effects {
                        p.spawn(label(format!("• {n}"), 12.0, INK));
                    }
                }
            });
        }
    }
}

/// # Zoom Tech Tree
///
/// Multiplies the Tech Tree zoom by [factor], clamps it to [MIN_ZOOM]..=2,
/// and keeps the chart point under the viewport center fixed. [view] and
/// [chart] measure the viewport and chart for the anchor.
fn apply_zoom(
    state: &mut TechTreeState,
    factor: f32,
    scrolls: &Query<(&ComputedNode, &UiGlobalTransform), With<TechTreeScroll>>,
    contents: &Query<&ComputedNode, With<TechTreeContent>>,
) {
    let old_zoom = state.zoom;
    let new_zoom = (old_zoom * factor).clamp(MIN_ZOOM, 2.0);
    if new_zoom == old_zoom {
        return;
    }
    if let (Some(view), Some(chart)) = (scrolls.iter().next(), contents.iter().next()) {
        let scale = view.0.inverse_scale_factor;
        state.pan = pan_after_zoom(state.pan, old_zoom, new_zoom, chart.size * chart.inverse_scale_factor, view.0.size * scale);
    }
    state.zoom = new_zoom;
}

/// # Zoom Buttons
///
/// Handles the header's zoom out and zoom in buttons while the Tech Tree
/// is open. [activate] identifies the clicked button through its parents.
pub fn on_zoom_button(
    activate: On<bevy::picking::events::PointerClick>,
    actions: Query<&UiAction>,
    parents: Query<&ChildOf>,
    mut state: ResMut<TechTreeState>,
    scrolls: Query<(&ComputedNode, &UiGlobalTransform), With<TechTreeScroll>>,
    contents: Query<&ComputedNode, With<TechTreeContent>>,
) {
    if activate.original_event_target() != activate.entity || activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    let mut entity = activate.entity;
    while actions.get(entity).is_err() {
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    }
    if let Ok(UiAction::TechZoom(zoom_in)) = actions.get(entity) {
        if state.open {
            apply_zoom(&mut state, if *zoom_in { 1.25 } else { 0.8 }, &scrolls, &contents);
        }
    }
}

/// # Scroll Tech Tree
///
/// Pans and zooms the Tech Tree chart with mouse drag and mouse wheel.
///
/// Dragging inside the chart viewport with left, middle, or right mouse
/// button pans freely; mouse wheel over the chart zooms 0.1x..2.0x.
/// Shift+wheel scrolls vertically and Alt+wheel scrolls horizontally.
#[allow(clippy::too_many_arguments)]
pub fn scroll_tech_tree(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut state: ResMut<TechTreeState>,
    scrolls: Query<(&ComputedNode, &UiGlobalTransform), With<TechTreeScroll>>,
    contents: Query<&ComputedNode, With<TechTreeContent>>,
    mut drag_last: Local<Option<Vec2>>,
) {
    if !state.open {
        *drag_last = None;
        for _ in wheel.read() {}
        return;
    }

    let cursor = windows.single().ok().and_then(|w| w.cursor_position());
    let in_viewport = cursor.is_some_and(|c| {
        scrolls.iter().any(|(computed, tf)| {
            let half = computed.size * computed.inverse_scale_factor * 0.5;
            let center = tf.translation * computed.inverse_scale_factor;
            (c.x - center.x).abs() <= half.x && (c.y - center.y).abs() <= half.y
        })
    });

    // Mouse-drag panning.
    let dragging = buttons.pressed(MouseButton::Left)
        || buttons.pressed(MouseButton::Middle)
        || buttons.pressed(MouseButton::Right);
    if dragging {
        if let Some(c) = cursor {
            if let Some(prev) = *drag_last {
                let delta = c - prev;
                if delta.length_squared() > 0.0 {
                    state.pan += delta;
                }
                *drag_last = Some(c);
            } else if in_viewport {
                *drag_last = Some(c);
            }
        }
    } else {
        *drag_last = None;
    }

    // The wheel zooms over the chart; Shift and Alt scroll instead.
    let (mut dx, mut dy) = (0.0, 0.0);
    for w in wheel.read() {
        let scale = match w.unit {
            bevy::input::mouse::MouseScrollUnit::Line => 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => 1.0,
        };
        dx += w.x * scale;
        dy += w.y * scale;
    }
    if !in_viewport || (dx == 0.0 && dy == 0.0) {
        return;
    }
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight)
        || keys.pressed(KeyCode::SuperLeft) || keys.pressed(KeyCode::SuperRight);
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    if !ctrl && (shift || alt) {
        if alt && dx == 0.0 {
            dx = dy;
            dy = 0.0;
        }
        state.pan.x += dx;
        state.pan.y += dy;
        return;
    }
    // Horizontal trackpad or tilt-wheel movement scrolls sideways.
    state.pan.x += dx;
    if dy != 0.0 {
        let factor = 1.15_f32.powf(dy / 28.0);
        apply_zoom(&mut state, factor, &scrolls, &contents);
    }
}

/// # Pan To Center
///
/// Pan that puts [card] at the center of the viewport at [zoom], clamped
/// to the chart's edges as every other pan is.
pub fn pan_to_center(card: &CardRect, zoom: f32, chart: Vec2, view: Vec2) -> Vec2 {
    let center = chart * 0.5;
    let point = Vec2::new(card.x + card.w * 0.5, card.y + card.h * 0.5);
    clamp_chart_pan(view * 0.5 - center - (point - center) * zoom, zoom, chart, view)
}

/// # Follow Tech Link
///
/// Selects the tech of a clicked prerequisite or unlock link in the
/// details panel and requests that the chart center on it. Shows the
/// tech's industry again if that industry was hidden.
pub fn follow_tech_link(state: &mut TechTreeState, techs: &[TechSnapshot], id: usize) {
    let Some(t) = techs.iter().find(|t| t.id == id) else { return };
    state.selected = Some(id);
    state.hidden_categories.remove(&industry_of(t));
    state.center_pending = Some(id);
}

/// # Tech Link Click
///
/// Handles clicks on prerequisite and unlock links inside Tech details.
/// Clicking a card on the chart only selects that card.
pub fn on_tech_link(
    activate: On<bevy::picking::events::PointerClick>,
    links: Query<&TechLink>,
    parents: Query<&ChildOf>,
    mut state: ResMut<TechTreeState>,
    snapshot: Res<SimSnapshot>,
) {
    if !state.open || activate.original_event_target() != activate.entity || activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    let mut entity = activate.entity;
    loop {
        if let Ok(link) = links.get(entity) {
            follow_tech_link(&mut state, &snapshot.techs, link.0);
            return;
        }
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    }
}

/// # Knowledge Lines
///
/// The research and holder text for [d], in that order.
pub fn knowledge_lines(d: &crate::sim_bridge::TechDetailsSnapshot) -> (String, String) {
    let research = if d.start {
        "Known from the start".to_string()
    } else if d.leaders.is_empty() {
        "No experience gathered".to_string()
    } else {
        let progress = if d.cost > 0.0 { (d.experience / d.cost * 100.0).clamp(0.0, 100.0) } else { 100.0 };
        let amount = format!("{} / {} ({:.0}%)", fmt_num(d.experience), fmt_num(d.cost), progress);
        d.leaders.iter().map(|name| format!("{name}\n{amount}")).collect::<Vec<_>>().join("\n")
    };
    let holders = if d.everyone {
        "Everyone".to_string()
    } else if d.holders.is_empty() {
        "Nobody yet".to_string()
    } else {
        let mut s = d.holders.join("\n");
        if let Some(spread) = d.spread {
            s.push_str(&format!("\nSpreading to the market: {:.0}%", (spread * 100.0).clamp(0.0, 100.0)));
        }
        s
    };
    (research, holders)
}

/// # Watch Tech Details
///
/// Tells the simulation thread which tech to capture when the open Tech
/// Tree's selection changes, and to stop when it closes.
pub fn sync_tech_details(
    state: Res<TechTreeState>,
    mode: Res<State<crate::AppMode>>,
    bridge: Option<ResMut<crate::sim_bridge::ThreadedSim>>,
    mut watched: Local<Option<usize>>,
) {
    let Some(mut bridge) = bridge else { return };
    let want = if state.open && *mode.get() == crate::AppMode::Playing { state.selected } else { None };
    if *watched != want {
        *watched = want;
        bridge.send(crate::sim_bridge::SimCommand::WatchTech(want));
    }
}

/// # Refresh Tech Knowledge
///
/// Updates the details panel's research and holders in place, only showing
/// data captured for the currently selected tech. Starts the panel at the
/// top when the selection changes.
#[allow(clippy::type_complexity)]
pub fn refresh_tech_knowledge(
    state: Res<TechTreeState>,
    snapshot: Res<SimSnapshot>,
    mut sections: Query<(Entity, &mut Node, Ref<TechInspectorKnowledge>)>,
    mut texts: Query<(&TechKnowledgeText, &mut Text)>,
    mut inspectors: Query<(Entity, &mut ScrollPosition), With<TechInspector>>,
    mut last: Local<(Option<usize>, Option<Entity>)>,
) {
    if !state.open {
        *last = (None, None);
        return;
    }
    let entity = inspectors.iter().next().map(|(e, _)| e);
    if *last != (state.selected, entity) {
        *last = (state.selected, entity);
        for (_, mut scroll) in inspectors.iter_mut() {
            scroll.0 = Vec2::ZERO;
        }
    }
    for (_, mut node, _) in sections.iter_mut() {
        let want = if state.selected.is_some() { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
    let details = snapshot.tech_details.as_ref().filter(|d| Some(d.tech) == state.selected);
    let (research, holders) = details.map(knowledge_lines).unwrap_or_else(|| ("Loading...".into(), "Loading...".into()));
    for (kind, mut text) in texts.iter_mut() {
        set_text(&mut text, match kind {
            TechKnowledgeText::Research => &research,
            TechKnowledgeText::Holders => &holders,
        });
    }
}

/// # Scroll Tech Details
///
/// Scrolls the Tech details panel when the wheel turns over it. The chart
/// handles its own wheel events for zooming.
pub fn scroll_tech_details(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    state: Res<TechTreeState>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut inspectors: Query<(&ComputedNode, &UiGlobalTransform, &mut ScrollPosition), With<TechInspector>>,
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
    let Some(c) = windows.single().ok().and_then(|w| w.cursor_position()) else { return };
    for (node, tf, mut scroll) in inspectors.iter_mut() {
        let half = node.size * node.inverse_scale_factor * 0.5;
        let center = tf.translation * node.inverse_scale_factor;
        if (c.x - center.x).abs() <= half.x && (c.y - center.y).abs() <= half.y {
            let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor).max(0.0);
            let next = (scroll.0.y - dy).clamp(0.0, max);
            if scroll.0.y != next {
                scroll.0.y = next;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    fn tech(id: usize, tier: usize, industry: &str, parents: &[usize], status: TechStatus) -> TechSnapshot {
        TechSnapshot {
            id,
            name: format!("tech {id}"),
            categories: vec![industry.to_string()],
            tier,
            cost: 100.0,
            parents: parents.to_vec(),
            status,
            ..default()
        }
    }

    /// The default world's tree: the comprehensive tree on main, rooted at root and basic crafts.
    fn default_tree() -> Vec<TechSnapshot> {
        let state = crate::scenario::load_example(0).expect("load firm_tester");
        crate::sim_bridge::capture_techs(&state)
    }

    #[test]
    fn default_world_techs_have_tiers_and_industries() {
        let techs = default_tree();
        assert_eq!(techs.len(), 139, "{techs:#?}");
        let by_id: BTreeMap<usize, &TechSnapshot> = techs.iter().map(|t| (t.id, t)).collect();
        assert_eq!(by_id[&1].tier, 0);
        assert_eq!(by_id[&100].tier, 0);
        assert_eq!(by_id[&1].status, TechStatus::Discovered, "basic crafts is a start tech");
        assert_eq!(by_id[&100].status, TechStatus::Discovered, "root is a start tech");
        // Every tech's tier is one more than its highest parent's tier.
        for t in &techs {
            let want = t.parents.iter().map(|p| by_id[p].tier + 1).max().unwrap_or(0);
            assert_eq!(t.tier, want, "tech {} tier", t.id);
        }
        assert!(techs.iter().any(|t| t.status == TechStatus::Available));
        assert!(techs.iter().any(|t| t.status == TechStatus::Locked));
        assert_eq!(industry_order(&techs).len(), 18);
        assert!(techs.iter().any(|t| !t.processes.is_empty()));
    }

    #[test]
    fn lower_tiers_sit_below_higher_tiers() {
        let techs = default_tree();
        let layout = compute_layout(&techs);
        assert_eq!(layout.max_tier, 8);
        for a in &layout.cards {
            for b in &layout.cards {
                if a.tier < b.tier {
                    assert!(a.y > b.y, "tier {} card should be lower (larger y) than tier {}: {} vs {}", a.tier, b.tier, a.y, b.y);
                }
                if a.tier == b.tier {
                    assert_eq!(a.y, b.y);
                }
            }
        }
        // Tier labels follow the same order.
        for t in 1..layout.tier_centers.len() {
            assert!(layout.tier_centers[t] < layout.tier_centers[t - 1]);
        }
        // Tier rules sit between adjacent rows.
        assert_eq!(layout.rules.len(), 8);
        for rule in &layout.rules {
            let below = layout.card(techs.iter().find(|t| t.tier == rule.lower_tier).unwrap().id).unwrap();
            let above = layout.card(techs.iter().find(|t| t.tier == rule.lower_tier + 1).unwrap().id).unwrap();
            assert!(above.bottom() <= rule.y && rule.y <= below.top(), "rule {} between {} and {}", rule.y, above.bottom(), below.top());
        }
    }

    #[test]
    fn industries_get_separate_vertical_bands_and_cards_never_overlap() {
        let mut techs = default_tree();
        // A wider synthetic tree: 6 industries, 7 tiers, several techs per cell.
        for i in 0..40 {
            let ind = ["farming", "cloth", "pottery"][i % 3];
            techs.push(tech(1000 + i, i % 7, ind, &[], TechStatus::Locked));
        }
        let layout = compute_layout(&techs);
        assert_eq!(layout.bands.len(), 21);
        for w in layout.bands.windows(2) {
            assert!(w[0].x1 <= w[1].x0, "bands must not overlap: {:?} {:?}", w[0], w[1]);
        }
        // The wash palette cycles, so neighbouring bands must differ.
        for w in layout.bands.windows(2) {
            assert_ne!(w[0].wash, w[1].wash, "neighbouring bands {:?} and {:?} share a wash", w[0].name, w[1].name);
        }
        for card in &layout.cards {
            let t = techs.iter().find(|t| t.id == card.tech).unwrap();
            let band = layout.bands.iter().find(|b| b.name == industry_of(t)).unwrap();
            assert!(card.x >= band.x0 && card.x + card.w <= band.x1, "card {} outside its band", card.tech);
        }
        for (i, a) in layout.cards.iter().enumerate() {
            for b in &layout.cards[i + 1..] {
                let overlap = a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
                assert!(!overlap, "cards {} and {} overlap", a.tech, b.tech);
            }
            assert!(card_in_bounds(a, &layout));
        }
    }

    fn card_in_bounds(c: &CardRect, l: &TechLayout) -> bool {
        c.x >= 0.0 && c.y >= 0.0 && c.x + c.w <= l.width && c.y + c.h <= l.height
    }

    #[test]
    fn chart_draws_bands_dotted_rules_curves_and_arrowheads() {
        let techs = default_tree();
        let layout = compute_layout(&techs);
        let chart = draw_chart(&layout, &techs, None);
        assert_eq!((chart.w, chart.h), (layout.width.ceil() as usize, layout.height.ceil() as usize));
        // Each band carries its wash.
        for band in &layout.bands {
            let x = (band.x0 + 6.0) as usize;
            let y = (layout.height - 6.0) as usize;
            assert_eq!(chart.pixel(x, y), rgb(band.wash), "band {} wash", band.name);
        }
        // Dotted rules: some rule pixels are ink, some gaps are not.
        for rule in &layout.rules {
            let y = rule.y.round() as usize;
            let row: Vec<[u8; 3]> = (LEFT_MARGIN as usize..(layout.width as usize - 30)).map(|x| chart.pixel(x, y)).collect();
            let dark = row.iter().filter(|p| p[0] < 0x90).count();
            assert!(dark > 10, "rule at {y} has dots: {dark}");
            assert!(dark < row.len() / 2, "rule at {y} is dotted, not solid: {dark}/{}", row.len());
        }
        // Curves: pixels between iron and bronze working (12) and steelmaking (32) are drawn.
        let edges = edges_of(&techs);
        assert_eq!(edges.len(), 181);
        assert!(edges.contains(&Edge { from: 12, to: 32 }));
        let from = layout.card(12).unwrap();
        let to = layout.card(32).unwrap();
        let curve = edge_curve(from, to, 11.0);
        let mid = cubic(curve, 0.5);
        let mut found = false;
        for dy in -2..=2 {
            for dx in -2..=2 {
                let p = chart.pixel((mid.x as i64 + dx) as usize, (mid.y as i64 + dy) as usize);
                if p[0] < 0xB0 {
                    found = true;
                }
            }
        }
        assert!(found, "curve midpoint drawn at {mid:?}");
        // Arrowhead just under the child card: wider than the stroke.
        let y = (to.bottom() + 6.0) as usize;
        let wide = ((to.cx() - 8.0) as usize..(to.cx() + 8.0) as usize).filter(|&x| chart.pixel(x, y)[0] < 0xB0).count();
        assert!(wide >= 4, "arrowhead under card 32: {wide}");

        // Selection highlights the selected tech's paths in terracotta.
        let sel = draw_chart(&layout, &techs, Some(12));
        let terracotta = rgb(HIGHLIGHT);
        let count = |c: &Canvas| {
            let mut n = 0;
            for y in 0..c.h {
                for x in 0..c.w {
                    if c.pixel(x, y) == terracotta {
                        n += 1;
                    }
                }
            }
            n
        };
        assert_eq!(count(&chart), 0);
        assert!(count(&sel) > 50, "highlighted curves drawn: {}", count(&sel));
    }

    #[test]
    fn edge_styles_follow_discovery_and_selection() {
        let techs = default_tree();
        let e = |from, to| Edge { from, to };
        // basic crafts (1, discovered) -> iron and bronze working (12) -> steelmaking (32).
        assert_eq!(edge_style(e(1, 12), &techs, None), EdgeStyle::Satisfied);
        assert_eq!(edge_style(e(12, 32), &techs, None), EdgeStyle::Pending);
        assert_eq!(edge_style(e(12, 32), &techs, Some(32)), EdgeStyle::Highlight);
        assert_eq!(edge_style(e(1, 12), &techs, Some(12)), EdgeStyle::Highlight);
        assert_eq!(edge_style(e(1, 12), &techs, Some(32)), EdgeStyle::Satisfied);
    }

    fn lifecycle_world() -> World {
        let mut world = World::new();
        world.init_resource::<Assets<Image>>();
        let mut snapshot = SimSnapshot::default();
        snapshot.techs = default_tree();
        world.insert_resource(snapshot);
        world.insert_resource(TechTreeState::default());
        world.init_resource::<TechTreeMemory>();
        world.insert_resource(State::new(crate::AppMode::Playing));
        world.run_system_once(setup_tech_tree).unwrap();
        world
    }

    fn count<C: Component>(world: &mut World) -> usize {
        world.query_filtered::<Entity, With<C>>().iter(world).count()
    }

    #[test]
    fn tech_tree_screen_spawns_while_open_and_unloads_when_closed() {
        let mut w = lifecycle_world();
        let handle = w.resource::<TechTreeCanvas>().image.clone();
        w.run_system_once(refresh_tech_tree).unwrap();
        assert_eq!(count::<TechTreeRoot>(&mut w), 0, "closed: nothing spawned");

        w.resource_mut::<TechTreeState>().open = true;
        w.run_system_once(refresh_tech_tree).unwrap();
        w.run_system_once(refresh_tech_tree).unwrap();
        assert_eq!(count::<TechTreeRoot>(&mut w), 1);
        assert_eq!(count::<TechCard>(&mut w), 139);
        let cards: Vec<Entity> = w.query_filtered::<Entity, With<TechCard>>().iter(&w).collect();

        // A new day changes statuses: cards are updated in place, not respawned.
        {
            let mut snap = w.resource_mut::<SimSnapshot>();
            for t in snap.techs.iter_mut() {
                if t.id == 12 {
                    t.status = TechStatus::Discovered;
                }
                if t.id == 32 {
                    t.status = TechStatus::Available;
                }
            }
        }
        w.run_system_once(refresh_tech_tree).unwrap();
        let cards_after: Vec<Entity> = w.query_filtered::<Entity, With<TechCard>>().iter(&w).collect();
        assert_eq!(cards, cards_after, "daily updates keep the same card entities");
        let badge = w
            .query::<(&TechCardText, &Text)>()
            .iter(&w)
            .find(|(k, _)| **k == TechCardText::Badge(12))
            .map(|(_, t)| t.0.clone());
        assert_eq!(badge.as_deref(), Some("Discovered"));

        // Closing unloads the subtree but keeps the canvas handle.
        w.resource_mut::<TechTreeState>().open = false;
        w.run_system_once(refresh_tech_tree).unwrap();
        assert_eq!(count::<TechTreeRoot>(&mut w), 0);
        assert_eq!(count::<TechCard>(&mut w), 0);
        assert_eq!(w.resource::<TechTreeCanvas>().image, handle);
        assert!(w.resource::<Assets<Image>>().get(&handle).is_some());

        // Reopening respawns from the same handle.
        w.resource_mut::<TechTreeState>().open = true;
        w.run_system_once(refresh_tech_tree).unwrap();
        assert_eq!(count::<TechTreeRoot>(&mut w), 1);
        assert_eq!(count::<TechCard>(&mut w), 139);
        let image = w.query_filtered::<&ImageNode, With<TechTreeImage>>().single(&w).unwrap().image.clone();
        assert_eq!(image, handle);
    }
    /// # Chart Point At
    ///
    /// Chart point (chart px) shown at viewport point `v`, for a chart of
    /// size `chart` placed at `pan` and scaled by `zoom` about its center.
    fn chart_point_at(v: Vec2, pan: Vec2, zoom: f32, chart: Vec2) -> Vec2 {
        let center = chart * 0.5;
        (v - pan - center) / zoom + center
    }

    /// # Card In View
    ///
    /// Whether `card` overlaps the viewport when the chart is placed at `pan` and scaled by `zoom`.
    fn card_in_view(card: &CardRect, pan: Vec2, zoom: f32, chart: Vec2, view: Vec2) -> bool {
        let center = chart * 0.5;
        let to_view = |p: Vec2| pan + center + (p - center) * zoom;
        let a = to_view(Vec2::new(card.x, card.y));
        let b = to_view(Vec2::new(card.x + card.w, card.y + card.h));
        a.x < view.x && b.x > 0.0 && a.y < view.y && b.y > 0.0
    }

    #[test]
    fn default_view_shows_the_early_techs_at_the_bottom() {
        let techs = default_tree();
        let layout = compute_layout(&techs);
        let chart = Vec2::new(layout.width, layout.height);
        // Chart viewport measured in the live client at 1600x900.
        let view = Vec2::new(904.0, 615.0);
        let pan = default_chart_pan(chart, 1.0, view);
        let visible: Vec<usize> = layout.cards.iter().filter(|c| card_in_view(c, pan, 1.0, chart, view)).map(|c| c.tech).collect();
        assert!(visible.contains(&1), "basic crafts is in the default view: {visible:?}");
        assert!(visible.contains(&100), "root is in the default view: {visible:?}");
        assert!(layout.cards.iter().filter(|c| c.tier == 0).all(|c| card_in_view(c, pan, 1.0, chart, view)));
        // The lowest tier sits near the bottom of the viewport.
        let bottom = layout.cards.iter().filter(|c| c.tier == 0).map(|c| c.y + c.h).fold(0.0, f32::max);
        let shown_bottom = pan.y + chart.y * 0.5 + (bottom - chart.y * 0.5);
        assert!(shown_bottom <= view.y && shown_bottom >= view.y - 90.0, "bottom edge at {shown_bottom}");
    }

    #[test]
    fn zooming_out_keeps_cards_in_view() {
        let techs = default_tree();
        let layout = compute_layout(&techs);
        let chart = Vec2::new(layout.width, layout.height);
        let view = Vec2::new(904.0, 615.0);
        let mut pan = default_chart_pan(chart, 1.0, view);
        let mut zoom = 1.0;
        let anchor = chart_point_at(view * 0.5, pan, zoom, chart);
        while zoom > MIN_ZOOM + 1e-4 {
            let next = (zoom / 1.1).max(MIN_ZOOM);
            pan = pan_after_zoom(pan, zoom, next, chart, view);
            zoom = next;
            let now = chart_point_at(view * 0.5, pan, zoom, chart);
            assert!((now - anchor).length() < 0.5, "viewport center stays on the same chart point: {now:?} vs {anchor:?}");
            let visible = layout.cards.iter().filter(|c| card_in_view(c, pan, zoom, chart, view)).count();
            assert!(visible > 0, "cards stay in view at zoom {zoom}");
        }
        // Without the adjustment the same zoom-out slides every card off screen.
        let stale = default_chart_pan(chart, 1.0, view);
        assert_eq!(layout.cards.iter().filter(|c| card_in_view(c, stale, MIN_ZOOM, chart, view)).count(), 0);
    }

    #[test]
    fn opening_returns_to_the_default_view() {
        let mut st = TechTreeState::default();
        st.zoom = 0.2;
        st.pan = Vec2::new(-3000.0, 400.0);
        st.begin_open();
        assert!(st.open);
        assert_eq!(st.zoom, 1.0);
        assert!(st.reset_pending);
    }

    #[test]
    fn long_cross_chart_links_are_stubs_unless_selected() {
        let techs = default_tree();
        let layout = compute_layout(&techs);
        // basic crafts (1) -> healthcare basics (22) crosses nearly the whole chart.
        let from = layout.card(1).unwrap();
        let to = layout.card(22).unwrap();
        assert!(is_long_edge(from, to));
        assert!(!is_long_edge(layout.card(12).unwrap(), layout.card(32).unwrap()));
        let curve = edge_curve(from, to, 11.0);
        let plain = draw_chart(&layout, &techs, None);
        let selected = draw_chart(&layout, &techs, Some(22));
        // Compare pixels along the middle of the curve: unselected must not
        // draw the terracotta link, and selecting the tech must paint it.
        let terracotta = |c: &Canvas, pt: Vec2| {
            let mut n = 0;
            for dy in -3..=3 {
                for dx in -3..=3 {
                    let px_ = c.pixel((pt.x as i64 + dx) as usize, (pt.y as i64 + dy) as usize);
                    if px_[0] as i32 - px_[2] as i32 > 40 {
                        n += 1;
                    }
                }
            }
            n
        };
        let dark = |c: &Canvas, pt: Vec2| {
            let mut n = 0;
            for dy in -3..=3 {
                for dx in -3..=3 {
                    let px_ = c.pixel((pt.x as i64 + dx) as usize, (pt.y as i64 + dy) as usize);
                    if px_[0] < 0xB0 {
                        n += 1;
                    }
                }
            }
            n
        };
        let mid = cubic(curve, 0.5);
        assert_eq!(terracotta(&plain, mid), 0, "unselected long link is not highlighted");
        assert!(terracotta(&selected, mid) > 0, "selecting the tech draws its long link");
        // At least one midpoint sample away from band/tier rules must be completely un-inked when unselected.
        let clear_sample = [0.35, 0.42, 0.5, 0.58, 0.65]
            .into_iter()
            .any(|t| {
                let pt = cubic(curve, t);
                dark(&plain, pt) == 0 && terracotta(&selected, pt) > 0
            });
        assert!(clear_sample, "long link is not drawn across the chart when unselected");
        // The stub leaving basic crafts is drawn just above its card.
        let stub_y = (from.top() - EDGE_STUB * 0.5) as usize;
        let stub = ((from.cx() - 2.0) as usize..=(from.cx() + 2.0) as usize).filter(|&x| plain.pixel(x, stub_y)[0] < 0xB0).count();
        assert!(stub > 0, "stub above basic crafts");
    }
}


#[cfg(test)]
mod pass2_polish_tests {
    use super::*;

    fn mk(id: usize, tier: usize, ind: &str) -> TechSnapshot {
        TechSnapshot {
            id,
            name: format!("tech_{id}"),
            categories: vec![ind.to_string()],
            tier,
            cost: 50.0,
            status: TechStatus::Available,
            ..default()
        }
    }

    #[test]
    fn tech_tree_reorders_hides_shows_and_resets_view() {
        let techs = vec![mk(1, 0, "metallurgy"), mk(2, 0, "smithing"), mk(3, 0, "tools")];
        let mut st = TechTreeState::default();
        st.sync_categories(&techs);
        assert_eq!(st.category_order, vec!["metallurgy", "smithing", "tools"]);

        // Reorder: move tools left to index 1.
        st.move_category(2, -1);
        assert_eq!(st.category_order, vec!["metallurgy", "tools", "smithing"]);
        let vis = st.visible_industries(&techs);
        let layout = compute_layout_with(&techs, &vis);
        let band_names: Vec<&str> = layout.bands.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(band_names, vec!["metallurgy", "tools", "smithing"]);

        // Hide middle category ("tools").
        st.toggle_category(1);
        let vis2 = st.visible_industries(&techs);
        assert_eq!(vis2, vec!["metallurgy", "smithing"]);
        let layout2 = compute_layout_with(&techs, &vis2);
        assert_eq!(layout2.bands.len(), 2);
        assert_eq!(layout2.cards.len(), 2);

        // Show all restores everything.
        st.show_all_categories();
        assert_eq!(st.visible_industries(&techs).len(), 3);

        // Pan / zoom and reset.
        st.pan = Vec2::new(120.0, -45.0);
        st.zoom = 1.5;
        st.reset_view();
        assert_eq!(st.pan, Vec2::ZERO);
        assert_eq!(st.zoom, 1.0);
        assert!(st.reset_pending);
    }

}

#[cfg(test)]
mod details_tests {
    use super::*;
    use crate::sim_bridge::{SimCommand, TechDetailsSnapshot, ThreadedSim};
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn selected_tech_captures_live_research_leaders_and_holders() {
        let mut state = crate::scenario::load_example(0).unwrap();
        let techs = crate::sim_bridge::capture_techs(&state);
        let id = techs.iter().find(|t| !t.start).unwrap().id;
        let start = techs.iter().find(|t| t.start).unwrap().id;
        let mut ids: Vec<usize> = state.actors.firms.keys().copied().collect();
        ids.sort_unstable();
        assert!(ids.len() >= 3);
        state.factuals.tech_tree.techs.get_mut(&id).unwrap().cost = 100.0;
        state.market.tech.unlocked.remove(&id);
        state.market.tech.experience.insert(id, 10.0);
        for f in state.actors.firms.values_mut() {
            f.dead = false;
            f.tech.unlocked.remove(&id);
            f.tech.experience.remove(&id);
        }
        let mut snap = SimSnapshot::capture(&state, "test", None);
        assert!(snap.tech_details.is_none(), "no detail in a plain capture");

        let a = state.actors.firms.get_mut(&ids[0]).unwrap();
        a.tech.experience.insert(id, 25.0);
        let a_name = a.name.clone();
        let d = TechDetailsSnapshot::capture(&state, id).unwrap();
        assert_eq!(d.leaders, vec![a_name.clone()]);
        assert_eq!(d.experience, 25.0);
        assert!(d.holders.is_empty());
        assert_eq!(d.spread, None);
        assert!(knowledge_lines(&d).0.contains("25 / 100 (25%)"));

        state.market.tech.experience.insert(id, 40.0);
        let d = TechDetailsSnapshot::capture(&state, id).unwrap();
        assert_eq!(d.leaders, vec!["Market".to_string()]);
        assert_eq!(d.experience, 40.0);

        // A dead firm neither leads the research nor holds the tech.
        let dead = state.actors.firms.get_mut(&ids[1]).unwrap();
        dead.dead = true;
        dead.tech.experience.insert(id, 90.0);
        dead.tech.unlocked.insert(id);
        let holder = state.actors.firms.get_mut(&ids[2]).unwrap();
        holder.tech.unlocked.insert(id);
        let holder_name = holder.name.clone();
        state.market.tech_spread.insert(id, 0.35);
        snap.attach_tech_details(&state, Some(id));
        let d = snap.tech_details.clone().unwrap();
        assert_eq!(d.tech, id);
        assert_eq!(d.leaders, vec!["Market".to_string()]);
        assert_eq!(d.holders, vec![holder_name.clone()]);
        assert_eq!(d.spread, Some(0.35));
        assert_eq!(knowledge_lines(&d).1, format!("{holder_name}\nSpreading to the market: 35%"));

        state.market.tech.unlocked.insert(id);
        let d = TechDetailsSnapshot::capture(&state, id).unwrap();
        assert!(d.everyone && d.holders.is_empty());
        assert_eq!(d.spread, None);
        assert_eq!(knowledge_lines(&d).1, "Everyone");
        let d = TechDetailsSnapshot::capture(&state, start).unwrap();
        assert_eq!(knowledge_lines(&d).1, "Everyone");

        snap.attach_tech_details(&state, None);
        assert!(snap.tech_details.is_none());
        assert!(TechDetailsSnapshot::capture(&state, usize::MAX).is_none());
    }

    #[test]
    fn worker_sends_tech_details_only_while_watched() {
        let mut sim = ThreadedSim::new(0, true);
        let wait = |sim: &mut ThreadedSim, pred: &dyn Fn(&SimSnapshot) -> bool| {
            for _ in 0..1000 {
                if let Some(s) = sim.poll() {
                    if pred(&s) {
                        return s;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("timed out waiting for the simulation thread");
        };
        let s = wait(&mut sim, &|_| true);
        assert!(s.tech_details.is_none());
        let id = s.techs[0].id;
        sim.send(SimCommand::WatchTech(Some(id)));
        let s = wait(&mut sim, &|s| s.tech_details.as_ref().is_some_and(|d| d.tech == id));
        assert!(s.paused);
        sim.send(SimCommand::StepOnce);
        let day = s.day;
        wait(&mut sim, &|s| s.day > day && s.tech_details.as_ref().is_some_and(|d| d.tech == id));
        sim.send(SimCommand::WatchTech(None));
        wait(&mut sim, &|s| s.tech_details.is_none());
    }

    fn world() -> World {
        let mut world = World::new();
        world.init_resource::<Assets<Image>>();
        let state = crate::scenario::load_example(0).unwrap();
        let mut snapshot = SimSnapshot::default();
        snapshot.techs = crate::sim_bridge::capture_techs(&state);
        world.insert_resource(snapshot);
        world.insert_resource(TechTreeState::default());
        world.init_resource::<TechTreeMemory>();
        world.insert_resource(State::new(crate::AppMode::Playing));
        world.run_system_once(setup_tech_tree).unwrap();
        world.resource_mut::<TechTreeState>().open = true;
        world.run_system_once(refresh_tech_tree).unwrap();
        world.run_system_once(refresh_tech_tree).unwrap();
        world
    }

    #[test]
    fn following_a_detail_link_selects_and_centers_its_tech() {
        let mut w = world();
        let techs = w.resource::<SimSnapshot>().techs.clone();
        let source = techs.iter().find(|t| !t.parents.is_empty()).unwrap().clone();
        w.resource_mut::<TechTreeState>().selected = Some(source.id);
        w.run_system_once(refresh_tech_tree).unwrap();
        let parent = source.parents[0];
        let links: Vec<TechLink> = w.query::<&TechLink>().iter(&w).copied().collect();
        assert!(links.contains(&TechLink(parent)));

        let view = Vec2::new(500.0, 400.0);
        let chart_view = w.query_filtered::<Entity, With<TechTreeScroll>>().single(&w).unwrap();
        w.entity_mut(chart_view).insert(ComputedNode {
            size: view,
            inverse_scale_factor: 1.0,
            ..ComputedNode::DEFAULT
        });
        {
            let mut state = w.resource_mut::<TechTreeState>();
            state.zoom = 2.0;
            state.hidden_categories.insert(industry_of(techs.iter().find(|t| t.id == parent).unwrap()));
        }
        w.resource_scope(|w: &mut World, mut state: Mut<TechTreeState>| {
            follow_tech_link(&mut state, &w.resource::<SimSnapshot>().techs, parent);
        });
        assert_eq!(w.resource::<TechTreeState>().selected, Some(parent));
        w.run_system_once(refresh_tech_tree).unwrap();
        let state = w.resource::<TechTreeState>();
        let mem = w.resource::<TechTreeMemory>();
        let card = *mem.layout.card(parent).expect("hidden industry is shown again");
        let chart = Vec2::new(mem.layout.width, mem.layout.height);
        assert_eq!(state.center_pending, None);
        assert_eq!(state.zoom, 2.0, "following a link keeps the zoom");
        assert_eq!(state.pan, pan_to_center(&card, 2.0, chart, view));

        // A card well inside a large chart lands exactly at the center.
        let middle = CardRect { tech: 0, tier: 0, x: 900.0, y: 700.0, w: 200.0, h: 100.0 };
        for zoom in [0.5, 1.0, 2.0] {
            let chart = Vec2::new(3000.0, 2000.0);
            let pan = pan_to_center(&middle, zoom, chart, view);
            let shown = pan + chart * 0.5 + (Vec2::new(1000.0, 750.0) - chart * 0.5) * zoom;
            assert!((shown - view * 0.5).length() < 0.01, "zoom {zoom}: {shown:?}");
        }
    }

    #[test]
    fn details_panel_shows_only_the_selected_tech_and_has_no_footer() {
        let mut w = world();
        let techs = w.resource::<SimSnapshot>().techs.clone();
        let id = techs[0].id;
        w.resource_mut::<TechTreeState>().selected = Some(id);
        w.resource_mut::<SimSnapshot>().tech_details = Some(TechDetailsSnapshot {
            tech: id,
            everyone: true,
            ..default()
        });
        w.run_system_once(refresh_tech_tree).unwrap();
        w.run_system_once(refresh_tech_knowledge).unwrap();
        let holder = |w: &mut World| {
            w.query::<(&TechKnowledgeText, &Text)>()
                .iter(w)
                .find(|(k, _)| **k == TechKnowledgeText::Holders)
                .unwrap()
                .1
                .0
                .clone()
        };
        assert_eq!(holder(&mut w), "Everyone");
        assert!(w.query::<&Text>().iter(&w).all(|t| !t.0.contains("Curves run upward") && !t.0.contains("Dark ink:")));

        let inspector = w.query_filtered::<Entity, With<TechInspector>>().single(&w).unwrap();
        w.entity_mut(inspector).get_mut::<ScrollPosition>().unwrap().0.y = 80.0;
        w.resource_mut::<TechTreeState>().selected = Some(techs[1].id);
        w.run_system_once(refresh_tech_knowledge).unwrap();
        assert_eq!(holder(&mut w), "Loading...", "stale data from another tech is hidden");
    }

    #[test]
    fn wheel_scrolls_details_only_when_over_the_details_panel() {
        use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
        let mut app = App::new();
        app.add_message::<MouseWheel>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(TechTreeState { open: true, ..default() })
            .add_systems(Update, (scroll_tech_details, scroll_tech_tree).chain());
        let mut window = Window::default();
        window.set_cursor_position(Some(Vec2::new(850.0, 300.0)));
        let win = app.world_mut().spawn((window, bevy::window::PrimaryWindow)).id();
        let details = app
            .world_mut()
            .spawn((
                TechInspector,
                ScrollPosition::default(),
                ComputedNode {
                    size: Vec2::new(300.0, 400.0),
                    content_size: Vec2::new(300.0, 500.0),
                    inverse_scale_factor: 1.0,
                    ..ComputedNode::DEFAULT
                },
                UiGlobalTransform::from_xy(850.0, 300.0),
            ))
            .id();
        app.world_mut().spawn((
            TechTreeScroll,
            ComputedNode { size: Vec2::new(600.0, 400.0), inverse_scale_factor: 1.0, ..ComputedNode::DEFAULT },
            UiGlobalTransform::from_xy(300.0, 300.0),
        ));
        let send = |app: &mut App, unit: MouseScrollUnit, y: f32| {
            app.world_mut().write_message(MouseWheel {
                unit,
                x: 0.0,
                y,
                window: win,
                phase: bevy::input::touch::TouchPhase::Moved,
            });
            app.update();
        };
        let offset = |app: &App| app.world().get::<ScrollPosition>(details).unwrap().0.y;

        send(&mut app, MouseScrollUnit::Line, -1.0);
        assert_eq!(offset(&app), 28.0);
        assert_eq!(app.world().resource::<TechTreeState>().zoom, 1.0);
        send(&mut app, MouseScrollUnit::Pixel, -500.0);
        assert_eq!(offset(&app), 100.0, "clamped at the bottom");
        send(&mut app, MouseScrollUnit::Line, 1.0);
        assert_eq!(offset(&app), 72.0);

        app.world_mut().get_mut::<Window>(win).unwrap().set_cursor_position(Some(Vec2::new(300.0, 300.0)));
        send(&mut app, MouseScrollUnit::Line, 1.0);
        assert_eq!(offset(&app), 72.0, "wheel over the chart leaves details alone");
        assert!(app.world().resource::<TechTreeState>().zoom > 1.0);

        app.world_mut().get_mut::<Window>(win).unwrap().set_cursor_position(Some(Vec2::new(850.0, 300.0)));
        app.world_mut().get_mut::<ComputedNode>(details).unwrap().content_size.y = 300.0;
        send(&mut app, MouseScrollUnit::Line, -1.0);
        assert_eq!(offset(&app), 0.0, "content shorter than the panel does not scroll");
    }
}
