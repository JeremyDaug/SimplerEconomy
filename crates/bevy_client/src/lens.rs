//! # Market Lens
//!
//! The living boid market chart. Each active traded good is one persistent
//! flock placed on a chart plane: X is log rolling production (rolling
//! volume when nothing is made), Y is log rolling price, and Z is a gentle
//! depth per good.
//!
//! A flock's boids stand for its participants. Shape is the actor type
//! (pops points, firms bricks, government stars, institutions cylinders,
//! foreign diamonds); all share the good's color. Buyers gather at the
//! front of the flock's local motion, sellers at the back. Counts per
//! actor type and role, and boid size, scale logarithmically.
//!
//! Each flock follows a leading point at the front of its chart anchor,
//! which glides as rolling averages change and weaves gently on
//! wall-clock time. Its boids form a continuous streamer trailing behind
//! that point: they swim rightward (+X) against a steady leftward
//! current, holding station, buyers just behind the leader and sellers
//! further back. Nothing wraps, teleports, or pops, and the streamer
//! keeps swimming while the sim is paused.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use crate::boids::{
    chart_x_value, depth_offset, log_boid_count, log_boid_size, map_axis, roving_heading, roving_offset, step_chart_boids, ActorKind,
    ChartBoid, MarketRole, CHART_HALF_H, CHART_HALF_W,
};
use crate::palette::*;
use crate::sim_bridge::{ActorCounts, GoodQuote, SimSnapshot};

/// Marks lens entities, shown only while the lens is open.
#[derive(Component)]
pub struct LensPiece;

/// UI shown only while the lens is open.
#[derive(Component)]
pub struct LensOnly;

/// The hover tooltip.
#[derive(Component)]
pub struct GoodTooltip;

/// A rendered boid tied to its stable boid id in [LensState::boids].
#[derive(Component)]
pub struct BoidEntity {
    pub id: u64,
}

/// The dark ink hull drawn behind a selected boid.
#[derive(Component)]
pub struct BoidOutline;

/// Most flocks the lens shows at once.
pub const MAX_FLOCKS: usize = crate::sim_bridge::MAX_CHART_GOODS;

/// Actor meshes are drawn at this fraction of their original size.
pub const BOID_MESH_SCALE: f32 = 0.6;

/// Ink outline hull scale for selected boids: a thin rim, not a shell.
pub const OUTLINE_SCALE: f32 = 1.07;

/// One boid in a chart flock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boid {
    pub pos: Vec3,
    pub vel: Vec3,
    pub flock: usize,
    pub id: u64,
    pub scale: f32,
    pub retiring: bool,
    pub kind: ActorKind,
    pub role: MarketRole,
}

/// One persistent flock, one traded good.
#[derive(Clone, Debug)]
pub struct Flock {
    pub good: usize,
    pub name: String,
    /// Current chart anchor, eased toward the target.
    pub anchor: Vec3,
    pub target_anchor: Vec3,
    /// Boid size from rolling volume.
    pub size: f32,
    pub target_size: f32,
    /// Target boid count per actor kind and role, indexed [kind][role].
    pub targets: [[usize; 2]; 5],
    pub color: u32,
    /// False once the good left the list; its boids retire.
    pub listed: bool,
    pub quote: Option<GoodQuote>,
}

impl Flock {
    pub fn target_count(&self) -> usize {
        self.targets.iter().flatten().sum()
    }
}

/// Log ranges of the chart axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisRange {
    pub x_lo: f64,
    pub x_hi: f64,
    pub y_lo: f64,
    pub y_hi: f64,
}

impl Default for AxisRange {
    fn default() -> Self {
        AxisRange { x_lo: 0.0, x_hi: 1.0, y_lo: 0.0, y_hi: 1.0 }
    }
}

/// Which goods the Market Lens chart shows.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LensGoodsView {
    /// Open-market goods ([SimSnapshot::top_goods]). The default.
    #[default]
    Market,
    /// Auction goods ([SimSnapshot::auction_goods]).
    Auctions,
}

impl LensGoodsView {
    /// The snapshot list this view charts.
    pub fn quotes(self, snapshot: &SimSnapshot) -> &[GoodQuote] {
        match self {
            LensGoodsView::Market => &snapshot.top_goods,
            LensGoodsView::Auctions => &snapshot.auction_goods,
        }
    }
}

/// The lens simulation state.
#[derive(Resource, Default)]
pub struct LensState {
    pub boids: Vec<Boid>,
    pub flocks: Vec<Flock>,
    pub axes: AxisRange,
    /// Wall-clock seconds driving the roving targets, runs while paused.
    pub clock: f32,
    next_id: u64,
    adjust_in: f32,
    synced: Option<(u64, String)>,
    synced_view: Option<LensGoodsView>,
}

