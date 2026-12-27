//! # Home Hex Scene
//!
//! Procedural cartographic board: paper ground, ink-edged point-up core
//! hex, the five core sectors, and the outer Harbor, Extraction, and
//! Agriculture. Every piece is a plain mesh with a flat unlit print color
//! and a dark ink copy behind it as the outline. No image assets.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use crate::hex::{hex_vertices, sector_center, HEX_RADIUS, MARKET_RADIUS};
use crate::palette::*;
use crate::sim_bridge::Sector;

/// Marks everything that belongs to the Home Hex board.
#[derive(Component)]
pub struct BoardPiece;

/// A print-colored piece whose material follows the mood.
#[derive(Component, Clone, Copy)]
pub struct PrintColor(pub u32);

/// The selection outline drawn around the selected sector.
#[derive(Component)]
pub struct SelectionRing;

/// A rising smoke puff over the firms.
#[derive(Component)]
pub struct SmokePuff {
    pub origin: Vec3,
    pub phase: f32,
    pub speed: f32,
}

/// A merchant ship gliding across the harbor.
#[derive(Component)]
pub struct Ship {
    pub lane: f32,
    pub offset: f32,
    pub speed: f32,
    pub dir: f32,
}

/// A small townsperson or cart moving inside a sector.
#[derive(Component)]
pub struct TownMotion {
    pub center: Vec3,
    pub radius: f32,
    pub phase: f32,
    pub speed: f32,
}

/// The rotating sails of the agriculture windmill.
#[derive(Component)]
pub struct WindmillSail {
    pub speed: f32,
}

/// A flow bead travelling a smoothed path between two sectors.
#[derive(Component)]
pub struct FlowBead {
    pub from: Vec2,
    pub to: Vec2,
    pub bend: f32,
    pub t: f32,
    pub speed: f32,
}

/// Shared mesh and material handles for the board.
#[derive(Resource)]
pub struct BoardAssets {
    pub cube: Handle<Mesh>,
    pub cylinder: Handle<Mesh>,
    pub cone: Handle<Mesh>,
    pub sphere: Handle<Mesh>,
    pub ink: Handle<StandardMaterial>,
    pub prints: Vec<(u32, Handle<StandardMaterial>)>,
}

impl BoardAssets {
    /// # Print
    ///
    /// The flat material for a print color, made on first use.
    pub fn print(&mut self, materials: &mut Assets<StandardMaterial>, rgb: u32) -> Handle<StandardMaterial> {
        if let Some((_, h)) = self.prints.iter().find(|(c, _)| *c == rgb) {
            return h.clone();
        }
        let h = materials.add(StandardMaterial {
            base_color: hex(rgb),
            unlit: true,
            perceptual_roughness: 1.0,
            ..default()
        });
        self.prints.push((rgb, h.clone()));
        h
    }
}

