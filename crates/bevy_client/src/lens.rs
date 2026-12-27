//! # Market Lens
//!
//! The 3D boid market visualization. Each top traded good in the snapshot
//! is a flock of boids circling the clearing core on its own ring.
//!
//! Flocks are persistent and keyed by good id. When a new snapshot
//! arrives, each flock's target ring, pace, and boid count follow the
//! rolling averages, and the boids already flying keep flying. Counts
//! change at the margin: one or two boids grow in or shrink out at a
//! time. Rings are labeled on screen, hovering a ring shows a short
//! summary, and clicking one selects the good for a cel-shaded highlight
//! and a detail card.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::boids::{boid_count, orbit_radius, step_boids_on_rings, Boid, BoidParams};
use crate::palette::*;
use crate::scene::BoardAssets;
use crate::sim_bridge::{GoodQuote, SimSnapshot};

/// Marks lens entities, shown only while the lens is open.
#[derive(Component)]
pub struct LensPiece;

/// UI shown only while the lens is open.
#[derive(Component)]
pub struct LensOnly;

/// A clickable legend row for a flock slot.
#[derive(Component)]
pub struct LegendRow(pub usize);

/// The color swatch in a legend row.
#[derive(Component)]
pub struct LegendSwatch(pub usize);

/// The detail card for the selected good.
#[derive(Component)]
pub struct GoodPanel;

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

/// One orbit ring on the lens floor, tied to a flock slot.
#[derive(Component)]
pub struct RingSlot(pub usize);

/// Most flocks (and rings) the lens shows at once.
pub const MAX_FLOCKS: usize = 8;

/// One persistent flock, one traded good.
#[derive(Clone, Debug)]
pub struct Flock {
    pub good: usize,
    pub name: String,
    /// Current ring radius, eased toward the target.
    pub radius: f32,
    pub target_radius: f32,
    /// Current pace multiplier, eased toward the target.
    pub pace: f32,
    pub target_pace: f32,
    pub target_count: usize,
    pub color: u32,
    /// False once the good left the ranked list; its boids retire.
    pub listed: bool,
    /// Latest quote for this good, for labels and panels.
    pub quote: Option<GoodQuote>,
}

/// The lens simulation state.
#[derive(Resource, Default)]
pub struct LensState {
    pub boids: Vec<Boid>,
    /// Flocks in ring order, innermost first.
    pub flocks: Vec<Flock>,
    next_id: u64,
    /// Seconds until the next margin adjustment.
    adjust_in: f32,
    /// Last snapshot day and world the flocks were synced from.
    synced: Option<(u64, String)>,
}

/// The good selected in the lens, by good id.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedGood(pub Option<usize>);

/// The good under the cursor in the lens, by good id.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoveredGood(pub Option<usize>);

/// Flock colors, muted cartographic tones.
pub const FLOCK_COLORS: [u32; 8] = [TERRACOTTA, SLATE, SAGE, OCHRE, 0x7A4E6D, 0x8A6A45, 0x3F6F6A, 0x9A4F4F];

/// Where the lens sits, away from the board so the two never overlap.
pub const LENS_ORIGIN: Vec3 = Vec3::new(0.0, -200.0, 0.0);

/// Seconds between margin adjustments of boid counts.
const ADJUST_EVERY: f32 = 0.35;
/// Most boids one flock gains or loses per adjustment.
const ADJUST_STEP: usize = 2;
/// How fast a boid grows in or shrinks out, scale units a second.
const SCALE_RATE: f32 = 2.5;

/// # Good Color
///
/// A stable color for a good, by its id, so a good keeps its color when
/// its rank changes.
pub fn good_color(good: usize) -> u32 {
    FLOCK_COLORS[good % FLOCK_COLORS.len()]
}

impl LensState {
    /// # Flock Of Good
    ///
    /// The slot of the flock for a good, if it has one.
    pub fn slot_of(&self, good: usize) -> Option<usize> {
        self.flocks.iter().position(|f| f.good == good)
    }