/// The good selected, by good id. Shared by the lens, ticker, and detail bar.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedGood(pub Option<usize>);

/// The good under the cursor in the lens, by good id.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoveredGood(pub Option<usize>);

/// Player choices per good: favorites and color overrides.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct GoodPrefs {
    pub favorites: std::collections::BTreeSet<usize>,
    pub colors: std::collections::BTreeMap<usize, u32>,
}

/// Accent swatches offered as color overrides.
pub const OVERRIDE_SWATCHES: [u32; 5] = [0xC0392B, 0x1F6FB2, 0x2E8B57, 0xD4A017, 0x7D3C98];

/// Flock colors, muted cartographic tones.
pub const FLOCK_COLORS: [u32; 8] = [TERRACOTTA, SLATE, SAGE, OCHRE, 0x7A4E6D, 0x8A6A45, 0x3F6F6A, 0x9A4F4F];

/// Where the lens sits, away from the board so the two never overlap.
pub const LENS_ORIGIN: Vec3 = Vec3::new(0.0, -200.0, 0.0);

const ADJUST_EVERY: f32 = 0.35;
const ADJUST_STEP: usize = 2;
const SCALE_RATE: f32 = 2.5;

/// # Good Color
///
/// A stable color for a good by its id.
pub fn good_color(good: usize) -> u32 {
    FLOCK_COLORS[good % FLOCK_COLORS.len()]
}

/// # Counts For
///
/// Target boid counts per actor kind and role from a quote.
pub fn counts_for(q: &GoodQuote) -> [[usize; 2]; 5] {
    let c = |a: ActorCounts| [log_boid_count(a.buyers), log_boid_count(a.sellers)];
    [c(q.pops), c(q.firms), c(q.government), c(q.institutions), c(q.foreign)]
}

fn role_index(role: MarketRole) -> usize {
    match role {
        MarketRole::Buyer => 0,
        MarketRole::Seller => 1,
    }
}

/// # Axis Ranges
///
/// Log ranges covering the listed goods, padded a little.
pub fn axis_ranges(quotes: &[GoodQuote]) -> AxisRange {
    let mut r = AxisRange { x_lo: f64::INFINITY, x_hi: f64::NEG_INFINITY, y_lo: f64::INFINITY, y_hi: f64::NEG_INFINITY };
    for q in quotes {
        let x = crate::boids::log_axis(chart_x_value(q.rolling_production, q.rolling_volume));
        let y = crate::boids::log_axis(q.rolling_price);
        r.x_lo = r.x_lo.min(x);
        r.x_hi = r.x_hi.max(x);
        r.y_lo = r.y_lo.min(y);
        r.y_hi = r.y_hi.max(y);
    }
    if !r.x_lo.is_finite() {
        return AxisRange::default();
    }
    let pad = |lo: f64, hi: f64| {
        let span = (hi - lo).max(0.5);
        (lo - span * 0.08, hi + span * 0.08)
    };
    let (x_lo, x_hi) = pad(r.x_lo, r.x_hi);
    let (y_lo, y_hi) = pad(r.y_lo, r.y_hi);
    AxisRange { x_lo, x_hi, y_lo, y_hi }
}

/// # Chart Anchor
///
/// The chart position of a quote under the axis ranges.
pub fn chart_anchor(q: &GoodQuote, axes: &AxisRange) -> Vec3 {
    let x = map_axis(chart_x_value(q.rolling_production, q.rolling_volume), axes.x_lo, axes.x_hi, CHART_HALF_W);
    // map_axis takes a value, not a log; ranges are logs, so map logs directly.
    let map_log = |lv: f64, lo: f64, hi: f64, half: f32| {
        let t = if (hi - lo).abs() < 1e-9 { 0.5 } else { ((lv - lo) / (hi - lo)).clamp(0.0, 1.0) };
        (t as f32 * 2.0 - 1.0) * half
    };
    let _ = x;
    Vec3::new(
        map_log(crate::boids::log_axis(chart_x_value(q.rolling_production, q.rolling_volume)), axes.x_lo, axes.x_hi, CHART_HALF_W),
        map_log(crate::boids::log_axis(q.rolling_price), axes.y_lo, axes.y_hi, CHART_HALF_H),
        depth_offset(q.good),
    )
}

impl LensState {
    pub fn slot_of(&self, good: usize) -> Option<usize> {
        self.flocks.iter().position(|f| f.good == good)
    }