/// # Hex Prism Mesh
///
/// A point-up hexagonal prism of radius r and the given height, centered
/// on the origin.
pub fn hex_prism(r: f32, height: f32) -> Mesh {
    let v = hex_vertices(r);
    let hy = height / 2.0;
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();

    // Top and bottom fans.
    for (y, ny) in [(hy, 1.0f32), (-hy, -1.0f32)] {
        let base = positions.len() as u32;
        positions.push([0.0, y, 0.0]);
        normals.push([0.0, ny, 0.0]);
        for p in v.iter() {
            positions.push([p.x, y, p.y]);
            normals.push([0.0, ny, 0.0]);
        }
        for i in 0..6u32 {
            let a = base + 1 + i;
            let b = base + 1 + (i + 1) % 6;
            if ny > 0.0 {
                indices.extend_from_slice(&[base, b, a]);
            } else {
                indices.extend_from_slice(&[base, a, b]);
            }
        }
    }
    // Sides.
    for i in 0..6 {
        let a = v[i];
        let b = v[(i + 1) % 6];
        let mid = (a + b) / 2.0;
        let n = mid.normalize_or_zero();
        let base = positions.len() as u32;
        for p in [[a.x, -hy, a.y], [b.x, -hy, b.y], [b.x, hy, b.y], [a.x, hy, a.y]] {
            positions.push(p);
            normals.push([n.x, 0.0, n.y]);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_indices(Indices::U32(indices))
}

/// Spawns one mesh with an ink outline copy slightly larger behind it.
#[allow(clippy::too_many_arguments)]
fn inked(
    commands: &mut Commands,
    assets: &mut BoardAssets,
    materials: &mut Assets<StandardMaterial>,
    meshes: &mut Assets<Mesh>,
    mesh: Handle<Mesh>,
    color: u32,
    transform: Transform,
    outline: f32,
) -> Entity {
    let _ = meshes;
    let mat = assets.print(materials, color);
    let e = commands
        .spawn((BoardPiece, PrintColor(color), Mesh3d(mesh.clone()), MeshMaterial3d(mat), transform))
        .id();
    if outline > 0.0 {
        // Grow only the footprint, and keep the ink copy shorter and lower so
        // it rims the piece instead of covering its top.
        let mut t = transform;
        t.scale.x *= 1.0 + outline;
        t.scale.z *= 1.0 + outline;
        t.scale.y *= 0.9;
        t.translation.y -= 0.03;
        commands.spawn((BoardPiece, Mesh3d(mesh), MeshMaterial3d(assets.ink.clone()), t));
    }
    e
}

/// # Spawn Board
///
/// Builds the whole Home Hex board.
pub fn spawn_board(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let ink = materials.add(StandardMaterial { base_color: hex(INK), unlit: true, ..default() });
    let mut assets = BoardAssets {
        cube: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        cylinder: meshes.add(Cylinder::new(0.5, 1.0)),
        cone: meshes.add(Cone::new(0.5, 1.0)),
        sphere: meshes.add(Sphere::new(0.5)),
        ink,
        prints: Vec::new(),
    };
    let hex_mesh = meshes.add(hex_prism(1.0, 1.0));

    // Paper ground and the ink rim under the core hex.
    let ground = assets.print(&mut materials, PAPER_SHADE);
    commands.spawn((
        BoardPiece,
        PrintColor(PAPER_SHADE),
        Mesh3d(meshes.add(Plane3d::default().mesh().size(90.0, 70.0))),
        MeshMaterial3d(ground),
        Transform::from_xyz(0.0, -0.35, 0.0),
    ));
    // Crisp double-rule ink border: outer ink, paper gap, inner ink, paper core.
    for (radius, y, ink_rule) in [
        (HEX_RADIUS + 0.62, -0.24, true),
        (HEX_RADIUS + 0.42, -0.20, false),
        (HEX_RADIUS + 0.22, -0.16, true),
    ] {
        let mat = if ink_rule { assets.ink.clone() } else { assets.print(&mut materials, PAPER_SHADE) };
        let mut e = commands.spawn((
            BoardPiece,
            Mesh3d(hex_mesh.clone()),
            MeshMaterial3d(mat),
            Transform::from_xyz(0.0, y, 0.0).with_scale(Vec3::new(radius, 0.3, radius)),
        ));
        if !ink_rule {
            e.insert(PrintColor(PAPER_SHADE));
        }
    }
    let core = assets.print(&mut materials, CREAM);
    commands.spawn((
        BoardPiece,
        PrintColor(CREAM),
        Mesh3d(hex_mesh.clone()),
        MeshMaterial3d(core),
        Transform::from_xyz(0.0, -0.1, 0.0).with_scale(Vec3::new(HEX_RADIUS, 0.3, HEX_RADIUS)),
    ));

    spawn_sector_plinths(&mut commands, &mut assets, &mut materials, &hex_mesh);
    spawn_coast(&mut commands, &mut assets, &mut materials);
    spawn_roads(&mut commands, &mut assets);

    // Ink sector dividers from the market edge to the rim.
    for deg in [45.0f32, 135.0, 225.0, 315.0] {
        let a = deg.to_radians();
        let dir = Vec2::new(a.sin(), -a.cos());
        let inner = MARKET_RADIUS + 0.1;
        let outer = HEX_RADIUS * 0.97;
        let mid = dir * (inner + outer) / 2.0;
        commands.spawn((
            BoardPiece,
            Mesh3d(assets.cube.clone()),
            MeshMaterial3d(assets.ink.clone()),
            Transform::from_xyz(mid.x, 0.07, mid.y)
                .with_rotation(Quat::from_rotation_y(-a))
                .with_scale(Vec3::new(0.07, 0.02, outer - inner)),
        ));
    }

    spawn_government(&mut commands, &mut assets, &mut materials);
    spawn_firms(&mut commands, &mut assets, &mut materials);
    spawn_pops(&mut commands, &mut assets, &mut materials);
    spawn_market(&mut commands, &mut assets, &mut materials, &hex_mesh);
    spawn_player(&mut commands, &mut assets, &mut materials);
    spawn_harbor(&mut commands, &mut assets, &mut materials, &mut meshes);
    spawn_extraction(&mut commands, &mut assets, &mut materials);
    spawn_agriculture(&mut commands, &mut assets, &mut materials);
    spawn_flows(&mut commands, &mut assets, &mut materials);

    // Selection ring, hidden until a sector is picked.
    let ring = assets.print(&mut materials, TERRACOTTA);
    commands.spawn((
        SelectionRing,
        BoardPiece,
        Mesh3d(meshes.add(Torus::new(1.25, 1.45))),
        MeshMaterial3d(ring),
        Transform::from_xyz(0.0, 0.1, 0.0),
        Visibility::Hidden,
    ));

    commands.insert_resource(assets);
}

fn spawn_government(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Government);
    let z = c.y - 0.2;
    // Stepped civic plinth.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), PAPER_SHADE, Transform::from_xyz(c.x, 0.16, z).with_scale(Vec3::new(5.6, 0.16, 3.2)), 0.04);
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), CREAM, Transform::from_xyz(c.x, 0.30, z).with_scale(Vec3::new(4.8, 0.14, 2.6)), 0.03);
    // Central domed hall.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), SLATE, Transform::from_xyz(c.x, 0.95, z).with_scale(Vec3::new(2.4, 1.15, 1.7)), 0.06);
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), CREAM, Transform::from_xyz(c.x, 1.62, z).with_scale(Vec3::new(1.55, 0.28, 1.55)), 0.06);
    inked(commands, a, m, &mut Assets::default(), a.sphere.clone(), OCHRE, Transform::from_xyz(c.x, 1.95, z).with_scale(Vec3::new(1.5, 1.05, 1.5)), 0.05);
    // Colonnade across the front.
    for k in 0..5 {
        let x = c.x - 1.0 + k as f32 * 0.5;
        inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), CREAM, Transform::from_xyz(x, 0.85, z + 1.05).with_scale(Vec3::new(0.16, 1.05, 0.16)), 0.0);
    }
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), CREAM, Transform::from_xyz(c.x, 1.42, z + 1.05).with_scale(Vec3::new(2.5, 0.12, 0.28)), 0.04);
    // Flanking wings.
    for dx in [-2.15f32, 2.15] {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), PAPER_SHADE, Transform::from_xyz(c.x + dx, 0.72, z + 0.15).with_scale(Vec3::new(1.35, 0.8, 1.25)), 0.06);
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), SLATE, Transform::from_xyz(c.x + dx, 1.18, z + 0.15).with_scale(Vec3::new(1.5, 0.12, 1.4)), 0.04);
    }
}

