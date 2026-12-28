//! # Home Hex Scene
//!
//! Flat 2D layered cartographic board. Every picture on the Home Hex is a
//! transparent PNG plate from assets/hub_placeholders/ (see the README
//! there), drawn on an unlit textured quad. The base board lies flat on the
//! ground plane, so its roads and hex match ground-plane sector picking.
//! The sector illustrations are drawn as front elevations, so they stand
//! as billboards parallel to the tilted Home Hex camera and keep their
//! drawn proportions instead of being squashed by the tilt.
//!
//! Placeholder art: replace any PNG in that folder 1-for-1 and nothing in
//! this file needs to change, as long as the pixel size stays the same.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use crate::framing::HEX_EYE_OFFSET;
use crate::hex::sector_center;
use crate::palette::*;
use crate::sim_bridge::Sector;

/// Folder of placeholder plates, relative to the client's assets/.
const ART: &str = "hub_placeholders/";

/// Marks everything that belongs to the Home Hex board.
#[derive(Component)]
pub struct BoardPiece;

/// Parent of every board piece, so the whole board can be hidden or
/// despawned (with its children) at once.
#[derive(Component)]
pub struct BoardRoot;

/// A print-colored piece whose material follows the mood.
#[derive(Component, Clone, Copy)]
pub struct PrintColor(pub u32);

/// A textured placeholder plate whose material tint follows the mood.
#[derive(Component)]
pub struct PlateArt;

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
    /// World y of the lane on the billboarded harbor plate.
    pub height: f32,
}

impl Ship {
    pub fn lane_y(&self) -> f32 {
        self.height
    }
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

/// Screen-up direction of the fixed Home Hex camera.
pub fn screen_up() -> Vec3 {
    let forward = (-HEX_EYE_OFFSET).normalize();
    let right = forward.cross(Vec3::Y).normalize();
    right.cross(forward).normalize()
}

/// Direction from the board toward the Home Hex camera.
pub fn toward_camera() -> Vec3 {
    HEX_EYE_OFFSET.normalize()
}

/// Rotation that stands an XY quad up parallel to the Home Hex view.
pub fn billboard_rotation() -> Quat {
    let tilt = HEX_EYE_OFFSET.y.atan2(HEX_EYE_OFFSET.z);
    Quat::from_rotation_x(-tilt)
}

/// Rotation that lays an XY quad flat on the ground, image top to the north.
fn flat_rotation() -> Quat {
    Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)
}

fn plate_material(materials: &mut Assets<StandardMaterial>, image: Handle<Image>) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(image),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        cull_mode: None,
        perceptual_roughness: 1.0,
        ..default()
    })
}

/// Base board plate: 1024 px square covering world x in [-18, 18] and
/// z in [-19, 17] (see the placeholder README).
const BASE_SPAN: f32 = 36.0;
const BASE_CENTER_Z: f32 = -1.0;

/// One sector illustration: file, world width, aspect (height / width),
/// and where the bottom center of the plate meets the ground.
struct SectorPlate {
    file: &'static str,
    width: f32,
    aspect: f32,
    foot: Vec2,
}

fn sector_plates() -> [SectorPlate; 8] {
    let c = |s| sector_center(s);
    [
        SectorPlate { file: "sector_harbor.png", width: 12.0, aspect: 320.0 / 768.0, foot: Vec2::new(c(Sector::Harbor).x, -9.9) },
        SectorPlate { file: "sector_government.png", width: 6.6, aspect: 1.0, foot: Vec2::new(c(Sector::Government).x, -3.6) },
        SectorPlate { file: "sector_firms.png", width: 6.4, aspect: 1.0, foot: Vec2::new(c(Sector::Firms).x, 2.9) },
        SectorPlate { file: "sector_pops.png", width: 6.4, aspect: 1.0, foot: Vec2::new(c(Sector::Pops).x, 2.9) },
        SectorPlate { file: "sector_market_plaza.png", width: 5.6, aspect: 1.0, foot: Vec2::new(0.0, 2.3) },
        SectorPlate { file: "sector_player.png", width: 6.4, aspect: 1.0, foot: Vec2::new(c(Sector::Player).x, 8.0) },
        SectorPlate { file: "sector_extraction.png", width: 7.2, aspect: 1.0, foot: Vec2::new(c(Sector::Extraction).x, 4.4) },
        SectorPlate { file: "sector_agriculture.png", width: 7.4, aspect: 1.0, foot: Vec2::new(c(Sector::Agriculture).x, 4.6) },
    ]
}

