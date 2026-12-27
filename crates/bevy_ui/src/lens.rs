//! # Market Lens
//!
//! The 3D boid market visualization. Each top traded good in the snapshot
//! is a flock of flat-shaded boids circling the clearing core. Flock
//! sizes follow live volumes.

use bevy::prelude::*;

use crate::boids::{boid_count, orbit_radius, step_boids, Boid, BoidParams};
use crate::palette::*;
use crate::scene::BoardAssets;
use crate::sim_bridge::SimSnapshot;

/// Marks lens entities, shown only while the lens is open.
#[derive(Component)]
pub struct LensPiece;

/// A rendered boid tied to its index in [LensState::boids].
#[derive(Component)]
pub struct BoidEntity {
    pub index: usize,
}

/// The lens simulation state.
#[derive(Resource, Default)]
pub struct LensState {
    pub boids: Vec<Boid>,
    /// Good ids, one per flock, in flock order.
    pub goods: Vec<usize>,
    pub names: Vec<String>,
}

/// Flock colors, muted cartographic tones.
pub const FLOCK_COLORS: [u32; 8] = [TERRACOTTA, SLATE, SAGE, OCHRE, 0x7A4E6D, 0x8A6A45, 0x3F6F6A, 0x9A4F4F];

/// Where the lens sits, away from the board so the two never overlap.
pub const LENS_ORIGIN: Vec3 = Vec3::new(0.0, -200.0, 0.0);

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
    for flock in 0..6 {
        let r = orbit_radius(flock);
        let ring = materials.add(StandardMaterial { base_color: hex(0xCFC4AC), unlit: true, ..default() });
        commands.spawn((
            LensPiece,
            Mesh3d(meshes.add(Torus::new(r - 0.03, r + 0.03))),
            MeshMaterial3d(ring),
            Transform::from_translation(LENS_ORIGIN + Vec3::new(0.0, -0.85, 0.0)),
            Visibility::Hidden,
        ));
    }
    commands.insert_resource(BoidMesh(meshes.add(Cone::new(0.16, 0.55))));
}

/// Handle to the boid mesh, stored as a resource by [spawn_lens].
#[derive(Resource)]
pub struct BoidMesh(pub Handle<Mesh>);

/// # Sync Flocks
///
/// Rebuilds the boids when the set of top goods or their counts change.
pub fn sync_flocks(
    mut commands: Commands,
    snapshot: Res<SimSnapshot>,
    mut lens: ResMut<LensState>,
    boid_mesh: Res<BoidMesh>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    existing: Query<Entity, With<BoidEntity>>,
    mut cache: Local<Vec<(u32, Handle<StandardMaterial>)>>,
) {
    let goods: Vec<usize> = snapshot.top_goods.iter().map(|q| q.good).collect();
    let max_volume = snapshot.top_goods.iter().map(|q| q.volume).fold(0.0, f64::max);
    let counts: Vec<usize> = snapshot.top_goods.iter().map(|q| boid_count(q.volume, max_volume)).collect();
    let current: Vec<usize> = lens.goods.iter().map(|g| lens.boids.iter().filter(|b| snapshot.top_goods.iter().position(|q| q.good == *g) == Some(b.flock)).count()).collect();
    if goods == lens.goods && counts == current {
        return;
    }
    for e in existing.iter() {
        commands.entity(e).despawn();
    }
    let mut boids = Vec::new();
    for (flock, count) in counts.iter().enumerate() {
        let r = orbit_radius(flock);
        for k in 0..*count {
            let ang = k as f32 * 2.399_963 + flock as f32;
            let rr = r + ((k % 5) as f32 - 2.0) * 0.25;
            let index = boids.len();
            boids.push(Boid {
                pos: Vec3::new(rr * ang.cos(), ((k % 7) as f32 - 3.0) * 0.25, rr * ang.sin()),
                vel: Vec3::new(-ang.sin(), 0.0, ang.cos()) * 2.0,
                flock,
            });
            let rgb = FLOCK_COLORS[flock % FLOCK_COLORS.len()];
            let mat = if let Some((_, h)) = cache.iter().find(|(c, _)| *c == rgb) {
                h.clone()
            } else {
                let h = materials.add(StandardMaterial { base_color: hex(rgb), unlit: true, ..default() });
                cache.push((rgb, h.clone()));
                h
            };
            let b = &boids[index];
            commands.spawn((
                LensPiece,
                BoidEntity { index },
                Mesh3d(boid_mesh.0.clone()),
                MeshMaterial3d(mat),
                Transform::from_translation(LENS_ORIGIN + b.pos),
                Visibility::Hidden,
            ));
        }
    }
    lens.boids = boids;
    lens.goods = goods;
    lens.names = snapshot.top_goods.iter().map(|q| q.name.clone()).collect();
}

/// # Step Lens
///
/// Runs the flocking step and moves each rendered boid, pointing it along
/// its velocity.
pub fn step_lens(time: Res<Time>, mut lens: ResMut<LensState>, mut q: Query<(&BoidEntity, &mut Transform)>) {
    let dt = time.delta_secs().min(0.05);
    step_boids(&mut lens.boids, &BoidParams::default(), dt);
    for (b, mut t) in q.iter_mut() {
        if let Some(boid) = lens.boids.get(b.index) {
            t.translation = LENS_ORIGIN + boid.pos;
            if boid.vel.length_squared() > 1e-6 {
                // The cone points up; turn it to face the velocity.
                t.rotation = Quat::from_rotation_arc(Vec3::Y, boid.vel.normalize());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_origin_is_far_from_board() {
        assert!(LENS_ORIGIN.y < -100.0);
    }
}