    pub fn live_count(&self, slot: usize) -> usize {
        self.boids.iter().filter(|b| b.flock == slot && !b.retiring).count()
    }

    fn live_role(&self, slot: usize, kind: ActorKind, role: MarketRole) -> usize {
        self.boids.iter().filter(|b| b.flock == slot && !b.retiring && b.kind == kind && b.role == role).count()
    }

    /// Leading point of a flock: its chart anchor plus the roving offset.
    /// The flock's boids trail behind this point in a streamer.
    pub fn local_target(&self, slot: usize) -> Vec3 {
        let f = &self.flocks[slot];
        f.anchor + roving_offset(self.clock, f.good)
    }

    fn spawn_boid(&mut self, slot: usize, kind: ActorKind, role: MarketRole, scale: f32) {
        let target = self.local_target(slot);
        let heading = roving_heading(self.clock, self.flocks[slot].good);
        self.next_id += 1;
        // Grow in at the station in the streamer behind the leading point.
        let base = crate::boids::streamer_slot(target, heading, kind, role, crate::boids::id_spread(self.next_id))
            + crate::boids::streamer_weave(self.clock, self.next_id);
        self.boids.push(Boid {
            pos: base,
            vel: heading * 1.0,
            flock: slot,
            id: self.next_id,
            scale,
            retiring: false,
            kind,
            role,
        });
    }

    /// # Sync Targets
    ///
    /// Reads a snapshot and updates flock anchors, sizes, and per-role
    /// counts. Existing boids are kept and remapped to their good.
    pub fn sync_targets(&mut self, snapshot: &SimSnapshot) {
        self.sync_targets_for(snapshot, LensGoodsView::Market);
    }

    /// # Sync Targets For
    ///
    /// Like [LensState::sync_targets], charting the goods of `view`.
    pub fn sync_targets_for(&mut self, snapshot: &SimSnapshot, view: LensGoodsView) {
        let shown = view.quotes(snapshot);
        let quotes: Vec<&GoodQuote> = shown.iter().take(MAX_FLOCKS).collect();
        self.axes = axis_ranges(shown);
        let owner: Vec<Option<usize>> = self.boids.iter().map(|b| self.flocks.get(b.flock).map(|f| f.good)).collect();
        let mut next: Vec<Flock> = Vec::new();
        for q in quotes {
            let target_anchor = chart_anchor(q, &self.axes);
            let target_size = log_boid_size(q.rolling_volume);
            let targets = counts_for(q);
            match self.flocks.iter().find(|f| f.good == q.good) {
                Some(old) => next.push(Flock {
                    name: q.name.clone(),
                    target_anchor,
                    target_size,
                    targets,
                    listed: true,
                    quote: Some(q.clone()),
                    ..old.clone()
                }),
                None => next.push(Flock {
                    good: q.good,
                    name: q.name.clone(),
                    anchor: target_anchor,
                    target_anchor,
                    size: target_size,
                    target_size,
                    targets,
                    color: good_color(q.good),
                    listed: true,
                    quote: Some(q.clone()),
                }),
            }
        }
        for old in self.flocks.iter() {
            if !next.iter().any(|f| f.good == old.good) {
                let mut leaving = old.clone();
                leaving.listed = false;
                leaving.targets = [[0; 2]; 5];
                next.push(leaving);
            }
        }
        self.flocks = next;
        for (b, good) in self.boids.iter_mut().zip(owner) {
            match good.and_then(|g| self.flocks.iter().position(|f| f.good == g)) {
                Some(slot) => b.flock = slot,
                None => b.retiring = true,
            }
        }
    }

    pub fn reset(&mut self) {
        self.boids.clear();
        self.flocks.clear();
        self.synced = None;
    }

    /// # Adjust Margin
    ///
    /// Moves each actor kind and role toward its target count by at most
    /// [ADJUST_STEP].
    pub fn adjust_margin(&mut self) {
        for slot in 0..self.flocks.len() {
            for kind in ActorKind::ALL {
                for role in MarketRole::ALL {
                    let target = self.flocks[slot].targets[kind.index()][role_index(role)];
                    let live = self.live_role(slot, kind, role);
                    if live < target {
                        for _ in 0..(target - live).min(ADJUST_STEP) {
                            self.spawn_boid(slot, kind, role, 0.05);
                        }
                    } else if live > target {
                        let mut remove = (live - target).min(ADJUST_STEP);
                        for b in self.boids.iter_mut().rev() {
                            if remove == 0 {
                                break;
                            }
                            if b.flock == slot && !b.retiring && b.kind == kind && b.role == role {
                                b.retiring = true;
                                remove -= 1;
                            }
                        }
                    }
                }
            }
        }
    }