/// World position of a pixel in a billboarded sector plate.
fn plate_pixel(plate: &SectorPlate, px: f32, py: f32, img: (f32, f32), lift: f32) -> Vec3 {
    let h = plate.width * plate.aspect;
    let lx = (px / img.0 - 0.5) * plate.width;
    let ly = (1.0 - py / img.1) * h;
    let foot = Vec3::new(plate.foot.x, 0.0, plate.foot.y);
    foot + Vec3::X * lx + screen_up() * ly + toward_camera() * lift
}

/// Cached mesh, material, and image handles for the Home Hex board, made
/// once at startup so the board can be despawned while unfocused and
/// respawned instantly (no asset reload) when it is focused again.
#[derive(Resource, Clone)]
pub struct BoardCache {
    pub quad: Handle<Mesh>,
    pub ground_mesh: Handle<Mesh>,
    pub ground_mat: Handle<StandardMaterial>,
    pub base_mat: Handle<StandardMaterial>,
    pub plate_mats: Vec<Handle<StandardMaterial>>,
    pub sail_mat: Handle<StandardMaterial>,
    pub ship_mat: Handle<StandardMaterial>,
    pub smoke_mat: Handle<StandardMaterial>,
    pub flow_mesh: Handle<Mesh>,
    pub flow_mat: Handle<StandardMaterial>,
    pub ring_mesh: Handle<Mesh>,
    pub ring_mat: Handle<StandardMaterial>,
    /// Every image the plates use, kept alive while the board is unloaded.
    pub images: Vec<Handle<Image>>,
}

/// # Spawn Board
///
/// Loads the placeholder plates once and builds the Home Hex board.
pub fn spawn_board(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    server: Res<AssetServer>,
) {
    let ink = materials.add(StandardMaterial { base_color: hex(INK), unlit: true, ..default() });
    let mut assets = BoardAssets {
        cube: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        cylinder: meshes.add(Cylinder::new(0.5, 1.0)),
        cone: meshes.add(Cone::new(0.5, 1.0)),
        sphere: meshes.add(Sphere::new(0.5)),
        ink,
        prints: Vec::new(),
    };
    let mut images = Vec::new();
    let mut image = |file: String| {
        let h: Handle<Image> = server.load(file);
        images.push(h.clone());
        h
    };
    let quad = meshes.add(Rectangle::new(1.0, 1.0));
    let ground_mat = assets.print(&mut materials, PAPER_SHADE);
    let ground_mesh = meshes.add(Plane3d::default().mesh().size(90.0, 70.0));
    // Masked, so the base writes depth: blended plates drawn later cannot
    // paint the base over them just because the big base quad sorts by its
    // center.
    let base_mat = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(image(format!("{ART}hex_board_base.png"))),
        unlit: true,
        alpha_mode: AlphaMode::Mask(0.5),
        cull_mode: None,
        perceptual_roughness: 1.0,
        ..default()
    });
    let plate_mats: Vec<Handle<StandardMaterial>> = sector_plates()
        .iter()
        .map(|plate| {
            let img = image(format!("{ART}{}", plate.file));
            plate_material(&mut materials, img)
        })
        .collect();
    let sail_mat = plate_material(&mut materials, image(format!("{ART}anim_windmill_sails.png")));
    let ship_mat = plate_material(&mut materials, image(format!("{ART}anim_harbor_vessel.png")));
    let smoke_mat = plate_material(&mut materials, image(format!("{ART}anim_smoke_puff.png")));
    let flow_mat = assets.print(&mut materials, TERRACOTTA);
    let flow_mesh = meshes.add(Cylinder::new(0.5, 0.02));
    let ring_mat = assets.print(&mut materials, TERRACOTTA);
    let ring = meshes.add(ring_mesh(0.9, 1.0, 64));
    let cache = BoardCache {
        quad,
        ground_mesh,
        ground_mat,
        base_mat,
        plate_mats,
        sail_mat,
        ship_mat,
        smoke_mat,
        flow_mesh,
        flow_mat,
        ring_mesh: ring,
        ring_mat,
        images,
    };
    spawn_board_entities(&mut commands, &cache, false);
    commands.insert_resource(cache);
    commands.insert_resource(assets);
}