fn spawn_firms(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Firms);
    // Sawtooth-roof factory sheds.
    let sheds = [(-1.1f32, -0.7f32, 2.3f32, 1.5f32), (0.9, 0.9, 2.0, 1.4)];
    for (dx, dz, w, d) in sheds {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), BRICK, Transform::from_xyz(c.x + dx, 0.62, c.y + dz).with_scale(Vec3::new(w, 1.05, d)), 0.06);
        for tooth in 0..3 {
            let x = c.x + dx - w * 0.32 + tooth as f32 * w * 0.32;
            inked(
                commands,
                a,
                m,
                &mut Assets::default(),
                a.cube.clone(),
                SLATE,
                Transform::from_xyz(x, 1.28, c.y + dz)
                    .with_rotation(Quat::from_rotation_z(0.55))
                    .with_scale(Vec3::new(w * 0.34, 0.12, d * 0.92)),
                0.04,
            );
        }
    }
    // Two tapered chimneys and three soft smoke puffs.
    let stacks = [(-2.0f32, -1.5f32), (1.9, -0.2)];
    for (k, (dx, dz)) in stacks.iter().enumerate() {
        inked(commands, a, m, &mut Assets::default(), a.cone.clone(), BRICK, Transform::from_xyz(c.x + dx, 1.55, c.y + dz).with_scale(Vec3::new(0.55, 2.4, 0.55)), 0.05);
        inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), INK, Transform::from_xyz(c.x + dx, 2.72, c.y + dz).with_scale(Vec3::new(0.34, 0.12, 0.34)), 0.0);
        let puffs = if k == 0 { 2 } else { 1 };
        for p in 0..puffs {
            let origin = Vec3::new(c.x + dx, 2.9, c.y + dz);
            commands.spawn((
                BoardPiece,
                SmokePuff { origin, phase: p as f32 / 2.0 + k as f32 * 0.35, speed: 0.12 },
                Mesh3d(a.sphere.clone()),
                MeshMaterial3d(a.print(m, 0x5E5952)),
                Transform::from_translation(origin).with_scale(Vec3::splat(0.32)),
            ));
        }
    }
}