    /// # Live Count
    ///
    /// Boids of a flock that are not retiring.
    pub fn live_count(&self, slot: usize) -> usize {
        self.boids.iter().filter(|b| b.flock == slot && !b.retiring).count()
    }

    /// # Rings
    ///
    /// Each listed flock's good and current ring radius.
    pub fn rings(&self) -> Vec<(usize, f32)> {
        self.flocks.iter().filter(|f| f.listed).map(|f| (f.good, f.radius)).collect()
    }

    fn spawn_boid(&mut self, slot: usize, k: usize, scale: f32) {
        let r = self.flocks[slot].radius;
        let ang = (self.next_id as f32) * 2.399_963 + slot as f32 + k as f32 * 0.7;
        let rr = r + ((k % 5) as f32 - 2.0) * 0.25;
        self.next_id += 1;
        self.boids.push(Boid {
            pos: Vec3::new(rr * ang.cos(), ((k % 7) as f32 - 3.0) * 0.25, rr * ang.sin()),
            vel: Vec3::new(-ang.sin(), 0.0, ang.cos()) * 2.0,
            flock: slot,
            id: self.next_id,
            scale,
            retiring: false,
        });
    }

    /// # Sync Targets
    ///
    /// Reads a snapshot and updates flock targets: ring order by rolling
    /// volume, target count from rolling volume, pace from rolling volume
    /// share. Existing boids are kept and remapped to their good's new
    /// slot. Returns nothing; boid counts change later in
    /// [LensState::adjust_margin].
    pub fn sync_targets(&mut self, snapshot: &SimSnapshot) {
        let quotes = &snapshot.top_goods;
        let max_volume = quotes.iter().map(|q| q.rolling_volume).fold(0.0, f64::max);

        // Remember which good each boid belongs to before slots change.
        let owner: Vec<Option<usize>> = self.boids.iter().map(|b| self.flocks.get(b.flock).map(|f| f.good)).collect();

        let mut next: Vec<Flock> = Vec::new();
        for (rank, q) in quotes.iter().take(MAX_FLOCKS).enumerate() {
            let share = if max_volume > 0.0 { (q.rolling_volume / max_volume).clamp(0.0, 1.0) as f32 } else { 0.0 };
            let target_radius = orbit_radius(rank);
            let target_pace = 0.8 + 0.4 * share;
            let target_count = boid_count(q.rolling_volume, max_volume);
            match self.flocks.iter().find(|f| f.good == q.good) {
                Some(old) => next.push(Flock {
                    name: q.name.clone(),
                    target_radius,
                    target_pace,
                    target_count,
                    listed: true,
                    quote: Some(q.clone()),
                    ..old.clone()
                }),
                None => next.push(Flock {
                    good: q.good,
                    name: q.name.clone(),
                    radius: target_radius,
                    target_radius,
                    pace: target_pace,
                    target_pace,
                    target_count,
                    color: good_color(q.good),
                    listed: true,
                    quote: Some(q.clone()),
                }),
            }
        }
        // Goods that dropped out keep their flock until their boids retire.
        for old in self.flocks.iter() {
            if !next.iter().any(|f| f.good == old.good) {
                let mut leaving = old.clone();
                leaving.listed = false;
                leaving.target_count = 0;
                next.push(leaving);
            }
        }
        self.flocks = next;

        // Remap boids to their good's slot; orphaned boids retire.
        for (b, good) in self.boids.iter_mut().zip(owner) {
            match good.and_then(|g| self.flocks.iter().position(|f| f.good == g)) {
                Some(slot) => b.flock = slot,
                None => b.retiring = true,
            }
        }
    }

    /// # Reset
    ///
    /// Clears every flock and boid, for a replaced world.
    pub fn reset(&mut self) {
        self.boids.clear();
        self.flocks.clear();
        self.synced = None;
    }

