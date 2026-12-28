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
    chart_x_value, depth_offset, log_boid_count, log_boid_size, roving_heading, roving_offset, step_chart_boids, ActorKind,
    ChartBoid, MarketRole,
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
    /// Wall-clock seconds driving the roving targets, runs while paused.
    pub clock: f32,
    next_id: u64,
    adjust_in: f32,
    synced: Option<(u64, String)>,
    synced_view: Option<LensGoodsView>,
    /// Hidden set used by the last sync, so a hide or show re-syncs at once.
    synced_hidden: std::collections::BTreeSet<usize>,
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

/// # Hidden Goods
///
/// Goods the player turned off. A hidden good is left out of the Market
/// Lens flocks (both the Market Goods and Stock Market views) and out of
/// the bottom ticker, but keeps its ticker slot and stays inspectable in
/// the left detail bar, so it can be turned back on. The set belongs to
/// one world: it clears when another world is loaded or the world is
/// restarted.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct HiddenGoods {
    /// Loaded example and world name this set belongs to.
    world: Option<(usize, String)>,
    /// Last day seen, to notice a world restarted back to an earlier day.
    last_day: u64,
    pub goods: std::collections::BTreeSet<usize>,
}

impl HiddenGoods {
    /// Clears the set when the snapshot comes from another world or a restart.
    pub fn observe(&mut self, snapshot: &SimSnapshot) {
        let world = (snapshot.example, snapshot.example_name.clone());
        // Only a day going backwards is a restart: day 0 itself is a normal
        // day on which the player may hide goods.
        let restarted = snapshot.day < self.last_day;
        if self.world.as_ref().is_some_and(|w| *w != world) || restarted {
            self.goods.clear();
        }
        self.world = Some(world);
        self.last_day = snapshot.day;
    }

    pub fn is_hidden(&self, good: usize) -> bool {
        self.goods.contains(&good)
    }

    pub fn hide(&mut self, good: usize) {
        self.goods.insert(good);
    }

    pub fn show(&mut self, good: usize) {
        self.goods.remove(&good);
    }

    /// Hides a shown good or shows a hidden one.
    pub fn toggle(&mut self, good: usize) {
        if !self.goods.remove(&good) {
            self.goods.insert(good);
        }
    }

    pub fn show_all(&mut self) {
        self.goods.clear();
    }
}