fn pitched_roof(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>, x: f32, y: f32, z: f32, w: f32, d: f32, color: u32) {
    // Two ink-edged slabs meeting at a ridge, so the roof reads as pitched from above.
    for side in [-1.0f32, 1.0] {
        inked(
            commands,
            a,
            m,
            &mut Assets::default(),
            a.cube.clone(),
            color,
            Transform::from_xyz(x + side * w * 0.24, y, z)
                .with_rotation(Quat::from_rotation_z(-side * 0.62))
                .with_scale(Vec3::new(w * 0.62, 0.08, d)),
            0.06,
        );
    }
}

fn house(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>, x: f32, z: f32, s: f32, wall: u32, roof: u32) {
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), wall, Transform::from_xyz(x, 0.35 * s, z).with_scale(Vec3::new(0.9 * s, 0.7 * s, 0.8 * s)), 0.08);
    pitched_roof(commands, a, m, x, 0.86 * s, z, 1.25 * s, 1.05 * s, roof);
}

fn spawn_pops(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Pops);
    // Small craft courtyard.
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), PAPER_SHADE, Transform::from_xyz(c.x, 0.12, c.y).with_scale(Vec3::new(1.7, 0.06, 1.7)), 0.05);
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(c.x, 0.32, c.y).with_scale(Vec3::new(0.7, 0.35, 0.55)), 0.07);
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), OCHRE, Transform::from_xyz(c.x, 0.54, c.y + 0.1).with_scale(Vec3::new(0.9, 0.07, 0.7)), 0.04);
    // Six varied pitched-roof townhouses around the courtyard.
    let spots = [
        (-1.9f32, -1.5f32, 1.05f32, CREAM, TERRACOTTA),
        (-0.3, -2.0, 0.9, PAPER_SHADE, OCHRE),
        (1.6, -1.4, 1.15, CREAM, SAGE),
        (-2.0, 0.9, 0.95, PAPER_SHADE, TERRACOTTA),
        (1.8, 0.8, 1.0, CREAM, OCHRE),
        (0.1, 1.9, 0.88, PAPER_SHADE, SAGE),
    ];
    for (dx, dz, sc, wall, roof) in spots {
        house(commands, a, m, c.x + dx, c.y + dz, sc, wall, roof);
    }
    for k in 0..4 {
        let center = Vec3::new(c.x, 0.22, c.y);
        commands.spawn((
            BoardPiece,
            TownMotion { center, radius: 1.15 + k as f32 * 0.22, phase: k as f32 * 1.5, speed: 0.22 + k as f32 * 0.03 },
            Mesh3d(a.cylinder.clone()),
            MeshMaterial3d(a.ink.clone()),
            Transform::from_translation(center).with_scale(Vec3::new(0.13, 0.34, 0.13)),
        ));
    }
}