    /// # Advance
    ///
    /// Advances the roving clock, eases anchors and sizes, grows and
    /// shrinks boids, and drops empty unlisted flocks.
    pub fn advance(&mut self, dt: f32) {
        self.clock += dt;
        let ease = 1.0 - (-dt * 1.5).exp();
        for f in self.flocks.iter_mut() {
            f.anchor = f.anchor.lerp(f.target_anchor, ease);
            f.size += (f.target_size - f.size) * ease;
        }
        for b in self.boids.iter_mut() {
            if b.retiring {
                b.scale -= SCALE_RATE * dt;
            } else if b.scale < 1.0 {
                b.scale = (b.scale + SCALE_RATE * dt).min(1.0);
            }
        }
        self.boids.retain(|b| !(b.retiring && b.scale <= 0.0));
        let keep: Vec<bool> = (0..self.flocks.len())
            .map(|slot| self.flocks[slot].listed || self.boids.iter().any(|b| b.flock == slot))
            .collect();
        if keep.iter().any(|k| !k) {
            let mut remap = vec![0usize; self.flocks.len()];
            let mut n = 0;
            for (slot, k) in keep.iter().enumerate() {
                if *k {
                    remap[slot] = n;
                    n += 1;
                }
            }
            for b in self.boids.iter_mut() {
                b.flock = remap[b.flock];
            }
            let mut slot = 0;
            self.flocks.retain(|_| {
                let k = keep[slot];
                slot += 1;
                k
            });
        }
    }

    /// Steps the boids toward their flocks' local targets.
    pub fn step(&mut self, dt: f32) {
        let targets: Vec<Vec3> = (0..self.flocks.len()).map(|s| self.local_target(s)).collect();
        let headings: Vec<Vec3> = self.flocks.iter().map(|f| roving_heading(self.clock, f.good)).collect();
        let mut chart: Vec<ChartBoid> = self
            .boids
            .iter()
            .map(|b| ChartBoid { pos: b.pos, vel: b.vel, flock: b.flock, kind: b.kind, role: b.role, id: b.id })
            .collect();
        step_chart_boids(&mut chart, &targets, &headings, self.clock, dt);
        for (b, c) in self.boids.iter_mut().zip(chart) {
            b.pos = c.pos;
            b.vel = c.vel;
        }
    }
}

/// # Flock At
///
/// The listed flock whose local target is nearest to a chart point, if
/// within radius.
pub fn flock_at(point: Vec2, targets: &[(usize, Vec2)], radius: f32) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for &(good, p) in targets {
        let d = (p - point).length();
        if d <= radius && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((good, d));
        }
    }
    best.map(|(g, _)| g)
}

pub const HIT_RADIUS: f32 = 1.6;

// ---------- meshes ----------

fn mesh_from(positions: Vec<[f32; 3]>, indices: Vec<u32>) -> Mesh {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_indices(Indices::U32(indices));
    mesh.duplicate_vertices();
    mesh.compute_flat_normals();
    mesh
}

/// Extrudes a 2D outline (counter-clockwise) into a prism along Z.
fn prism(outline: &[Vec2], depth: f32) -> Mesh {
    let n = outline.len();
    let hz = depth / 2.0;
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    // Front and back fans.
    for (z, front) in [(hz, true), (-hz, false)] {
        let base = positions.len() as u32;
        positions.push([0.0, 0.0, z]);
        for p in outline {
            positions.push([p.x, p.y, z]);
        }
        for i in 0..n as u32 {
            let a = base + 1 + i;
            let b = base + 1 + (i + 1) % n as u32;
            if front {
                indices.extend_from_slice(&[base, a, b]);
            } else {
                indices.extend_from_slice(&[base, b, a]);
            }
        }
    }
    for i in 0..n {
        let a = outline[i];
        let b = outline[(i + 1) % n];
        let base = positions.len() as u32;
        positions.extend_from_slice(&[[a.x, a.y, hz], [b.x, b.y, hz], [b.x, b.y, -hz], [a.x, a.y, -hz]]);
        indices.extend_from_slice(&[base, base + 2, base + 1, base, base + 3, base + 2]);
    }
    mesh_from(positions, indices)
}

/// A 5-point star prism.
pub fn star_mesh() -> Mesh {
    let mut pts = Vec::new();
    for i in 0..10 {
        let r = if i % 2 == 0 { 0.36 * BOID_MESH_SCALE } else { 0.16 * BOID_MESH_SCALE };
        let a = std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        pts.push(Vec2::new(a.cos() * r, a.sin() * r));
    }
    prism(&pts, 0.16 * BOID_MESH_SCALE)
}