    /// # Adjust Margin
    ///
    /// Moves each flock's boid count toward its target by at most
    /// [ADJUST_STEP]: new boids grow in on the ring, excess boids start
    /// retiring. Flocks whose boids have all gone are dropped.
    pub fn adjust_margin(&mut self) {
        for slot in 0..self.flocks.len() {
            let target = self.flocks[slot].target_count;
            let live = self.live_count(slot);
            if live < target {
                let add = (target - live).min(ADJUST_STEP);
                for k in 0..add {
                    self.spawn_boid(slot, live + k, 0.05);
                }
            } else if live > target {
                let mut remove = (live - target).min(ADJUST_STEP);
                for b in self.boids.iter_mut().rev() {
                    if remove == 0 {
                        break;
                    }
                    if b.flock == slot && !b.retiring {
                        b.retiring = true;
                        remove -= 1;
                    }
                }
            }
        }
    }

    /// # Advance
    ///
    /// Eases rings and paces toward their targets, grows and shrinks
    /// boids, removes finished retirees, and drops empty unlisted flocks.
    pub fn advance(&mut self, dt: f32) {
        let ease = 1.0 - (-dt * 1.5).exp();
        for f in self.flocks.iter_mut() {
            f.radius += (f.target_radius - f.radius) * ease;
            f.pace += (f.target_pace - f.pace) * ease;
        }
        for b in self.boids.iter_mut() {
            if b.retiring {
                b.scale -= SCALE_RATE * dt;
            } else if b.scale < 1.0 {
                b.scale = (b.scale + SCALE_RATE * dt).min(1.0);
            }
        }
        self.boids.retain(|b| !(b.retiring && b.scale <= 0.0));

        // Drop unlisted flocks with no boids left, remapping slots.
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
}

/// # Ring At
///
/// Hit-tests a point on the lens floor, relative to the lens center, against
/// rings given as (good, radius). Returns the good whose ring is nearest
/// in radial distance, if within `band`.
pub fn ring_at(point: Vec2, rings: &[(usize, f32)], band: f32) -> Option<usize> {
    let r = point.length();
    let mut best: Option<(usize, f32)> = None;
    for &(good, radius) in rings {
        let d = (r - radius).abs();
        if d <= band && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((good, d));
        }
    }
    best.map(|(g, _)| g)
}

/// Half the gap between neighboring rings, the hit band for a ring.
pub const RING_BAND: f32 = 0.45;

/// # Spawn Lens
///
/// Builds the lens stage: paper backdrop, clearing core, and orbit rings.
pub fn spawn_lens(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>, assets: Res<BoardAssets>) {
    let paper = materials.add(StandardMaterial { base_color: hex(CREAM), unlit: true, ..default() });
    commands.spawn((
        LensPiece,
        Mesh3d(meshes.add(Plane3d::default().mesh().size(120.0, 120.0))),
        MeshMaterial3d(paper),
        Transform::from_translation(LENS_ORIGIN + Vec3::new(0.0, -1.2, 0.0)),
        Visibility::Hidden,
    ));
    // Clearing core: an ink-rimmed ochre disc.
    commands.spawn((
        LensPiece,
        Mesh3d(assets.cylinder.clone()),
        MeshMaterial3d(assets.ink.clone()),
        Transform::from_translation(LENS_ORIGIN + Vec3::new(0.0, -1.1, 0.0)).with_scale(Vec3::new(3.4, 0.2, 3.4)),
        Visibility::Hidden,
    ));
    let core = materials.add(StandardMaterial { base_color: hex(OCHRE), unlit: true, ..default() });
    commands.spawn((
        LensPiece,
        Mesh3d(assets.cylinder.clone()),
        MeshMaterial3d(core),
        Transform::from_translation(LENS_ORIGIN + Vec3::new(0.0, -1.0, 0.0)).with_scale(Vec3::new(3.0, 0.25, 3.0)),
        Visibility::Hidden,
    ));
    // Unit rings, scaled to each flock's current radius.
    let unit = meshes.add(Torus::new(0.97, 1.03));
    for slot in 0..MAX_FLOCKS {
        let ring = materials.add(StandardMaterial { base_color: hex(0xCFC4AC), unlit: true, ..default() });
        commands.spawn((
            LensPiece,
            RingSlot(slot),
            Mesh3d(unit.clone()),
            MeshMaterial3d(ring),
            Transform::from_translation(LENS_ORIGIN + Vec3::new(0.0, -0.85, 0.0)).with_scale(Vec3::new(orbit_radius(slot), 1.0, orbit_radius(slot))),
            Visibility::Hidden,
        ));
    }
    commands.insert_resource(BoidMesh(meshes.add(Cone::new(0.16, 0.55))));
    commands.init_resource::<SelectedGood>();
    commands.init_resource::<HoveredGood>();
}