fn spawn_market(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>, hex_mesh: &Handle<Mesh>) {
    // Stepped hexagonal plaza plinth with ink rims.
    for (r, y, color) in [(MARKET_RADIUS + 0.15, 0.06, None), (MARKET_RADIUS, 0.10, Some(PAPER_SHADE)), (MARKET_RADIUS - 0.45, 0.16, Some(CREAM))] {
        if let Some(color) = color {
            let mat = a.print(m, color);
            commands.spawn((
                BoardPiece,
                PrintColor(color),
                Mesh3d(hex_mesh.clone()),
                MeshMaterial3d(mat),
                Transform::from_xyz(0.0, y, 0.0).with_scale(Vec3::new(r, 0.08, r)),
            ));
        } else {
            commands.spawn((
                BoardPiece,
                Mesh3d(hex_mesh.clone()),
                MeshMaterial3d(a.ink.clone()),
                Transform::from_xyz(0.0, y, 0.0).with_scale(Vec3::new(r, 0.06, r)),
            ));
        }
    }
    // Central market pavilion with a warm pitched roof.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), CREAM, Transform::from_xyz(0.0, 0.55, 0.0).with_scale(Vec3::new(1.35, 0.7, 1.15)), 0.07);
    pitched_roof(commands, a, m, 0.0, 1.05, 0.0, 1.9, 1.6, TERRACOTTA);
    // Four small flanking stall awnings.
    let awnings = [TERRACOTTA, OCHRE, SAGE, SLATE];
    for (k, (dx, dz)) in [(-1.7f32, -0.9f32), (1.7, -0.9), (-1.7, 1.0), (1.7, 1.0)].iter().enumerate() {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(*dx, 0.38, *dz).with_scale(Vec3::new(0.75, 0.36, 0.5)), 0.07);
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), awnings[k], Transform::from_xyz(*dx, 0.62, *dz).with_scale(Vec3::new(0.95, 0.08, 0.68)), 0.05);
    }
}

fn spawn_player(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Player);
    // Walled courtyard, gate gap to the north.
    let walls = [
        (Vec3::new(c.x - 2.4, 0.38, c.y), Vec3::new(0.18, 0.72, 3.4)),
        (Vec3::new(c.x + 2.4, 0.38, c.y), Vec3::new(0.18, 0.72, 3.4)),
        (Vec3::new(c.x, 0.38, c.y + 1.7), Vec3::new(5.0, 0.72, 0.18)),
        (Vec3::new(c.x - 1.5, 0.38, c.y - 1.7), Vec3::new(1.9, 0.72, 0.18)),
        (Vec3::new(c.x + 1.5, 0.38, c.y - 1.7), Vec3::new(1.9, 0.72, 0.18)),
    ];
    for (p, sc) in walls {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), PAPER_SHADE, Transform::from_translation(p).with_scale(sc), 0.12);
    }
    // Courtyard manor.
    house(commands, a, m, c.x - 0.2, c.y + 0.25, 1.55, CREAM, TERRACOTTA);
    // Corner tower with a pennant.
    let tx = c.x + 1.85;
    let tz = c.y + 1.15;
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), PAPER_SHADE, Transform::from_xyz(tx, 0.95, tz).with_scale(Vec3::new(0.85, 1.7, 0.85)), 0.07);
    inked(commands, a, m, &mut Assets::default(), a.cone.clone(), SLATE, Transform::from_xyz(tx, 2.05, tz).with_scale(Vec3::new(1.15, 0.7, 1.15)), 0.05);
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), INK, Transform::from_xyz(tx, 2.65, tz).with_scale(Vec3::new(0.05, 0.7, 0.05)), 0.0);
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), TERRACOTTA, Transform::from_xyz(tx + 0.32, 2.85, tz).with_scale(Vec3::new(0.55, 0.28, 0.04)), 0.0);
}