/// Spawns every Home Hex board entity from the cached handles.
pub fn spawn_board_entities(commands: &mut Commands, cache: &BoardCache, hidden: bool) {
    commands
        .spawn((BoardRoot, Transform::default(), if hidden { Visibility::Hidden } else { Visibility::Inherited }))
        .with_children(|commands| spawn_board_children(commands, cache));
}

fn spawn_board_children(commands: &mut ChildSpawnerCommands, cache: &BoardCache) {
    let quad = cache.quad.clone();
    // Paper ground behind the board.
    commands.spawn((
        BoardPiece,
        PrintColor(PAPER_SHADE),
        Mesh3d(cache.ground_mesh.clone()),
        MeshMaterial3d(cache.ground_mat.clone()),
        Transform::from_xyz(0.0, -0.35, 0.0),
    ));

    // Base board plate, flat on the ground.
    commands.spawn((
        BoardPiece,
        PlateArt,
        Mesh3d(quad.clone()),
        MeshMaterial3d(cache.base_mat.clone()),
        Transform::from_xyz(0.0, 0.0, BASE_CENTER_Z)
            .with_rotation(flat_rotation())
            .with_scale(Vec3::new(BASE_SPAN, BASE_SPAN, 1.0)),
    ));

    // Sector illustrations as billboards, layered front to back by a tiny
    // lift toward the camera so plates that overlap never z-fight.
    let plates = sector_plates();
    let billboard = billboard_rotation();
    for (i, plate) in plates.iter().enumerate() {
        let h = plate.width * plate.aspect;
        let lift = 0.04 + i as f32 * 0.012;
        let center = Vec3::new(plate.foot.x, 0.0, plate.foot.y) + screen_up() * (h * 0.5) + toward_camera() * lift;
        commands.spawn((
            BoardPiece,
            PlateArt,
            Mesh3d(quad.clone()),
            MeshMaterial3d(cache.plate_mats[i].clone()),
            Transform::from_translation(center)
                .with_rotation(billboard)
                .with_scale(Vec3::new(plate.width, h, 1.0)),
        ));
    }

    spawn_windmill_sails(commands, &quad, cache.sail_mat.clone(), &plates[7]);
    spawn_ships(commands, &quad, cache.ship_mat.clone(), &plates[0]);
    spawn_smoke(commands, &quad, cache.smoke_mat.clone(), &plates[2]);
    spawn_flows(commands, cache);

    // Ink selection ring, hidden until a sector is picked.
    commands.spawn((
        SelectionRing,
        BoardPiece,
        Mesh3d(cache.ring_mesh.clone()),
        MeshMaterial3d(cache.ring_mat.clone()),
        Transform::from_translation(toward_camera() * 2.2),
        Visibility::Hidden,
    ));
}

/// Flat annulus on the ground plane, for the ink selection ring.
fn ring_mesh(inner: f32, outer: f32, segments: u32) -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    for i in 0..=segments {
        let a = i as f32 / segments as f32 * std::f32::consts::TAU;
        let (s, c) = a.sin_cos();
        positions.push([inner * c, 0.0, inner * s]);
        positions.push([outer * c, 0.0, outer * s]);
        normals.push([0.0, 1.0, 0.0]);
        normals.push([0.0, 1.0, 0.0]);
    }
    for i in 0..segments {
        let b = i * 2;
        indices.extend_from_slice(&[b, b + 2, b + 1, b + 1, b + 2, b + 3]);
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_indices(Indices::U32(indices))
}

fn spawn_windmill_sails(commands: &mut ChildSpawnerCommands, quad: &Handle<Mesh>, mat: Handle<StandardMaterial>, agri: &SectorPlate) {
    // Hub pixel in sector_agriculture.png.
    let hub = plate_pixel(agri, 112.0, 118.0, (512.0, 512.0), 0.16);
    let size = agri.width * (190.0 / 512.0);
    commands.spawn((
        BoardPiece,
        PlateArt,
        WindmillSail { speed: 0.45 },
        Mesh3d(quad.clone()),
        MeshMaterial3d(mat),
        Transform::from_translation(hub)
            .with_rotation(billboard_rotation())
            .with_scale(Vec3::new(size, size, 1.0)),
    ));
}

