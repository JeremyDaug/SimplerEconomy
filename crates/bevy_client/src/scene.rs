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
    commands.spawn((
        BoardPiece,
        Mesh3d(hex_mesh.clone()),
        MeshMaterial3d(assets.ink.clone()),
        Transform::from_xyz(0.0, -0.2, 0.0).with_scale(Vec3::new(HEX_RADIUS + 0.35, 0.3, HEX_RADIUS + 0.35)),
    ));
    let core = assets.print(&mut materials, CREAM);
    commands.spawn((
        BoardPiece,
        PrintColor(CREAM),
        Mesh3d(hex_mesh.clone()),
        MeshMaterial3d(core),
        Transform::from_xyz(0.0, -0.1, 0.0).with_scale(Vec3::new(HEX_RADIUS, 0.3, HEX_RADIUS)),
    ));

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
    // Civic hall with a dome, flanked by two columned wings.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), SLATE, Transform::from_xyz(c.x, 0.6, c.y).with_scale(Vec3::new(2.6, 1.2, 1.8)), 0.06);
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), CREAM, Transform::from_xyz(c.x, 1.45, c.y).with_scale(Vec3::new(1.5, 0.6, 1.5)), 0.08);
    inked(commands, a, m, &mut Assets::default(), a.sphere.clone(), OCHRE, Transform::from_xyz(c.x, 1.8, c.y).with_scale(Vec3::new(1.6, 1.1, 1.6)), 0.06);
    for dx in [-2.4f32, 2.4] {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), PAPER_SHADE, Transform::from_xyz(c.x + dx, 0.45, c.y + 0.4).with_scale(Vec3::new(1.5, 0.9, 1.3)), 0.07);
        for k in 0..3 {
            inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), CREAM, Transform::from_xyz(c.x + dx - 0.5 + k as f32 * 0.5, 0.5, c.y + 1.15).with_scale(Vec3::new(0.16, 1.0, 0.16)), 0.0);
        }
    }
}

fn spawn_firms(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Firms);
    let blocks = [(-1.3f32, -0.8f32, 1.6f32, 1.3f32), (0.6, -1.2, 1.4, 1.8), (-0.6, 1.1, 2.0, 1.1), (1.4, 0.9, 1.2, 1.2)];
    for (i, (dx, dz, w, d)) in blocks.iter().enumerate() {
        let h = 1.0 + (i % 3) as f32 * 0.35;
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), BRICK, Transform::from_xyz(c.x + dx, h / 2.0, c.y + dz).with_scale(Vec3::new(*w, h, *d)), 0.06);
        // Sawtooth roof hint.
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), SLATE, Transform::from_xyz(c.x + dx, h + 0.08, c.y + dz).with_scale(Vec3::new(*w * 0.9, 0.16, *d * 0.9)), 0.05);
    }
    // Smokestacks and their puffs.
    for (k, (dx, dz)) in [(-1.8f32, -1.4f32), (1.2, -1.8), (-1.4, 1.6)].iter().enumerate() {
        inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), INK, Transform::from_xyz(c.x + dx, 1.6, c.y + dz).with_scale(Vec3::new(0.36, 2.2, 0.36)), 0.0);
        for p in 0..4 {
            let origin = Vec3::new(c.x + dx, 2.8, c.y + dz);
            commands.spawn((
                BoardPiece,
                SmokePuff { origin, phase: p as f32 / 4.0 + k as f32 * 0.3, speed: 0.18 + k as f32 * 0.03 },
                Mesh3d(a.sphere.clone()),
                MeshMaterial3d(a.print(m, 0x5E5952)),
                Transform::from_translation(origin).with_scale(Vec3::splat(0.4)),
            ));
        }
    }
}

fn house(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>, x: f32, z: f32, s: f32, wall: u32, roof: u32) {
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), wall, Transform::from_xyz(x, 0.35 * s, z).with_scale(Vec3::new(0.9 * s, 0.7 * s, 0.8 * s)), 0.08);
    inked(
        commands,
        a,
        m,
        &mut Assets::default(),
        a.cone.clone(),
        roof,
        Transform::from_xyz(x, 0.95 * s, z).with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_4)).with_scale(Vec3::new(1.25 * s, 0.6 * s, 1.25 * s)),
        0.07,
    );
}

fn spawn_pops(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Pops);
    let spots = [(-1.6f32, -1.4f32), (-0.2, -1.8), (1.2, -1.1), (-1.9, 0.2), (1.7, 0.3), (-0.9, 1.6), (0.8, 1.7)];
    for (i, (dx, dz)) in spots.iter().enumerate() {
        let wall = if i % 2 == 0 { CREAM } else { PAPER_SHADE };
        house(commands, a, m, c.x + dx, c.y + dz, 0.9 + (i % 3) as f32 * 0.1, wall, TERRACOTTA);
    }
    // Crafts workshops inside the pop district: low sheds with ochre awnings.
    for (dx, dz) in [(0.2f32, -0.2f32), (-0.4, 0.6)] {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(c.x + dx, 0.3, c.y + dz).with_scale(Vec3::new(1.1, 0.6, 0.8)), 0.08);
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), OCHRE, Transform::from_xyz(c.x + dx, 0.66, c.y + dz + 0.2).with_scale(Vec3::new(1.2, 0.08, 0.6)), 0.05);
    }
    // Townsfolk walking loops.
    for k in 0..5 {
        let center = Vec3::new(c.x, 0.2, c.y);
        commands.spawn((
            BoardPiece,
            TownMotion { center, radius: 1.2 + k as f32 * 0.35, phase: k as f32 * 1.3, speed: 0.25 + k as f32 * 0.04 },
            Mesh3d(a.cylinder.clone()),
            MeshMaterial3d(a.ink.clone()),
            Transform::from_translation(center).with_scale(Vec3::new(0.14, 0.36, 0.14)),
        ));
    }
}