/// A faceted diamond (octahedron), point along +Y.
pub fn diamond_mesh() -> Mesh {
    let top = [0.0, 0.42 * BOID_MESH_SCALE, 0.0];
    let bottom = [0.0, -0.42 * BOID_MESH_SCALE, 0.0];
    let k = 0.26 * BOID_MESH_SCALE;
    let ring = [[k, 0.0, 0.0], [0.0, 0.0, k], [-k, 0.0, 0.0], [0.0, 0.0, -k]];
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for i in 0..4 {
        let a = ring[i];
        let b = ring[(i + 1) % 4];
        let base = positions.len() as u32;
        positions.extend_from_slice(&[top, a, b]);
        indices.extend_from_slice(&[base, base + 1, base + 2]);
        let base = positions.len() as u32;
        positions.extend_from_slice(&[bottom, b, a]);
        indices.extend_from_slice(&[base, base + 1, base + 2]);
    }
    mesh_from(positions, indices)
}

/// Meshes per actor kind.
#[derive(Resource)]
pub struct ActorMeshes {
    pub meshes: [Handle<Mesh>; 5],
}

impl ActorMeshes {
    pub fn get(&self, kind: ActorKind) -> Handle<Mesh> {
        self.meshes[kind.index()].clone()
    }
}

/// # Spawn Lens
///
/// Builds the chart stage: a plain paper backdrop, actor meshes, and the
/// selected good's anchor marker. No gridlines or axis lines are drawn.
pub fn spawn_lens(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let paper = materials.add(StandardMaterial { base_color: hex(CREAM), unlit: true, ..default() });
    commands.spawn((
        LensPiece,
        Mesh3d(meshes.add(Plane3d::default().mesh().size(160.0, 160.0))),
        MeshMaterial3d(paper),
        Transform::from_translation(LENS_ORIGIN + Vec3::new(0.0, 0.0, -3.0)).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
        Visibility::Hidden,
    ));
    commands.insert_resource(ActorMeshes {
        meshes: [
            meshes.add(Cone::new(0.17 * BOID_MESH_SCALE, 0.55 * BOID_MESH_SCALE)),
            meshes.add(Cuboid::new(0.26 * BOID_MESH_SCALE, 0.62 * BOID_MESH_SCALE, 0.26 * BOID_MESH_SCALE)),
            meshes.add(star_mesh()),
            meshes.add(Cylinder::new(0.2 * BOID_MESH_SCALE, 0.46 * BOID_MESH_SCALE)),
            meshes.add(diamond_mesh()),
        ],
    });
    commands.init_resource::<SelectedGood>();
    commands.init_resource::<HoveredGood>();
    commands.init_resource::<GoodPrefs>();
    commands.init_resource::<LensCamera>();
}

/// Pan and zoom of the Market Lens camera.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct LensCamera {
    pub pan: Vec2,
    pub zoom: f32,
}

impl Default for LensCamera {
    fn default() -> Self {
        LensCamera { pan: Vec2::ZERO, zoom: 1.0 }
    }
}

/// # Sync Flocks
pub fn sync_flocks(snapshot: Res<SimSnapshot>, goods_view: Res<LensGoodsView>, mut lens: ResMut<LensState>, time: Res<Time>) {
    let key = (snapshot.day, snapshot.example_name.clone());
    // A Goods/Auctions switch re-syncs even while paused.
    let fresh = lens.synced.as_ref() != Some(&key) || lens.synced_view != Some(*goods_view);
    if fresh {
        let replaced = lens
            .synced
            .as_ref()
            .is_some_and(|(day, world)| *world != snapshot.example_name || snapshot.day < *day);
        if replaced {
            lens.reset();
        }
        let first = lens.flocks.is_empty();
        lens.sync_targets_for(&snapshot, *goods_view);
        lens.synced_view = Some(*goods_view);
        if first {
            for slot in 0..lens.flocks.len() {
                for kind in ActorKind::ALL {
                    for role in MarketRole::ALL {
                        let n = lens.flocks[slot].targets[kind.index()][role_index(role)];
                        for _ in 0..n {
                            lens.spawn_boid(slot, kind, role, 1.0);
                        }
                    }
                }
            }
        }
        lens.synced = Some(key);
        lens.adjust_in = ADJUST_EVERY;
    }
    lens.adjust_in -= time.delta_secs();
    if lens.adjust_in <= 0.0 {
        lens.adjust_in = ADJUST_EVERY;
        lens.adjust_margin();
    }
}