fn spawn_ships(commands: &mut ChildSpawnerCommands, quad: &Handle<Mesh>, mat: Handle<StandardMaterial>, harbor: &SectorPlate) {
    let w = 2.3;
    let h = w * 160.0 / 256.0;
    // Two lanes in the harbor water, placed by pixel in sector_harbor.png.
    for (k, (py, dir)) in [(225.0f32, 1.0f32), (285.0, -1.0)].iter().enumerate() {
        let at = plate_pixel(harbor, 384.0, *py, (768.0, 320.0), 1.2);
        commands.spawn((
            BoardPiece,
            PlateArt,
            Ship { lane: at.z, height: at.y, offset: k as f32 * 6.0, speed: 0.35 + k as f32 * 0.08, dir: *dir },
            Mesh3d(quad.clone()),
            MeshMaterial3d(mat.clone()),
            Transform::from_xyz(at.x, at.y, at.z)
                .with_rotation(billboard_rotation())
                .with_scale(Vec3::new(if *dir < 0.0 { -w } else { w }, h, 1.0)),
        ));
    }
}

fn spawn_smoke(commands: &mut ChildSpawnerCommands, quad: &Handle<Mesh>, mat: Handle<StandardMaterial>, firms: &SectorPlate) {
    // Chimney tops in sector_firms.png.
    for (k, (px, py)) in [(118.0f32, 128.0f32), (392.0, 138.0)].iter().enumerate() {
        let top = plate_pixel(firms, *px, *py, (512.0, 512.0), 0.18);
        let puffs = if k == 0 { 2 } else { 1 };
        for p in 0..puffs {
            commands.spawn((
                BoardPiece,
                PlateArt,
                SmokePuff { origin: top, phase: p as f32 / 2.0 + k as f32 * 0.35, speed: 0.12 },
                Mesh3d(quad.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::from_translation(top)
                    .with_rotation(billboard_rotation())
                    .with_scale(Vec3::splat(0.5)),
            ));
        }
    }
}

fn spawn_flows(commands: &mut ChildSpawnerCommands, cache: &BoardCache) {
    use crate::hex::FLOW_PATHS;
    let mat = cache.flow_mat.clone();
    let dot = cache.flow_mesh.clone();
    for (from, to) in FLOW_PATHS.iter() {
        for k in 0..3 {
            commands.spawn((
                BoardPiece,
                PrintColor(TERRACOTTA),
                FlowBead {
                    from: sector_center(*from),
                    to: sector_center(*to),
                    bend: 0.0,
                    t: k as f32 / 3.0,
                    speed: 0.12,
                },
                Mesh3d(dot.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::from_xyz(0.0, 0.03, 0.0).with_scale(Vec3::new(0.26, 1.0, 0.26)),
                Visibility::Inherited,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billboard_faces_the_home_camera() {
        let r = billboard_rotation();
        let normal = r * Vec3::Z;
        assert!((normal - toward_camera()).length() < 1e-5, "{normal:?}");
        let up = r * Vec3::Y;
        assert!((up - screen_up()).length() < 1e-5, "{up:?}");
    }

    #[test]
    fn flat_plate_puts_image_top_north() {
        let up = flat_rotation() * Vec3::Y;
        assert!((up - Vec3::NEG_Z).length() < 1e-5, "{up:?}");
    }

    #[test]
    fn placeholder_plates_exist() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/hub_placeholders/");
        for file in [
            "hex_board_base.png",
            "sector_market_plaza.png",
            "sector_government.png",
            "sector_firms.png",
            "sector_pops.png",
            "sector_player.png",
            "sector_harbor.png",
            "sector_extraction.png",
            "sector_agriculture.png",
            "anim_windmill_sails.png",
            "anim_harbor_vessel.png",
            "anim_smoke_puff.png",
        ] {
            assert!(std::path::Path::new(dir).join(file).is_file(), "missing {file}");
        }
    }
}