fn spawn_harbor(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>, meshes: &mut Assets<Mesh>) {
    let c = sector_center(Sector::Harbor);
    // Water plane with an ink shoreline.
    commands.spawn((
        BoardPiece,
        Mesh3d(a.cube.clone()),
        MeshMaterial3d(a.ink.clone()),
        Transform::from_xyz(c.x, -0.22, c.y).with_scale(Vec3::new(17.15, 0.1, 5.35)),
    ));
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WATER, Transform::from_xyz(c.x, -0.18, c.y).with_scale(Vec3::new(17.0, 0.1, 5.2)), 0.0);
    // Timber quay along the shore and piers reaching into the water.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(c.x, -0.05, c.y + 2.3).with_scale(Vec3::new(8.0, 0.2, 0.6)), 0.06);
    for dx in [-2.6f32, 2.6] {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(c.x + dx, -0.04, c.y + 1.1).with_scale(Vec3::new(0.45, 0.16, 2.2)), 0.06);
    }
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), PAPER_SHADE, Transform::from_xyz(c.x - 5.5, 0.4, c.y + 2.2).with_scale(Vec3::new(1.8, 0.9, 1.1)), 0.07);
    // Two merchant vessels: hull, cabin, mast, matte paper sail.
    let hull = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    for (k, (lane, dir)) in [(-0.6f32, 1.0f32), (0.7, -1.0)].iter().enumerate() {
        let ship = commands
            .spawn((
                BoardPiece,
                Ship { lane: c.y + lane, offset: k as f32 * 6.0, speed: 0.35 + k as f32 * 0.08, dir: *dir },
                Transform::from_xyz(0.0, 0.0, c.y + lane),
                Visibility::Inherited,
            ))
            .id();
        let parts = [
            (hull.clone(), WOOD, Vec3::new(0.0, 0.05, 0.0), Vec3::new(1.8, 0.35, 0.6)),
            (a.cube.clone(), CREAM, Vec3::new(-0.35, 0.38, 0.0), Vec3::new(0.6, 0.35, 0.45)),
            (a.cube.clone(), INK, Vec3::new(0.25, 0.75, 0.0), Vec3::new(0.06, 1.2, 0.06)),
            (a.cube.clone(), CREAM, Vec3::new(0.25, 0.8, 0.0), Vec3::new(0.04, 0.8, 0.7)),
        ];
        for (mesh, color, p, sc) in parts {
            let mat = a.print(m, color);
            let child = commands
                .spawn((BoardPiece, PrintColor(color), Mesh3d(mesh), MeshMaterial3d(mat), Transform::from_translation(p).with_scale(sc)))
                .id();
            commands.entity(ship).add_child(child);
        }
    }
}

fn spawn_extraction(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Extraction);
    // Stepped stone quarry terraces.
    let steps = [
        (0.0f32, 0.0f32, 5.4f32, 0.16f32, 7.6f32, 0xC4B8A2),
        (-0.3, -0.4, 4.2, 0.42, 5.8, 0xB3A68F),
        (-0.6, -0.8, 3.0, 0.72, 4.0, 0xA39680),
    ];
    for (dx, dz, w, y, d, color) in steps {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), color, Transform::from_xyz(c.x + dx, y, c.y + dz).with_scale(Vec3::new(w, 0.28, d)), 0.04);
    }
    // Timber mine headframe: two splayed legs, a crossbeam, and a wheel.
    let hx = c.x + 1.3;
    let hz = c.y + 2.2;
    for side in [-1.0f32, 1.0] {
        inked(
            commands,
            a,
            m,
            &mut Assets::default(),
            a.cube.clone(),
            WOOD,
            Transform::from_xyz(hx + side * 0.45, 1.5, hz)
                .with_rotation(Quat::from_rotation_z(side * 0.22))
                .with_scale(Vec3::new(0.14, 2.6, 0.14)),
            0.0,
        );
    }
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(hx, 2.7, hz).with_scale(Vec3::new(1.5, 0.14, 0.18)), 0.0);
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), INK, Transform::from_xyz(hx, 2.95, hz).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)).with_scale(Vec3::new(0.7, 0.08, 0.7)), 0.0);
    // Ore carts at the terrace foot.
    for dz in [0.4f32, 1.2] {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), SLATE, Transform::from_xyz(c.x + 2.0, 0.28, c.y + dz).with_scale(Vec3::new(0.6, 0.4, 0.5)), 0.1);
    }
}