#[derive(Default)]
pub struct BoidMaterials {
    cache: HashMap<(u32, u8), Handle<StandardMaterial>>,
    outline: Option<Handle<StandardMaterial>>,
}

fn mix(a: u32, b: u32, t: f32) -> Color {
    hex(a).mix(&hex(b), t)
}

const LOOK_NORMAL: u8 = 0;
const LOOK_DIM: u8 = 1;
const LOOK_SELECTED: u8 = 2;

/// # Step Lens
///
/// Advances flocks and boids and keeps one rendered entity per boid with
/// the mesh of its actor kind and the color of its good (or the player's
/// override).
#[allow(clippy::too_many_arguments)]
pub fn step_lens(
    time: Res<Time>,
    mut commands: Commands,
    mut lens: ResMut<LensState>,
    selected: Res<SelectedGood>,
    hovered: Res<HoveredGood>,
    prefs: Res<GoodPrefs>,
    actor_meshes: Res<ActorMeshes>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cache: Local<BoidMaterials>,
    mut entities: Query<(Entity, &BoidEntity, &mut Transform, &mut MeshMaterial3d<StandardMaterial>, &Children), Without<BoidOutline>>,
    mut outlines: Query<&mut Visibility, With<BoidOutline>>,
) {
    let dt = time.delta_secs().min(0.05);
    lens.advance(dt);
    lens.step(dt);

    let selected_slot = selected.0.and_then(|g| lens.slot_of(g));
    let hovered_slot = hovered.0.and_then(|g| lens.slot_of(g));
    let color_of = |slot: usize| {
        lens.flocks
            .get(slot)
            .map(|f| prefs.colors.get(&f.good).copied().unwrap_or(f.color))
            .unwrap_or(INK)
    };

    let by_id: HashMap<u64, usize> = lens.boids.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let mut drawn: HashMap<u64, ()> = HashMap::new();
    for (entity, tag, mut tf, mut mat, children) in entities.iter_mut() {
        let Some(&i) = by_id.get(&tag.id) else {
            commands.entity(entity).despawn();
            continue;
        };
        drawn.insert(tag.id, ());
        let b = lens.boids[i];
        tf.translation = LENS_ORIGIN + b.pos;
        // Meshes point along local +Y; face the velocity but never backward.
        tf.rotation = Quat::from_rotation_arc(Vec3::Y, crate::boids::forward_facing(b.vel));
        let sel = selected_slot == Some(b.flock);
        let size = lens.flocks.get(b.flock).map(|f| f.size).unwrap_or(1.0);
        tf.scale = Vec3::splat(b.scale.max(0.001) * size * if sel { 1.15 } else { 1.0 });
        let look = if sel {
            LOOK_SELECTED
        } else if selected_slot.is_some() {
            LOOK_DIM
        } else if hovered_slot == Some(b.flock) {
            LOOK_SELECTED
        } else {
            LOOK_NORMAL
        };
        let handle = boid_material(&mut materials, &mut cache, color_of(b.flock), look);
        if mat.0 != handle {
            mat.0 = handle;
        }
        for child in children.iter() {
            if let Ok(mut v) = outlines.get_mut(child) {
                *v = if sel { Visibility::Inherited } else { Visibility::Hidden };
            }
        }
    }
    let outline_mat = cache
        .outline
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: hex(INK),
                unlit: true,
                cull_mode: Some(bevy::render::render_resource::Face::Front),
                ..default()
            })
        })
        .clone();
    let missing: Vec<usize> = lens.boids.iter().enumerate().filter(|(_, b)| !drawn.contains_key(&b.id)).map(|(i, _)| i).collect();
    for i in missing {
        let b = lens.boids[i];
        let mat = boid_material(&mut materials, &mut cache, color_of(b.flock), LOOK_NORMAL);
        let mesh = actor_meshes.get(b.kind);
        commands
            .spawn((
                LensPiece,
                BoidEntity { id: b.id },
                Mesh3d(mesh.clone()),
                MeshMaterial3d(mat),
                Transform::from_translation(LENS_ORIGIN + b.pos).with_scale(Vec3::splat(b.scale.max(0.001))),
                Visibility::Hidden,
            ))
            .with_child((
                BoidOutline,
                Mesh3d(mesh),
                MeshMaterial3d(outline_mat.clone()),
                Transform::from_scale(Vec3::splat(OUTLINE_SCALE)),
                Visibility::Hidden,
            ));
    }
}