fn spawn_market(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>, hex_mesh: &Handle<Mesh>) {
    // Plaza disc with an ink rim.
    commands.spawn((
        BoardPiece,
        Mesh3d(a.cylinder.clone()),
        MeshMaterial3d(a.ink.clone()),
        Transform::from_xyz(0.0, 0.07, 0.0).with_scale(Vec3::new(MARKET_RADIUS * 2.0 + 0.2, 0.06, MARKET_RADIUS * 2.0 + 0.2)),
    ));
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), PAPER_SHADE, Transform::from_xyz(0.0, 0.1, 0.0).with_scale(Vec3::new(MARKET_RADIUS * 2.0, 0.08, MARKET_RADIUS * 2.0)), 0.0);
    let _ = hex_mesh;
    // Stalls around the plaza, alternating awning colors.
    let colors = [TERRACOTTA, OCHRE, SAGE, SLATE];
    for k in 0..8 {
        let ang = k as f32 / 8.0 * std::f32::consts::TAU + 0.2;
        let x = ang.cos() * 1.8;
        let z = ang.sin() * 1.8;
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(x, 0.32, z).with_rotation(Quat::from_rotation_y(-ang)).with_scale(Vec3::new(0.7, 0.4, 0.5)), 0.08);
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), colors[k % 4], Transform::from_xyz(x, 0.62, z).with_rotation(Quat::from_rotation_y(-ang)).with_scale(Vec3::new(0.85, 0.1, 0.65)), 0.06);
    }
    // Central well.
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), SLATE, Transform::from_xyz(0.0, 0.35, 0.0).with_scale(Vec3::new(0.7, 0.45, 0.7)), 0.1);
    for k in 0..6 {
        let ang = k as f32 / 6.0 * std::f32::consts::TAU;
        let center = Vec3::new(0.0, 0.22, 0.0);
        commands.spawn((
            BoardPiece,
            TownMotion { center, radius: 1.1, phase: ang, speed: 0.35 },
            Mesh3d(a.cylinder.clone()),
            MeshMaterial3d(a.ink.clone()),
            Transform::from_translation(center).with_scale(Vec3::new(0.13, 0.34, 0.13)),
        ));
    }
}

fn spawn_player(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Player);
    // Walled compound: four ink-dark wall runs with a gate gap to the north.
    let walls = [
        (Vec3::new(c.x - 2.4, 0.35, c.y), Vec3::new(0.18, 0.7, 3.4)),
        (Vec3::new(c.x + 2.4, 0.35, c.y), Vec3::new(0.18, 0.7, 3.4)),
        (Vec3::new(c.x, 0.35, c.y + 1.7), Vec3::new(5.0, 0.7, 0.18)),
        (Vec3::new(c.x - 1.5, 0.35, c.y - 1.7), Vec3::new(1.9, 0.7, 0.18)),
        (Vec3::new(c.x + 1.5, 0.35, c.y - 1.7), Vec3::new(1.9, 0.7, 0.18)),
    ];
    for (p, s) in walls {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), PAPER_SHADE, Transform::from_translation(p).with_scale(s), 0.12);
    }
    // Manor and warehouses.
    house(commands, a, m, c.x, c.y + 0.3, 1.5, CREAM, SLATE);
    for dx in [-1.4f32, 1.4] {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(c.x + dx, 0.4, c.y - 0.6).with_scale(Vec3::new(1.1, 0.8, 0.9)), 0.08);
    }
}