fn spawn_agriculture(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Agriculture);
    // Five alternating muted wheat and sage terraced crop strips.
    for row in 0..5 {
        let z = c.y - 3.6 + row as f32 * 1.35;
        let color = if row % 2 == 0 { 0xCDB56A } else { SAGE };
        let y = -0.08 + row as f32 * 0.015;
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), color, Transform::from_xyz(c.x - 0.6, y, z).with_scale(Vec3::new(4.2, 0.1, 1.05)), 0.04);
        for f in 0..2 {
            commands.spawn((
                BoardPiece,
                Mesh3d(a.cube.clone()),
                MeshMaterial3d(a.ink.clone()),
                Transform::from_xyz(c.x - 0.6, y + 0.06, z - 0.22 + f as f32 * 0.44).with_scale(Vec3::new(3.8, 0.01, 0.035)),
            ));
        }
    }
    // Barn and granary.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), TERRACOTTA, Transform::from_xyz(c.x + 0.4, 0.55, c.y + 3.5).with_scale(Vec3::new(1.7, 1.05, 1.25)), 0.06);
    pitched_roof(commands, a, m, c.x + 0.4, 1.25, c.y + 3.5, 2.1, 1.6, 0x8E3F2A);
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), PAPER_SHADE, Transform::from_xyz(c.x + 2.0, 0.75, c.y + 3.3).with_scale(Vec3::new(0.75, 1.5, 0.75)), 0.08);

    // Windmill: tapered tower, cap, and four sails on a slowly turning hub.
    let wx = c.x - 2.6;
    let wz = c.y + 2.6;
    inked(commands, a, m, &mut Assets::default(), a.cone.clone(), CREAM, Transform::from_xyz(wx, 1.15, wz).with_scale(Vec3::new(1.15, 2.3, 1.15)), 0.05);
    inked(commands, a, m, &mut Assets::default(), a.cone.clone(), SLATE, Transform::from_xyz(wx, 2.45, wz).with_scale(Vec3::new(1.0, 0.55, 1.0)), 0.04);
    let hub = commands
        .spawn((
            BoardPiece,
            WindmillSail { speed: 0.45 },
            Transform::from_xyz(wx, 2.15, wz + 0.62),
            Visibility::Inherited,
        ))
        .id();
    for k in 0..4 {
        let ang = k as f32 * std::f32::consts::FRAC_PI_2;
        let blade = commands
            .spawn((
                BoardPiece,
                PrintColor(PAPER_SHADE),
                Mesh3d(a.cube.clone()),
                MeshMaterial3d(a.print(m, PAPER_SHADE)),
                Transform::from_rotation(Quat::from_rotation_z(ang)).with_translation(Quat::from_rotation_z(ang) * Vec3::new(0.0, 0.85, 0.0)).with_scale(Vec3::new(0.22, 1.5, 0.05)),
            ))
            .id();
        let outline = commands
            .spawn((
                BoardPiece,
                Mesh3d(a.cube.clone()),
                MeshMaterial3d(a.ink.clone()),
                Transform::from_rotation(Quat::from_rotation_z(ang)).with_translation(Quat::from_rotation_z(ang) * Vec3::new(0.0, 0.85, -0.02)).with_scale(Vec3::new(0.28, 1.58, 0.03)),
            ))
            .id();
        commands.entity(hub).add_child(outline);
        commands.entity(hub).add_child(blade);
    }
    let axle = commands
        .spawn((
            BoardPiece,
            Mesh3d(a.cylinder.clone()),
            MeshMaterial3d(a.ink.clone()),
            Transform::from_xyz(wx, 2.15, wz + 0.66).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)).with_scale(Vec3::new(0.18, 0.12, 0.18)),
        ))
        .id();
    let _ = axle;
}