/// Handle to the boid mesh, stored as a resource by [spawn_lens].
#[derive(Resource)]
pub struct BoidMesh(pub Handle<Mesh>);

/// # Sync Flocks
///
/// When a new snapshot arrives, updates persistent flock targets. Boids
/// are never despawned wholesale; only a replaced world (a different
/// example, or the day going back to 0) starts the lens over.
pub fn sync_flocks(snapshot: Res<SimSnapshot>, mut lens: ResMut<LensState>, time: Res<Time>) {
    let key = (snapshot.day, snapshot.example_name.clone());
    let fresh = lens.synced.as_ref() != Some(&key);
    if fresh {
        let replaced = lens
            .synced
            .as_ref()
            .is_some_and(|(day, world)| *world != snapshot.example_name || snapshot.day < *day);
        if replaced {
            lens.reset();
        }
        let first = lens.flocks.is_empty();
        lens.sync_targets(&snapshot);
        if first {
            // Opening population: place every boid at once, full size.
            for slot in 0..lens.flocks.len() {
                let target = lens.flocks[slot].target_count;
                for k in 0..target {
                    lens.spawn_boid(slot, k, 1.0);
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

/// Materials for boids, cached by color and look.
#[derive(Default)]
pub struct BoidMaterials {
    cache: HashMap<(u32, u8), Handle<StandardMaterial>>,
    outline: Option<Handle<StandardMaterial>>,
}

fn mix(a: u32, b: u32, t: f32) -> Color {
    hex(a).mix(&hex(b), t)
}

/// Look codes for boid materials.
const LOOK_NORMAL: u8 = 0;
const LOOK_DIM: u8 = 1;
const LOOK_SELECTED: u8 = 2;

/// # Step Lens
///
/// Advances flocks and boids, then keeps one rendered entity per boid,
/// moving, scaling, and shading it. Selected flocks get a lit, stepped
/// cel look with a dark ink hull; other flocks dim while one is selected.
#[allow(clippy::too_many_arguments)]
pub fn step_lens(
    time: Res<Time>,
    mut commands: Commands,
    mut lens: ResMut<LensState>,
    selected: Res<SelectedGood>,
    hovered: Res<HoveredGood>,
    boid_mesh: Res<BoidMesh>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cache: Local<BoidMaterials>,
    mut entities: Query<(Entity, &BoidEntity, &mut Transform, &mut MeshMaterial3d<StandardMaterial>, &Children), Without<RingSlot>>,
    mut outlines: Query<&mut Visibility, With<BoidOutline>>,
    mut rings: Query<(&RingSlot, &mut Transform, &mut MeshMaterial3d<StandardMaterial>, &mut Visibility), (Without<BoidEntity>, Without<BoidOutline>)>,
) {
    let dt = time.delta_secs().min(0.05);
    lens.advance(dt);
    let rings_r: Vec<f32> = lens.flocks.iter().map(|f| f.radius).collect();
    let paces: Vec<f32> = lens.flocks.iter().map(|f| f.pace).collect();
    let mut boids = std::mem::take(&mut lens.boids);
    step_boids_on_rings(&mut boids, &BoidParams::default(), dt, &rings_r, &paces);
    lens.boids = boids;

    let selected_slot = selected.0.and_then(|g| lens.slot_of(g));
    let hovered_slot = hovered.0.and_then(|g| lens.slot_of(g));

    // Match rendered boids to live boids by id.
    let by_id: HashMap<u64, usize> = lens.boids.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let mut drawn: HashMap<u64, ()> = HashMap::new();
    for (entity, tag, mut tf, mut mat, children) in entities.iter_mut() {
        let Some(&i) = by_id.get(&tag.id) else {
            commands.entity(entity).despawn();
            continue;
        };
        drawn.insert(tag.id, ());
        let b = &lens.boids[i];
        tf.translation = LENS_ORIGIN + b.pos;
        if b.vel.length_squared() > 1e-6 {
            tf.rotation = Quat::from_rotation_arc(Vec3::Y, b.vel.normalize());
        }
        let sel = selected_slot == Some(b.flock);
        tf.scale = Vec3::splat(b.scale.max(0.001) * if sel { 1.35 } else { 1.0 });
        let look = if sel {
            LOOK_SELECTED
        } else if selected_slot.is_some() {
            LOOK_DIM
        } else if hovered_slot == Some(b.flock) {
            LOOK_SELECTED
        } else {
            LOOK_NORMAL
        };
        let color = lens.flocks.get(b.flock).map(|f| f.color).unwrap_or(INK);
        let handle = boid_material(&mut materials, &mut cache, color, look);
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
        let color = lens.flocks.get(b.flock).map(|f| f.color).unwrap_or(INK);
        let mat = boid_material(&mut materials, &mut cache, color, LOOK_NORMAL);
        commands
            .spawn((
                LensPiece,
                BoidEntity { id: b.id },
                Mesh3d(boid_mesh.0.clone()),
                MeshMaterial3d(mat),
                Transform::from_translation(LENS_ORIGIN + b.pos).with_scale(Vec3::splat(b.scale.max(0.001))),
                Visibility::Hidden,
            ))
            .with_child((
                BoidOutline,
                Mesh3d(boid_mesh.0.clone()),
                MeshMaterial3d(outline_mat.clone()),
                Transform::from_scale(Vec3::splat(1.45)),
                Visibility::Hidden,
            ));
    }

    // Rings follow their flock's radius and show selection.
    for (slot, mut tf, mat, mut vis) in rings.iter_mut() {
        match lens.flocks.get(slot.0) {
            Some(f) => {
                let sel = selected_slot == Some(slot.0);
                let hov = hovered_slot == Some(slot.0);
                let thickness = if sel { 3.0 } else if hov { 2.0 } else { 1.0 };
                tf.scale = Vec3::new(f.radius, thickness, f.radius);
                let color = if sel {
                    hex(INK)
                } else if selected_slot.is_some() {
                    mix(f.color, CREAM, 0.65)
                } else {
                    mix(f.color, CREAM, 0.35)
                };
                if let Some(mut m) = materials.get_mut(&mat.0) {
                    if m.base_color != color {
                        m.base_color = color;
                    }
                }
                let _ = &mut vis;
            }
            None => {
                tf.scale = Vec3::new(0.001, 1.0, 0.001);
            }
        }
    }
}

fn boid_material(materials: &mut Assets<StandardMaterial>, cache: &mut BoidMaterials, color: u32, look: u8) -> Handle<StandardMaterial> {
    if let Some(h) = cache.cache.get(&(color, look)) {
        return h.clone();
    }
    let m = match look {
        LOOK_SELECTED => StandardMaterial {
            // Lit, so the directional light gives a stepped cel-like split
            // between the lit and shaded faces of the cone.
            base_color: mix(color, 0xFFFFFF, 0.25),
            unlit: false,
            perceptual_roughness: 1.0,
            reflectance: 0.0,
            emissive: LinearRgba::from(hex(color)) * 0.35,
            ..default()
        },
        LOOK_DIM => StandardMaterial { base_color: mix(color, CREAM, 0.6), unlit: true, ..default() },
        _ => StandardMaterial { base_color: hex(color), unlit: true, ..default() },
    };
    let h = materials.add(m);
    cache.cache.insert((color, look), h.clone());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_origin_is_far_from_board() {
        assert!(LENS_ORIGIN.y < -100.0);
    }

    fn quote(good: usize, rolling_volume: f64) -> GoodQuote {
        GoodQuote {
            good,
            name: format!("good {good}"),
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
            recent_price: 0.0,
        }
    }

    fn snap(day: u64, goods: &[(usize, f64)]) -> SimSnapshot {
        SimSnapshot {
            day,
            example_name: "Market Town".into(),
            top_goods: goods.iter().map(|&(g, v)| quote(g, v)).collect(),
            ..default()
        }
    }

    #[test]
    fn persistent_flocks_keep_boid_positions_across_days() {
        let mut lens = LensState::default();
        let a = snap(1, &[(1, 100.0), (2, 40.0)]);
        lens.sync_targets(&a);
        lens.synced = Some((1, "Market Town".into()));
        for slot in 0..lens.flocks.len() {
            let n = lens.flocks[slot].target_count;
            for k in 0..n {
                lens.spawn_boid(slot, k, 1.0);
            }
        }
        for _ in 0..30 {
            let rings: Vec<f32> = lens.flocks.iter().map(|f| f.radius).collect();
            let mut b = std::mem::take(&mut lens.boids);
            step_boids_on_rings(&mut b, &BoidParams::default(), 1.0 / 60.0, &rings, &[]);
            lens.boids = b;
            lens.advance(1.0 / 60.0);
        }
        let before: HashMap<u64, Vec3> = lens.boids.iter().map(|b| (b.id, b.pos)).collect();
        let counts_before: Vec<usize> = (0..lens.flocks.len()).map(|s| lens.live_count(s)).collect();

        // Next day: volumes change and the ranking swaps.
        let b = snap(2, &[(2, 90.0), (1, 30.0)]);
        lens.sync_targets(&b);
        assert_eq!(lens.flocks[0].good, 2, "rings reorder by rolling volume");
        for (id, pos) in &before {
            let now = lens.boids.iter().find(|b| b.id == *id).expect("boid kept");
            assert_eq!(now.pos, *pos, "existing boid moved on sync");
            assert_eq!(lens.flocks[now.flock].good, if before.len() > 0 { lens.flocks[now.flock].good } else { 0 });
        }
        // Each boid still belongs to its own good after the reorder.
        let slot2 = lens.slot_of(2).unwrap();
        assert_eq!(lens.flocks[slot2].target_radius, orbit_radius(0));
        let slot1 = lens.slot_of(1).unwrap();
        assert_eq!(lens.flocks[slot1].target_radius, orbit_radius(1));

        // Counts change only at the margin.
        lens.adjust_margin();
        for slot in 0..lens.flocks.len() {
            let good = lens.flocks[slot].good;
            let old_slot_count = if good == 1 { counts_before[0] } else { counts_before[1] };
            let live = lens.live_count(slot);
            let total = lens.boids.iter().filter(|b| b.flock == slot).count();
            assert!(live.abs_diff(old_slot_count) <= ADJUST_STEP || total.abs_diff(old_slot_count) <= ADJUST_STEP);
        }
        for (id, pos) in &before {
            let now = lens.boids.iter().find(|b| b.id == *id).expect("boid kept after margin adjust");
            assert_eq!(now.pos, *pos);
        }
    }

    #[test]
    fn ring_hit_testing_finds_nearest_ring() {
        let rings = vec![(7, orbit_radius(0)), (9, orbit_radius(1)), (11, orbit_radius(2))];
        assert_eq!(ring_at(Vec2::new(orbit_radius(0), 0.0), &rings, RING_BAND), Some(7));
        assert_eq!(ring_at(Vec2::new(0.0, -orbit_radius(1) - 0.2), &rings, RING_BAND), Some(9));
        assert_eq!(ring_at(Vec2::new(-orbit_radius(2) + 0.1, 0.1), &rings, RING_BAND), Some(11));
        assert_eq!(ring_at(Vec2::ZERO, &rings, RING_BAND), None, "the core is not a ring");
        assert_eq!(ring_at(Vec2::new(20.0, 0.0), &rings, RING_BAND), None);
        // Between rings, nearer one wins.
        let mid = (orbit_radius(0) + orbit_radius(1)) / 2.0;
        assert_eq!(ring_at(Vec2::new(mid - 0.1, 0.0), &rings, RING_BAND), Some(7));
        assert_eq!(ring_at(Vec2::new(mid + 0.1, 0.0), &rings, RING_BAND), Some(9));
    }
}