fn spawn_harbor(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>, meshes: &mut Assets<Mesh>) {
    let c = sector_center(Sector::Harbor);
    // Water plane with an ink shoreline.
    commands.spawn((
        BoardPiece,
        Mesh3d(a.cube.clone()),
        MeshMaterial3d(a.ink.clone()),
        Transform::from_xyz(c.x, -0.22, c.y).with_scale(Vec3::new(17.4, 0.1, 5.6)),
    ));
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WATER, Transform::from_xyz(c.x, -0.18, c.y).with_scale(Vec3::new(17.0, 0.1, 5.2)), 0.0);
    // Quay and warehouse on the shore.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), WOOD, Transform::from_xyz(c.x, -0.05, c.y + 2.3).with_scale(Vec3::new(8.0, 0.2, 0.6)), 0.06);
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), PAPER_SHADE, Transform::from_xyz(c.x - 5.5, 0.4, c.y + 2.2).with_scale(Vec3::new(1.8, 0.9, 1.1)), 0.07);
    // Ships: hull, cabin, mast, sail.
    let hull = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    for (k, (lane, dir)) in [(-0.8f32, 1.0f32), (0.9, -1.0), (0.1, 1.0)].iter().enumerate() {
        let ship = commands
            .spawn((
                BoardPiece,
                Ship { lane: c.y + lane, offset: k as f32 * 5.0, speed: 0.6 + k as f32 * 0.15, dir: *dir },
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
        for (mesh, color, p, s) in parts {
            let mat = a.print(m, color);
            let child = commands
                .spawn((BoardPiece, PrintColor(color), Mesh3d(mesh), MeshMaterial3d(mat), Transform::from_translation(p).with_scale(s)))
                .id();
            commands.entity(ship).add_child(child);
        }
    }
}

fn spawn_extraction(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Extraction);
    // Rocky ground patch.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), 0xB9AE98, Transform::from_xyz(c.x, -0.12, c.y).with_scale(Vec3::new(5.6, 0.12, 9.0)), 0.04);
    // Mine hill with a timbered adit.
    inked(commands, a, m, &mut Assets::default(), a.cone.clone(), 0x8A8175, Transform::from_xyz(c.x - 0.6, 0.9, c.y - 2.2).with_scale(Vec3::new(3.2, 2.0, 3.2)), 0.04);
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), INK, Transform::from_xyz(c.x - 0.6, 0.35, c.y - 0.75).with_scale(Vec3::new(0.7, 0.7, 0.1)), 0.0);
    // Oil derricks: tapering lattice suggested by a tall thin pyramid and cross bars.
    for (dx, dz) in [(0.6f32, 1.2f32), (-0.8, 3.0)] {
        inked(commands, a, m, &mut Assets::default(), a.cone.clone(), WOOD, Transform::from_xyz(c.x + dx, 1.5, c.y + dz).with_scale(Vec3::new(1.1, 3.0, 1.1)), 0.05);
        for y in [0.8f32, 1.6, 2.3] {
            let w = 1.0 - y * 0.25;
            commands.spawn((
                BoardPiece,
                Mesh3d(a.cube.clone()),
                MeshMaterial3d(a.ink.clone()),
                Transform::from_xyz(c.x + dx, y, c.y + dz).with_scale(Vec3::new(w, 0.06, w)),
            ));
        }
    }
    // Ore carts.
    for dz in [0.2f32, 0.9] {
        inked(commands, a, m, &mut Assets::default(), a.cube.clone(), SLATE, Transform::from_xyz(c.x + 1.6, 0.25, c.y + dz).with_scale(Vec3::new(0.6, 0.4, 0.5)), 0.1);
    }
}

fn spawn_agriculture(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    let c = sector_center(Sector::Agriculture);
    // Farm plots: alternating sage and ochre strips with ink furrows.
    for row in 0..4 {
        for col in 0..2 {
            let x = c.x - 1.2 + col as f32 * 2.4;
            let z = c.y - 3.4 + row as f32 * 1.7;
            let color = if (row + col) % 2 == 0 { SAGE } else { OCHRE };
            inked(commands, a, m, &mut Assets::default(), a.cube.clone(), color, Transform::from_xyz(x, -0.1, z).with_scale(Vec3::new(2.2, 0.1, 1.5)), 0.05);
            for f in 0..3 {
                commands.spawn((
                    BoardPiece,
                    Mesh3d(a.cube.clone()),
                    MeshMaterial3d(a.ink.clone()),
                    Transform::from_xyz(x, -0.04, z - 0.45 + f as f32 * 0.45).with_scale(Vec3::new(2.0, 0.01, 0.04)),
                ));
            }
        }
    }
    // Barn and silo.
    inked(commands, a, m, &mut Assets::default(), a.cube.clone(), TERRACOTTA, Transform::from_xyz(c.x + 0.2, 0.55, c.y + 3.6).with_scale(Vec3::new(1.8, 1.1, 1.3)), 0.06);
    inked(commands, a, m, &mut Assets::default(), a.cone.clone(), 0x8E3F2A, Transform::from_xyz(c.x + 0.2, 1.45, c.y + 3.6).with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_4)).with_scale(Vec3::new(2.2, 0.8, 1.7)), 0.05);
    inked(commands, a, m, &mut Assets::default(), a.cylinder.clone(), PAPER_SHADE, Transform::from_xyz(c.x + 1.8, 0.8, c.y + 3.4).with_scale(Vec3::new(0.8, 1.6, 0.8)), 0.08);
}

fn spawn_flows(commands: &mut Commands, a: &mut BoardAssets, m: &mut Assets<StandardMaterial>) {
    use crate::hex::FLOW_PATHS;
    let mat = a.print(m, TERRACOTTA);
    for (i, (from, to)) in FLOW_PATHS.iter().enumerate() {
        for k in 0..3 {
            commands.spawn((
                BoardPiece,
                FlowBead {
                    from: sector_center(*from),
                    to: sector_center(*to),
                    bend: if i % 2 == 0 { 1.2 } else { -1.2 },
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