/// # Track Hidden World
///
/// Keeps [HiddenGoods] tied to the current world. Runs before the lens
/// and frame read the set.
pub fn track_hidden_world(snapshot: Res<SimSnapshot>, mut hidden: ResMut<HiddenGoods>) {
    hidden.observe(&snapshot);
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

/// World units per natural-log unit (one decade is about 2.3 log units)
/// on the chart's fixed X axis (log rolling production or volume).
pub const CHART_UNITS_PER_LOG_X: f32 = 1.5;
/// World units per natural-log unit on the chart's fixed Y axis (log
/// rolling price).
pub const CHART_UNITS_PER_LOG_Y: f32 = 2.2;
/// Natural log of the activity placed at the chart origin on X.
pub const CHART_REF_LN_X: f64 = 4.0;
/// Natural log of the price placed at the chart origin on Y.
pub const CHART_REF_LN_Y: f64 = -1.5;

/// # Chart Anchor
///
/// The chart position of a quote on fixed, absolute log-scale axes:
/// X is log rolling production (rolling volume when nothing is made),
/// Y is log rolling price. The mapping does not depend on any other
/// good, so a good whose rolling price and activity are unchanged keeps
/// exactly the same chart position from day to day, and outliers simply
/// sit further out where the camera can pan to them.
pub fn chart_anchor(q: &GoodQuote) -> Vec3 {
    let lx = crate::boids::log_axis(chart_x_value(q.rolling_production, q.rolling_volume));
    let ly = crate::boids::log_axis(q.rolling_price);
    Vec3::new(
        CHART_UNITS_PER_LOG_X * (lx - CHART_REF_LN_X) as f32,
        CHART_UNITS_PER_LOG_Y * (ly - CHART_REF_LN_Y) as f32,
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
        self.sync_targets_hiding(snapshot, view, &std::collections::BTreeSet::new());
    }

    /// # Sync Targets Hiding
    ///
    /// Like [LensState::sync_targets_for], but goods in `hidden` are left
    /// out of the chart: their flocks are unlisted and their boids retire.
    /// Hidden goods are skipped before the [MAX_FLOCKS] cap, so hiding a
    /// good frees its slot for the next one.
    pub fn sync_targets_hiding(&mut self, snapshot: &SimSnapshot, view: LensGoodsView, hidden: &std::collections::BTreeSet<usize>) {
        let shown = view.quotes(snapshot);
        let quotes: Vec<&GoodQuote> = shown.iter().filter(|q| !hidden.contains(&q.good)).take(MAX_FLOCKS).collect();
        let owner: Vec<Option<usize>> = self.boids.iter().map(|b| self.flocks.get(b.flock).map(|f| f.good)).collect();
        let mut next: Vec<Flock> = Vec::new();
        for q in quotes {
            let target_anchor = chart_anchor(q);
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
        // Wound top, b, a so the face normal points outward (away from the
        // diamond's center); the reverse order faced inward and let the
        // front-culled ink outline paint the front faces black.
        positions.extend_from_slice(&[top, b, a]);
        indices.extend_from_slice(&[base, base + 1, base + 2]);
        let base = positions.len() as u32;
        positions.extend_from_slice(&[bottom, a, b]);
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
pub fn sync_flocks(
    snapshot: Res<SimSnapshot>,
    goods_view: Res<LensGoodsView>,
    hidden: Res<HiddenGoods>,
    mut lens: ResMut<LensState>,
    time: Res<Time>,
    blend: Res<crate::CameraBlend>,
) {
    // Boids are hidden with the lens; catch up on the first frame it shows.
    if blend.0 <= 0.5 {
        return;
    }
    let key = (snapshot.day, snapshot.example_name.clone());
    // A Goods/Auctions switch or a hide/show re-syncs even while paused.
    let fresh = lens.synced.as_ref() != Some(&key) || lens.synced_view != Some(*goods_view) || lens.synced_hidden != hidden.goods;
    if fresh {
        let replaced = lens
            .synced
            .as_ref()
            .is_some_and(|(day, world)| *world != snapshot.example_name || snapshot.day < *day);
        if replaced {
            lens.reset();
        }
        let first = lens.flocks.is_empty();
        lens.sync_targets_hiding(&snapshot, *goods_view, &hidden.goods);
        lens.synced_view = Some(*goods_view);
        lens.synced_hidden = hidden.goods.clone();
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
    blend: Res<crate::CameraBlend>,
) {
    // Every lens piece is hidden while the Home Hex is shown, so the
    // boids can rest until the lens is on screen again.
    if blend.0 <= 0.5 {
        return;
    }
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
        let want = if sel { Visibility::Inherited } else { Visibility::Hidden };
        for child in children.iter() {
            if let Ok(mut v) = outlines.get_mut(child)
                && *v != want
            {
                *v = want;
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
    mode: Res<State<crate::AppMode>>,
    view: Res<crate::View>,
    mut markers: Query<(&mut Transform, &mut Visibility), With<AnchorMarker>>,
) {
    let anchor = selected
        .0
        .and_then(|g| lens.slot_of(g))
        .filter(|&slot| lens.flocks[slot].listed)
        .map(|slot| lens.local_target(slot));
    // Sole owner of the marker's visibility (update_visibility skips
    // AnchorMarker), so it never flickers while nothing is selected.
    let lens_shown = *mode.get() == crate::AppMode::Playing && *view == crate::View::MarketLens && blend.0 > 0.5;
    for (mut tf, mut vis) in markers.iter_mut() {
        match anchor {
            Some(a) if lens_shown => {
                let want = LENS_ORIGIN + a + Vec3::new(0.0, 0.0, 1.6);
                if tf.translation != want {
                    tf.translation = want;
                }
                if *vis != Visibility::Inherited {
                    *vis = Visibility::Inherited;
                }
            }
            _ => {
                if *vis != Visibility::Hidden {
                    *vis = Visibility::Hidden;
                }
            }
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
        assert!(chart_anchor(&dear).y > chart_anchor(&cheap).y);
        assert!(chart_anchor(&big).x > chart_anchor(&cheap).x);
    }

    #[test]
    fn chart_position_is_fixed_regardless_of_other_goods() {
        let stable = quote(1, 0.5, 40.0);
        let before = chart_anchor(&stable);
        // Other goods jump 100x up or down, and an extreme outlier appears.
        let mut lens = LensState::default();
        let snap_a = SimSnapshot {
            day: 1,
            example_name: "Market Town".into(),
            top_goods: vec![stable.clone(), quote(2, 1.0, 10.0), quote(3, 2.0, 80.0)],
            ..default()
        };
        lens.sync_targets(&snap_a);
        let a = lens.flocks.iter().find(|f| f.good == 1).unwrap().target_anchor;
        let snap_b = SimSnapshot {
            day: 2,
            example_name: "Market Town".into(),
            top_goods: vec![stable.clone(), quote(2, 100.0, 0.1), quote(3, 0.02, 8000.0), quote(9, 1.0e6, 1.0e-6)],
            ..default()
        };
        lens.sync_targets(&snap_b);
        let b = lens.flocks.iter().find(|f| f.good == 1).unwrap().target_anchor;
        assert_eq!(a, b, "an unchanged good keeps its chart position");
        assert_eq!(before, b);
        // Same good alone gives the same position too.
        assert_eq!(chart_anchor(&stable), b);
        // Log scale: a  e-fold price rise moves Y by a fixed number of units.
        let up = quote(1, 0.5 * std::f64::consts::E, 40.0);
        assert!((chart_anchor(&up).y - b.y - CHART_UNITS_PER_LOG_Y).abs() < 1e-4);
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

#[cfg(test)]
mod mesh_winding_tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    /// Every triangle's geometric normal points away from the mesh center.
    fn assert_outward(name: &str, mesh: &Mesh) {
        let Some(VertexAttributeValues::Float32x3(pos)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("{name}: no positions") };
        let tris: Vec<[usize; 3]> = match mesh.indices() {
            Some(Indices::U32(ix)) => ix.chunks(3).map(|c| [c[0] as usize, c[1] as usize, c[2] as usize]).collect(),
            Some(Indices::U16(ix)) => ix.chunks(3).map(|c| [c[0] as usize, c[1] as usize, c[2] as usize]).collect(),
            None => (0..pos.len()).step_by(3).map(|i| [i, i + 1, i + 2]).collect(),
        };
        assert!(!tris.is_empty(), "{name}: no triangles");
        let normals = match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
            Some(VertexAttributeValues::Float32x3(n)) => Some(n.clone()),
            _ => None,
        };
        let mut bad = 0;
        for t in &tris {
            let v: Vec<Vec3> = t.iter().map(|&i| Vec3::from(pos[i])).collect();
            let n = (v[1] - v[0]).cross(v[2] - v[0]);
            let centroid = (v[0] + v[1] + v[2]) / 3.0;
            if n.dot(centroid) <= 0.0 {
                bad += 1;
            }
            if let Some(normals) = &normals {
                let stored = Vec3::from(normals[t[0]]);
                assert!(stored.dot(n) > 0.0, "{name}: stored normal disagrees with winding");
            }
        }
        assert_eq!(bad, 0, "{name}: {bad} of {} triangles face inward", tris.len());
    }

    #[test]
    fn custom_procedural_meshes_have_outward_winding() {
        assert_outward("diamond", &diamond_mesh());
        assert_outward("star", &star_mesh());
    }
}

#[cfg(test)]
mod hidden_goods_tests {
    use super::*;
    use crate::sim_bridge::MAX_CHART_GOODS;

    fn quote(good: usize) -> GoodQuote {
        GoodQuote {
            good,
            name: format!("good {good}"),
            price: 1.0,
            rolling_price: 1.0,
            volume: 10.0,
            rolling_volume: 10.0,
            rolling_production: 10.0,
            production: 10.0,
            ..default()
        }
    }

    fn listed_goods(lens: &LensState) -> Vec<usize> {
        let mut v: Vec<usize> = lens.flocks.iter().filter(|f| f.listed).map(|f| f.good).collect();
        v.sort();
        v
    }

    #[test]
    fn chart_cap_is_at_least_128_and_fits_every_market_town_good() {
        assert!(MAX_CHART_GOODS >= 128, "chart cap is {MAX_CHART_GOODS}");
        assert_eq!(MAX_FLOCKS, MAX_CHART_GOODS);
        for example in 0..crate::scenario::EXAMPLES.len() {
            let mut state = crate::scenario::load_example(example).unwrap();
            let mut prev: Option<SimSnapshot> = None;
            for _ in 0..30 {
                state.advance_turn();
                prev = Some(SimSnapshot::capture(&state, crate::scenario::EXAMPLES[example].name, prev.as_ref()));
            }
            let snap = prev.unwrap();
            println!("{}: {} market goods, {} auction goods", snap.example_name, snap.top_goods.len(), snap.auction_goods.len());
            assert!(snap.top_goods.len() <= MAX_CHART_GOODS, "{} market goods exceed the chart cap", snap.top_goods.len());
            assert!(snap.auction_goods.len() <= MAX_CHART_GOODS, "{} auction goods exceed the chart cap", snap.auction_goods.len());
            let mut lens = LensState::default();
            lens.sync_targets_for(&snap, LensGoodsView::Market);
            assert_eq!(listed_goods(&lens).len(), snap.top_goods.len(), "every market good gets a flock");
            lens.sync_targets_for(&snap, LensGoodsView::Auctions);
            assert_eq!(listed_goods(&lens).len(), snap.auction_goods.len(), "every auction good gets a flock");
        }
    }

    #[test]
    fn hidden_goods_leave_the_chart_in_both_views_and_return_when_shown() {
        let market: Vec<GoodQuote> = (1..=40).map(quote).collect();
        let auctions: Vec<GoodQuote> = (100..=103).map(quote).collect();
        let snap = SimSnapshot { day: 3, example_name: "Market Town".into(), top_goods: market, auction_goods: auctions, ..default() };
        let mut hidden = HiddenGoods::default();
        let mut lens = LensState::default();

        lens.sync_targets_hiding(&snap, LensGoodsView::Market, &hidden.goods);
        assert_eq!(listed_goods(&lens).len(), 40, "more than the old 32-good cap is drawn");

        hidden.hide(5);
        hidden.hide(101);
        lens.sync_targets_hiding(&snap, LensGoodsView::Market, &hidden.goods);
        let shown = listed_goods(&lens);
        assert_eq!(shown.len(), 39);
        assert!(!shown.contains(&5), "hidden good has no flock");
        // Still selectable in the detail bar: its quote is still in the snapshot.
        assert!(crate::lens_ui::quote_of(&snap, 5).is_some());

        lens.sync_targets_hiding(&snap, LensGoodsView::Auctions, &hidden.goods);
        let shown = listed_goods(&lens);
        assert_eq!(shown, vec![100, 102, 103], "hidden auction good has no flock");

        hidden.show(5);
        hidden.show(101);
        lens.sync_targets_hiding(&snap, LensGoodsView::Market, &hidden.goods);
        assert!(listed_goods(&lens).contains(&5), "shown again, the flock returns");
        hidden.hide(2);
        hidden.hide(3);
        hidden.show_all();
        lens.sync_targets_hiding(&snap, LensGoodsView::Auctions, &hidden.goods);
        assert_eq!(listed_goods(&lens), vec![100, 101, 102, 103]);
    }

    #[test]
    fn hiding_frees_a_chart_slot_past_the_cap() {
        let market: Vec<GoodQuote> = (1..=(MAX_CHART_GOODS as usize + 3)).map(quote).collect();
        let snap = SimSnapshot { day: 3, example_name: "Market Town".into(), top_goods: market, ..default() };
        let mut lens = LensState::default();
        lens.sync_targets_for(&snap, LensGoodsView::Market);
        assert_eq!(listed_goods(&lens).len(), MAX_CHART_GOODS);
        let hidden: std::collections::BTreeSet<usize> = [1].into_iter().collect();
        lens.sync_targets_hiding(&snap, LensGoodsView::Market, &hidden);
        let shown = listed_goods(&lens);
        assert_eq!(shown.len(), MAX_CHART_GOODS);
        assert!(!shown.contains(&1));
        assert!(shown.contains(&(MAX_CHART_GOODS + 1)), "the next good takes the freed slot");
    }
}