fn boid_material(materials: &mut Assets<StandardMaterial>, cache: &mut BoidMaterials, color: u32, look: u8) -> Handle<StandardMaterial> {
    if let Some(h) = cache.cache.get(&(color, look)) {
        return h.clone();
    }
    // Clean matte cartographic shapes: lit softly so faces read with gentle
    // shading, never muddy.
    let matte = |base: Color, emissive: LinearRgba| StandardMaterial {
        base_color: base,
        unlit: false,
        perceptual_roughness: 0.88,
        reflectance: 0.08,
        metallic: 0.0,
        emissive,
        ..default()
    };
    let m = match look {
        LOOK_SELECTED => matte(mix(color, 0xFFFFFF, 0.18), LinearRgba::from(hex(color)) * 0.12),
        LOOK_DIM => matte(mix(color, CREAM, 0.6), LinearRgba::BLACK),
        _ => matte(hex(color), LinearRgba::BLACK),
    };
    let h = materials.add(m);
    cache.cache.insert((color, look), h.clone());
    h
}

/// The marker drawn at the selected good's true chart anchor.
#[derive(Component)]
pub struct AnchorMarker;

/// # Spawn Anchor Marker
///
/// A small ink ring around a paper-centered dot, hidden until a good is selected.
pub fn spawn_anchor_marker(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let ink = materials.add(StandardMaterial { base_color: hex(INK), unlit: true, ..default() });
    let paper = materials.add(StandardMaterial { base_color: hex(0xFFFDF6), unlit: true, ..default() });
    let ring = meshes.add(Torus { minor_radius: 0.035, major_radius: 0.34 });
    let dot = meshes.add(Sphere::new(0.09));
    let face = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    commands
        .spawn((LensPiece, AnchorMarker, Transform::from_translation(LENS_ORIGIN), Visibility::Hidden))
        .with_children(|p| {
            p.spawn((Mesh3d(ring.clone()), MeshMaterial3d(ink.clone()), Transform::from_rotation(face)));
            p.spawn((Mesh3d(dot.clone()), MeshMaterial3d(ink.clone()), Transform::from_xyz(0.0, 0.0, 0.01).with_scale(Vec3::splat(1.0))));
            p.spawn((Mesh3d(dot), MeshMaterial3d(paper.clone()), Transform::from_xyz(0.0, 0.0, 0.02).with_scale(Vec3::splat(0.55))));
        });
}

/// # Update Anchor Marker
///
/// Places the marker at the selected good's leading point (the "real"
/// point its streamer of boids follows, always ahead of them) and hides it when no listed good is selected.
pub fn update_anchor_marker(
    selected: Res<SelectedGood>,
    lens: Res<LensState>,
    blend: Res<crate::CameraBlend>,
    mut markers: Query<(&mut Transform, &mut Visibility), With<AnchorMarker>>,
) {
    let anchor = selected
        .0
        .and_then(|g| lens.slot_of(g))
        .filter(|&slot| lens.flocks[slot].listed)
        .map(|slot| lens.local_target(slot));
    for (mut tf, mut vis) in markers.iter_mut() {
        match anchor {
            Some(a) if blend.0 > 0.5 => {
                tf.translation = LENS_ORIGIN + a + Vec3::new(0.0, 0.0, 1.6);
                *vis = Visibility::Inherited;
            }
            _ => *vis = Visibility::Hidden,
        }
    }
}

#[cfg(test)]
mod living_chart_tests {
    use super::*;
    use crate::boids::{ActorKind, MarketRole};

    fn quote(good: usize, price: f64, volume: f64) -> GoodQuote {
        GoodQuote {
            good,
            name: format!("good {good}"),
            price,
            volume,
            change: 0.0,
            rolling_price: price,
            rolling_volume: volume,
            rolling_trend: 0.0,
            market_share: 0.0,
            offered: 0.0,
            sought: 0.0,
            wanted: 0.0,
            production: volume,
            consumption: 0.0,
            stock: 0.0,
            makers: 0,
            price_trend: 0.0,
            recent_price: price,
            rolling_production: volume,
            trend_pct: 0.0,
            pops: ActorCounts { buyers: 20, sellers: 3 },
            firms: ActorCounts { buyers: 2, sellers: 4 },
            government: ActorCounts { buyers: 1, sellers: 0 },
            institutions: ActorCounts { buyers: 0, sellers: 1 },
            foreign: ActorCounts { buyers: 0, sellers: 1 },
        }
    }