fn spawn_flows(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    use crate::hex::FLOW_PATHS;
    let mat = a.print(m, TERRACOTTA);
    for (from, to) in FLOW_PATHS.iter() {
        for k in 0..3 {
            commands.spawn((
                BoardPiece,
                FlowBead {
                    from: sector_center(*from),
                    to: sector_center(*to),
                    bend: 0.0,
                    t: k as f32 / 3.0,
                    speed: 0.12,
                },
                Mesh3d(a.sphere.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::from_xyz(0.0, 0.35, 0.0).with_scale(Vec3::splat(0.22)),
                Visibility::Inherited,
            ));
        }
    }
}

/// Warm paper-wash terraced plinth under each core sector, so each region
/// reads as its own terrace.
fn spawn_sector_plinths(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>, hex_mesh: &Handle<Mesh>) {
    let terraces = [
        (Sector::Government, 0xEFE3C8, 0xE4D4B2),
        (Sector::Firms, 0xE9DCC4, 0xDCCDB0),
        (Sector::Pops, 0xE8E2C6, 0xD9D6B4),
        (Sector::Player, 0xEDE0C2, 0xE0CFAE),
    ];
    for (sector, lower, upper) in terraces {
        let c = sector_center(sector);
        for (r, y, color) in [(2.9f32, 0.03f32, lower), (2.45, 0.09, upper)] {
            let mat = a.print(m, color);
            commands.spawn((
                BoardPiece,
                PrintColor(color),
                Mesh3d(hex_mesh.clone()),
                MeshMaterial3d(mat),
                Transform::from_xyz(c.x, y, c.y).with_scale(Vec3::new(r, 0.08, r)),
            ));
        }
    }
}

/// Spawns a thin ink strip from `from` to `to` on the ground.
fn ink_strip(commands: &mut Commands, a: &BoardAssets, from: Vec2, to: Vec2, width: f32, y: f32) {
    let d = to - from;
    let len = d.length();
    if len < 1e-3 {
        return;
    }
    let mid = (from + to) * 0.5;
    let yaw = (-d.y).atan2(d.x);
    commands.spawn((
        BoardPiece,
        Mesh3d(a.cube.clone()),
        MeshMaterial3d(a.ink.clone()),
        Transform::from_xyz(mid.x, y, mid.y)
            .with_rotation(Quat::from_rotation_y(yaw))
            .with_scale(Vec3::new(len, 0.015, width)),
    ));
}

/// Delicate ink radial roads from the Market Plaza to the four core
/// sectors and on to Global Harbor, Extraction, and Agriculture.
fn spawn_roads(commands: &mut Commands, a: &mut BoardAssets) {
    let spokes = [
        Sector::Government,
        Sector::Pops,
        Sector::Player,
        Sector::Firms,
        Sector::Harbor,
        Sector::Extraction,
        Sector::Agriculture,
    ];
    for sector in spokes {
        let end = sector_center(sector);
        let dir = end.normalize_or_zero();
        let start = dir * (MARKET_RADIUS + 0.15);
        // Stop short of the buildings at the sector center.
        let stop = end - dir * 1.6;
        ink_strip(commands, a, start, stop, 0.045, 0.17);
    }
}

/// Subtle coastal water wash along the northern rim under Global Harbor,
/// with a few fine ink wave dashes.
fn spawn_coast(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let wash = 0xB7C6CB;
    let mat = a.print(m, wash);
    commands.spawn((
        BoardPiece,
        PrintColor(wash),
        Mesh3d(a.cube.clone()),
        MeshMaterial3d(mat),
        Transform::from_xyz(0.0, -0.16, -11.2).with_scale(Vec3::new(15.0, 0.04, 1.6)),
    ));
    for (x, z, w) in [(-5.6f32, -11.0f32, 1.3f32), (-2.6, -11.5, 0.9), (2.8, -11.4, 1.1), (5.8, -10.9, 1.4), (0.4, -10.7, 0.7)] {
        commands.spawn((
            BoardPiece,
            Mesh3d(a.cube.clone()),
            MeshMaterial3d(a.ink.clone()),
            Transform::from_xyz(x, -0.12, z).with_scale(Vec3::new(w, 0.012, 0.05)),
        ));
    }
}