    #[test]
    fn flocks_are_composed_by_actor_type_and_role() {
        let q = quote(1, 1.0, 10.0);
        let c = counts_for(&q);
        assert_eq!(c[ActorKind::Pop.index()], [log_boid_count(20), log_boid_count(3)]);
        assert_eq!(c[ActorKind::Firm.index()], [log_boid_count(2), log_boid_count(4)]);
        assert_eq!(c[ActorKind::Government.index()], [1 + 0, 0].map(|n| if n == 0 { 0 } else { log_boid_count(1) }));
        assert_eq!(c[ActorKind::Institution.index()][1], log_boid_count(1));
        assert_eq!(c[ActorKind::Foreign.index()][0], 0);
        let mut lens = LensState::default();
        let snap = SimSnapshot { day: 1, example_name: "Market Town".into(), top_goods: vec![q], ..default() };
        lens.sync_targets(&snap);
        for kind in ActorKind::ALL {
            for role in MarketRole::ALL {
                let n = lens.flocks[0].targets[kind.index()][if role == MarketRole::Buyer { 0 } else { 1 }];
                for _ in 0..n {
                    lens.spawn_boid(0, kind, role, 1.0);
                }
            }
        }
        assert_eq!(lens.boids.len(), lens.flocks[0].target_count());
        assert!(lens.boids.iter().any(|b| b.kind == ActorKind::Government && b.role == MarketRole::Buyer));
        assert!(lens.boids.iter().any(|b| b.kind == ActorKind::Pop && b.role == MarketRole::Seller));
    }

    #[test]
    fn chart_places_dearer_goods_higher_and_bigger_producers_right() {
        let cheap = quote(1, 0.1, 10.0);
        let dear = quote(2, 10.0, 10.0);
        let big = quote(3, 0.1, 1000.0);
        let axes = axis_ranges(&[cheap.clone(), dear.clone(), big.clone()]);
        assert!(chart_anchor(&dear, &axes).y > chart_anchor(&cheap, &axes).y);
        assert!(chart_anchor(&big, &axes).x > chart_anchor(&cheap, &axes).x);
    }

    #[test]
    fn paused_flock_keeps_roving_around_a_fixed_anchor() {
        let mut lens = LensState::default();
        let snap = SimSnapshot { day: 1, example_name: "Market Town".into(), top_goods: vec![quote(1, 1.0, 10.0), quote(2, 3.0, 50.0)], ..default() };
        lens.sync_targets(&snap);
        for slot in 0..lens.flocks.len() {
            lens.spawn_boid(slot, ActorKind::Pop, MarketRole::Buyer, 1.0);
        }
        // No new snapshot arrives while paused; only wall-clock time passes.
        let anchors: Vec<Vec3> = lens.flocks.iter().map(|f| f.anchor).collect();
        let t0: Vec<Vec3> = (0..lens.flocks.len()).map(|s| lens.local_target(s)).collect();
        for _ in 0..60 {
            lens.advance(1.0 / 60.0);
            lens.step(1.0 / 60.0);
        }
        let t1: Vec<Vec3> = (0..lens.flocks.len()).map(|s| lens.local_target(s)).collect();
        for s in 0..lens.flocks.len() {
            assert!((lens.flocks[s].anchor - anchors[s]).length() < 1e-4, "anchor stays fixed while paused");
            assert!((t1[s] - t0[s]).length() > 0.05, "local target keeps roving while paused");
        }
        let rel0 = (t0[1] - anchors[1]) - (t0[0] - anchors[0]);
        let _ = rel0;
        for b in &lens.boids {
            assert!(b.pos.is_finite());
            let a = lens.flocks[b.flock].anchor;
            assert!((b.pos - a).length() < 6.0, "boid stays near its flock");
        }
    }

    #[test]
    fn favorites_and_color_overrides_are_per_good() {
        let mut prefs = GoodPrefs::default();
        prefs.favorites.insert(4);
        prefs.colors.insert(4, OVERRIDE_SWATCHES[1]);
        assert!(prefs.favorites.contains(&4));
        assert_eq!(crate::frame::badge_color(&prefs, 4), OVERRIDE_SWATCHES[1]);
        assert_eq!(crate::frame::badge_color(&prefs, 5), good_color(5));
        prefs.favorites.remove(&4);
        prefs.colors.remove(&4);
        assert!(prefs.favorites.is_empty());
        assert_eq!(crate::frame::badge_color(&prefs, 4), good_color(4));
    }

    #[test]
    fn flock_hit_testing_picks_nearest_flock() {
        let pts = vec![(1, Vec2::new(0.0, 0.0)), (2, Vec2::new(5.0, 0.0))];
        assert_eq!(flock_at(Vec2::new(0.3, 0.2), &pts, HIT_RADIUS), Some(1));
        assert_eq!(flock_at(Vec2::new(4.8, -0.3), &pts, HIT_RADIUS), Some(2));
        assert_eq!(flock_at(Vec2::new(2.5, 4.0), &pts, HIT_RADIUS), None);
    }
}
