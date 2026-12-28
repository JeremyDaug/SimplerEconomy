//! # Actor Summary
//!
//! A 3D orbital-flier view of every actor, drawn with the same
//! GPU-instanced boid batches as the Market Lens (Pop = point, Firm =
//! brick, Government = star, Institution = cylinder).
//!
//! Independent actors (governments, institutions, firms without a
//! controlling parent) and subsistence / craft pops follow their own
//! anchor point, placed by relative wealth (wealthier higher up), with a
//! slow, wide, lazy drift. Employed pops orbit tightly around the live
//! position of whoever bought their labor, and sub-firms orbit their
//! parent. Every flier faces and streams left to right (+X), and the
//! motion runs on wall-clock time, so it continues while the sim is paused.

use std::collections::{HashMap, HashSet};

use bevy::camera::visibility::NoFrustumCulling;
use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::boid_instances::{BoidBatch, InstanceData, InstanceMaterialData};
use crate::boids::{forward_facing, id_phase, ActorKind};
use crate::lens::{ActorMeshes, LENS_ORIGIN};
use crate::palette::{hex, CREAM, INK, OCHRE, PAPER_SHADE, SAGE, SLATE, TERRACOTTA};
use crate::sim_bridge::{ActorKey, ActorNodeSnapshot, ActorSummaryKind, SimSnapshot, WorkMode};
use crate::UiAction;

/// Half height of the wealth axis, in world units.
pub const WEALTH_HALF_H: f32 = 5.6;
/// Left and right edges of the anchor field.
pub const FIELD_LEFT: f32 = -8.5;
pub const FIELD_RIGHT: f32 = 2.2;
/// Depth spread of anchors.
pub const ACTOR_OUTLINE_SCALE: f32 = 1.28;
pub const FIELD_DEPTH: f32 = 2.4;

/// Lazy drift of independent actors and subsistence / craft pops.
pub const LAZY_RATE: f32 = 0.24;
pub const LAZY_RADIUS: f32 = 0.95;
/// Tight orbit of employed pops around their labor buyer.
pub const TIGHT_RATE: f32 = 1.05;
pub const TIGHT_RADIUS: f32 = 0.62;
/// Orbit of a sub-firm or joined institution around its parent.
pub const CHILD_RATE: f32 = 0.38;
pub const CHILD_RADIUS: f32 = 1.35;

// Matte cartographic colors by role.
pub const GOVERNMENT_COLOR: u32 = OCHRE;
pub const INSTITUTION_COLOR: u32 = SLATE;
pub const FIRM_COLOR: u32 = TERRACOTTA;
pub const EMPLOYED_COLOR: u32 = SAGE;
pub const SUBSISTENCE_COLOR: u32 = 0x8A8A45;
pub const CRAFT_COLOR: u32 = 0xB89A6A;
pub const INDEPENDENT_POP_COLOR: u32 = 0x6E8B74;

/// Whether the Actor Summary screen is open, and what is selected or hovered.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ActorSummaryState {
    pub open: bool,
    pub selected: Option<ActorKey>,
    pub hovered: Option<ActorKey>,
}

/// Marks every entity that belongs to the Actor Summary stage.
#[derive(Component)]
pub struct ActorPiece;

/// Marks the instanced batches of the Actor Summary (not the lens).
#[derive(Component)]
pub struct ActorBatch;

/// Screen root of the Actor Summary UI (header, legend, detail panel).
#[derive(Component)]
pub struct ActorSummaryRoot;

/// A world-anchored label for one actor.
#[derive(Component, Clone, Copy, Debug)]
pub struct ActorLabel(pub ActorKey);

/// Hover tooltip.
#[derive(Component)]
pub struct ActorTooltip;

/// Text fields of the detail panel.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorDetailText {
    Title,
    Kind,
    Role,
    Wealth,
    Cash,
    Relative,
    Activity,
    Households,
    ParentTitle,
    WorkersTitle,
    Empty,
    Counts,
}

/// Hosts the clickable employer / parent chip.
#[derive(Component)]
pub struct ActorParentChips;

/// Hosts the clickable worker chips.
#[derive(Component)]
pub struct ActorWorkerChips;

/// Header summary line.
#[derive(Component)]
pub struct ActorSummaryLine;

/// How a flier moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrbitStyle {
    /// Slow, wide drift around its own wealth anchor.
    Lazy,
    /// Tight orbit around the live position of its parent.
    Tight,
    /// Medium orbit around a parent firm or government.
    Child,
}

/// One actor's flier.
#[derive(Clone, Debug)]
pub struct Flier {
    pub key: ActorKey,
    pub kind: ActorKind,
    pub mode: WorkMode,
    pub parent: Option<ActorKey>,
    pub style: OrbitStyle,
    /// Wealth anchor in chart space (relative to [LENS_ORIGIN]).
    pub anchor: Vec3,
    pub pos: Vec3,
    pub vel: Vec3,
    pub phase: f32,
    pub scale: f32,
    pub color: u32,
    pub relative_wealth: f64,
    /// False until the flier has been placed once.
    pub placed: bool,
}

/// Live fliers, kept in a resource so positions survive unloading.
#[derive(Resource, Default, Debug)]
pub struct ActorSummarySim {
    pub fliers: Vec<Flier>,
    pub clock: f32,
    synced: Option<(u64, String)>,
    index: HashMap<ActorKey, usize>,
}

impl ActorSummarySim {
    pub fn index_of(&self, key: ActorKey) -> Option<usize> {
        self.index.get(&key).copied()
    }

    pub fn flier(&self, key: ActorKey) -> Option<&Flier> {
        self.index_of(key).map(|i| &self.fliers[i])
    }

    fn reindex(&mut self) {
        self.index = self.fliers.iter().enumerate().map(|(i, f)| (f.key, i)).collect();
    }
}

pub fn actor_kind_shape(kind: ActorSummaryKind) -> ActorKind {
    match kind {
        ActorSummaryKind::Pop => ActorKind::Pop,
        ActorSummaryKind::Firm => ActorKind::Firm,
        ActorSummaryKind::Government => ActorKind::Government,
        ActorSummaryKind::Institution => ActorKind::Institution,
    }
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xFF) as f32;
    let m = |s: u32| (ch(a, s) + (ch(b, s) - ch(a, s)) * t).round() as u32;
    (m(16) << 16) | (m(8) << 8) | m(0)
}

/// Display color of an actor by kind and work mode. Employed pops tint
/// toward their employer's color.
pub fn actor_color(node: &ActorNodeSnapshot) -> u32 {
    match node.kind {
        ActorSummaryKind::Government => GOVERNMENT_COLOR,
        ActorSummaryKind::Institution => INSTITUTION_COLOR,
        ActorSummaryKind::Firm => FIRM_COLOR,
        ActorSummaryKind::Pop => match node.work_mode {
            WorkMode::Employed => {
                let employer = match node.parent.map(|p| p.kind()) {
                    Some(ActorSummaryKind::Government) => GOVERNMENT_COLOR,
                    Some(ActorSummaryKind::Institution) => INSTITUTION_COLOR,
                    Some(ActorSummaryKind::Firm) => FIRM_COLOR,
                    _ => EMPLOYED_COLOR,
                };
                mix(EMPLOYED_COLOR, employer, 0.35)
            }
            WorkMode::Subsistence => SUBSISTENCE_COLOR,
            WorkMode::Craft => CRAFT_COLOR,
            WorkMode::Independent => INDEPENDENT_POP_COLOR,
        },
    }
}

/// Orbit style of an actor.
pub fn orbit_style(node: &ActorNodeSnapshot) -> OrbitStyle {
    match node.parent {
        Some(_) if node.kind == ActorSummaryKind::Pop => OrbitStyle::Tight,
        Some(_) => OrbitStyle::Child,
        None => OrbitStyle::Lazy,
    }
}

fn hash01(key: ActorKey, salt: u32) -> f32 {
    let k = (key.kind() as u32 + 1) * 7919 + key.id() as u32 * 104_729 + salt * 15_485_863;
    let mut x = k.wrapping_mul(2_654_435_761);
    x ^= x >> 15;
    x = x.wrapping_mul(2_246_822_519);
    x ^= x >> 13;
    (x % 10_000) as f32 / 9_999.0
}

/// # Wealth Anchors
///
/// Anchor points for actors that follow their own point: y rises with
/// relative wealth, and x / depth spread actors apart deterministically so
/// actors of similar wealth do not pile up.
pub fn wealth_anchors(nodes: &[ActorNodeSnapshot]) -> HashMap<ActorKey, Vec3> {
    let mut own: Vec<&ActorNodeSnapshot> = nodes.iter().filter(|n| n.parent.is_none()).collect();
    own.sort_by(|a, b| a.relative_wealth.partial_cmp(&b.relative_wealth).unwrap_or(std::cmp::Ordering::Equal).then(a.key.cmp(&b.key)));
    let n = own.len().max(1) as f32;
    let mut out = HashMap::new();
    for (rank, node) in own.iter().enumerate() {
        // Golden-ratio sequence spreads successive wealth ranks across x.
        let gx = ((rank as f32 + 1.0) * 0.618_034).fract();
        let jitter = (hash01(node.key, 1) - 0.5) * 0.08;
        let x = FIELD_LEFT + (gx + jitter).clamp(0.0, 1.0) * (FIELD_RIGHT - FIELD_LEFT);
        let y = ((node.relative_wealth as f32) * 2.0 - 1.0) * WEALTH_HALF_H;
        let z = (hash01(node.key, 2) - 0.5) * FIELD_DEPTH;
        let _ = n;
        out.insert(node.key, Vec3::new(x, y, z));
    }
    out
}

/// Offset of a lazy drifter around its anchor at time t.
pub fn lazy_offset(t: f32, phase: f32) -> Vec3 {
    let a = t * LAZY_RATE + phase;
    Vec3::new(a.cos() * LAZY_RADIUS * 1.25, (a * 0.8).sin() * LAZY_RADIUS * 0.55, (a * 0.6 + 1.0).sin() * 0.35)
}

/// Offset of an employed pop around its employer at time t. `spread`
/// (0..1) varies the radius so workers of one employer form rings.
pub fn tight_offset(t: f32, phase: f32, spread: f32) -> Vec3 {
    let a = t * TIGHT_RATE + phase;
    let r = TIGHT_RADIUS + spread * 0.45;
    // Orbit in a plane tilted toward the viewer, flattened in depth.
    Vec3::new(a.cos() * r, a.sin() * r * 0.8, (a.sin() * 0.45) * r)
}

/// Offset of a sub-firm or joined institution around its parent.
pub fn child_offset(t: f32, phase: f32) -> Vec3 {
    let a = t * CHILD_RATE + phase;
    Vec3::new(a.cos() * CHILD_RADIUS, a.sin() * CHILD_RADIUS * 0.6, (a * 0.9).cos() * 0.4)
}

/// Target point of each flier at the current clock, using parents' live positions.
pub fn flier_targets(fliers: &[Flier], index: &HashMap<ActorKey, usize>, clock: f32) -> Vec<Vec3> {
    fliers
        .iter()
        .map(|f| {
            let parent_pos = f.parent.and_then(|p| index.get(&p)).map(|&i| fliers[i].pos);
            match (f.style, parent_pos) {
                (OrbitStyle::Tight, Some(p)) => p + tight_offset(clock, f.phase, hash01(f.key, 3)),
                (OrbitStyle::Child, Some(p)) => p + child_offset(clock, f.phase),
                _ => f.anchor + lazy_offset(clock, f.phase),
            }
        })
        .collect()
}

/// # Step Fliers
///
/// Springs every flier toward its target. Continuous integration, bounded
/// speed, no wrapping.
pub fn step_fliers(sim: &mut ActorSummarySim, dt: f32) {
    let dt = dt.clamp(0.0, 0.05);
    sim.clock += dt;
    let targets = flier_targets(&sim.fliers, &sim.index, sim.clock);
    for (f, target) in sim.fliers.iter_mut().zip(targets) {
        if !f.placed {
            f.pos = target;
            f.vel = Vec3::ZERO;
            f.placed = true;
            continue;
        }
        let stiffness = match f.style {
            OrbitStyle::Tight => 14.0,
            OrbitStyle::Child => 6.0,
            OrbitStyle::Lazy => 4.0,
        };
        let accel = (target - f.pos) * stiffness - f.vel * (2.0 * stiffness.sqrt());
        f.vel += accel * dt;
        let max_speed = 4.0;
        if f.vel.length() > max_speed {
            f.vel = f.vel.normalize() * max_speed;
        }
        f.pos += f.vel * dt;
    }
}

/// # Sync Fliers
///
/// Rebuilds the flier list from the snapshot, keeping the live position of
/// actors that are still present.
pub fn sync_fliers(sim: &mut ActorSummarySim, nodes: &[ActorNodeSnapshot]) {
    let anchors = wealth_anchors(nodes);
    let keys: HashSet<ActorKey> = nodes.iter().map(|n| n.key).collect();
    let old: HashMap<ActorKey, Flier> = sim.fliers.drain(..).map(|f| (f.key, f)).collect();
    // Anchor for orbiting actors: their parent's anchor, so a newly spawned
    // worker starts near its employer.
    let anchor_of = |node: &ActorNodeSnapshot| -> Vec3 {
        let mut cur = node.key;
        let mut parent = node.parent;
        for _ in 0..8 {
            if let Some(a) = anchors.get(&cur) {
                return *a;
            }
            match parent {
                Some(p) => {
                    cur = p;
                    parent = nodes.iter().find(|n| n.key == p).and_then(|n| n.parent);
                }
                None => break,
            }
        }
        Vec3::ZERO
    };
    for node in nodes {
        let style = orbit_style(node);
        let parent = node.parent.filter(|p| keys.contains(p) && *p != node.key);
        let style = if parent.is_none() { OrbitStyle::Lazy } else { style };
        let anchor = anchor_of(node);
        let phase = id_phase(key_seed(node.key));
        let scale = match node.kind {
            ActorSummaryKind::Pop => 0.75 + 0.25 * (1.0 + node.households.max(0.0)).ln() as f32 / 3.0,
            ActorSummaryKind::Firm => 1.15,
            ActorSummaryKind::Government => 1.6,
            ActorSummaryKind::Institution => 1.4,
        };
        let mut flier = match old.get(&node.key) {
            Some(prev) => prev.clone(),
            None => Flier {
                key: node.key,
                kind: actor_kind_shape(node.kind),
                mode: node.work_mode,
                parent,
                style,
                anchor,
                pos: anchor,
                vel: Vec3::ZERO,
                phase,
                scale,
                color: 0,
                relative_wealth: node.relative_wealth,
                placed: false,
            },
        };
        flier.kind = actor_kind_shape(node.kind);
        flier.mode = node.work_mode;
        flier.parent = parent;
        flier.style = style;
        flier.anchor = anchor;
        flier.scale = scale.clamp(0.6, 1.8);
        flier.color = actor_color(node);
        flier.relative_wealth = node.relative_wealth;
        sim.fliers.push(flier);
    }
    sim.reindex();
}

fn key_seed(key: ActorKey) -> u64 {
    key.id() as u64 * 4 + key.kind() as u64
}

/// Keys highlighted with the ink outline: the selected actor, its parent,
/// and the actors orbiting it.
pub fn highlighted(fliers: &[Flier], selected: Option<ActorKey>) -> HashSet<ActorKey> {
    let mut out = HashSet::new();
    let Some(sel) = selected else { return out };
    out.insert(sel);
    if let Some(f) = fliers.iter().find(|f| f.key == sel)
        && let Some(p) = f.parent
    {
        out.insert(p);
    }
    for f in fliers {
        if f.parent == Some(sel) {
            out.insert(f.key);
        }
    }
    out
}

/// Packed instance lists for the Actor Summary.
#[derive(Resource, Default)]
pub struct PackedActors {
    pub bodies: [Vec<InstanceData>; 5],
    pub outlines: [Vec<InstanceData>; 5],
}

fn linear(c: u32) -> [f32; 4] {
    let l = LinearRgba::from(hex(c));
    [l.red, l.green, l.blue, 1.0]
}

/// Packs one instance per flier, plus ink outline instances for highlights.
pub fn pack_actors(fliers: &[Flier], selected: Option<ActorKey>, hovered: Option<ActorKey>, out: &mut PackedActors) {
    for list in out.bodies.iter_mut().chain(out.outlines.iter_mut()) {
        list.clear();
    }
    let hi = highlighted(fliers, selected);
    let ink = linear(INK);
    for f in fliers {
        let k = f.kind.index();
        let is_hi = hi.contains(&f.key);
        let dim = selected.is_some() && !is_hi;
        let mut scale = f.scale * if is_hi { 1.2 } else { 1.0 };
        if hovered == Some(f.key) && !is_hi {
            scale *= 1.1;
        }
        let pos = LENS_ORIGIN + f.pos;
        let rot = Quat::from_rotation_arc(Vec3::Y, forward_facing(f.vel));
        let color = if dim { mix(f.color, CREAM, 0.55) } else { f.color };
        out.bodies[k].push(InstanceData { pos_scale: [pos.x, pos.y, pos.z, scale], rotation: rot.to_array(), color: linear(color) });
        if is_hi {
            out.outlines[k].push(InstanceData { pos_scale: [pos.x, pos.y, pos.z, scale * ACTOR_OUTLINE_SCALE], rotation: rot.to_array(), color: ink });
        }
    }
}

/// Spawns the Actor Summary stage: paper backdrop and ten instanced batches.
pub fn spawn_actor_stage(commands: &mut Commands, cache: &crate::lens::LensCache, actors: &ActorMeshes) {
    commands.spawn((
        ActorPiece,
        Mesh3d(cache.backdrop_mesh.clone()),
        MeshMaterial3d(cache.backdrop_mat.clone()),
        Transform::from_translation(LENS_ORIGIN + Vec3::new(0.0, 0.0, -4.0)).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
    ));
    for kind in ActorKind::ALL {
        for outline in [false, true] {
            commands.spawn((
                ActorPiece,
                ActorBatch,
                BoidBatch { kind, outline },
                InstanceMaterialData::default(),
                Mesh3d(actors.get(kind)),
                Transform::default(),
                NoFrustumCulling,
                ::bevy::render::sync_world::SyncToRenderWorld::default(),
            ));
        }
    }
}

/// # Sync Actor Fliers
///
/// Keeps the flier list in step with the snapshot while the screen is open.
pub fn sync_actor_fliers(snapshot: Res<SimSnapshot>, state: Res<ActorSummaryState>, mut sim: ResMut<ActorSummarySim>) {
    if !state.open {
        return;
    }
    let key = (snapshot.day, snapshot.example_name.clone());
    if sim.synced.as_ref() != Some(&key) {
        if sim.synced.as_ref().is_some_and(|(day, world)| *world != snapshot.example_name || snapshot.day < *day) {
            sim.fliers.clear();
        }
        sync_fliers(&mut sim, &snapshot.actors);
        sim.synced = Some(key);
    }
}

/// # Step Actor Summary
///
/// Advances the fliers and packs them into the Actor Summary batches.
#[allow(clippy::too_many_arguments)]
pub fn step_actor_summary(
    time: Res<Time>,
    state: Res<ActorSummaryState>,
    mut sim: ResMut<ActorSummarySim>,
    mut packed: ResMut<PackedActors>,
    mut batches: Query<(&BoidBatch, &mut InstanceMaterialData), With<ActorBatch>>,
) {
    if !state.open || batches.is_empty() {
        return;
    }
    step_fliers(&mut sim, time.delta_secs());
    pack_actors(&sim.fliers, state.selected, state.hovered, &mut packed);
    for (batch, mut data) in batches.iter_mut() {
        let want = if batch.outline { &packed.outlines[batch.kind.index()] } else { &packed.bodies[batch.kind.index()] };
        if data.0 != *want {
            data.0.clone_from(want);
        }
    }
}

// ---------- UI ----------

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

fn swatch(p: &mut ChildSpawnerCommands, color: u32, text: &str) {
    p.spawn(Node { align_items: AlignItems::Center, column_gap: px(5), ..default() }).with_children(|s| {
        s.spawn((Node { width: px(12), height: px(12), border: UiRect::all(px(1)), ..default() }, BackgroundColor(hex(color)), BorderColor::all(hex(INK))));
        s.spawn(label(text, 12.0, INK));
    });
}

fn detail_line(p: &mut ChildSpawnerCommands, field: ActorDetailText, size: f32, color: u32) {
    p.spawn((label("", size, color), field));
}

/// Spawns the Actor Summary UI: header, legend, and the detail panel.
pub fn spawn_actor_ui(commands: &mut Commands) {
    commands
        .spawn((
            crate::ModeRoot(crate::AppMode::Playing),
            ActorSummaryRoot,
            GlobalZIndex(22),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(crate::FAVORITES_WIDTH),
                top: px(52),
                bottom: px(crate::frame::BOTTOM_BAR_HEIGHT),
                flex_direction: FlexDirection::Column,
                padding: UiRect::axes(px(16), px(8)),
                row_gap: px(6),
                ..default()
            },
            bevy::picking::Pickable::IGNORE,
        ))
        .with_children(|root| {
            root.spawn((
                Node { width: percent(100), align_items: AlignItems::Center, column_gap: px(10), padding: UiRect::axes(px(8), px(4)), border: UiRect::all(px(2)), ..default() },
                BackgroundColor(hex(CREAM).with_alpha(0.92)),
                BorderColor::all(hex(INK)),
            ))
            .with_children(|h| {
                button(h, "< Back", UiAction::CloseActors, 76.0);
                h.spawn(label("Actor Summary", 24.0, INK));
                h.spawn((label("", 13.0, 0x5E5952), ActorSummaryLine));
            });
            root.spawn(Node { width: percent(100), flex_grow: 1.0, min_height: px(0), column_gap: px(10), ..default() }).with_children(|body| {
                // Legend at the lower left of the field.
                body.spawn(Node { flex_grow: 1.0, flex_direction: FlexDirection::Column, justify_content: JustifyContent::FlexEnd, ..default() }).with_children(|mid| {
                    mid.spawn((
                        Node { align_self: AlignSelf::FlexStart, flex_direction: FlexDirection::Column, row_gap: px(3), padding: UiRect::all(px(8)), border: UiRect::all(px(1)), ..default() },
                        BackgroundColor(hex(CREAM).with_alpha(0.9)),
                        BorderColor::all(hex(INK)),
                    ))
                    .with_children(|l| {
                        swatch(l, GOVERNMENT_COLOR, "Government (star) | lazy drift");
                        swatch(l, INSTITUTION_COLOR, "Institution (cylinder) | lazy drift");
                        swatch(l, FIRM_COLOR, "Firm (brick) | lazy drift");
                        swatch(l, EMPLOYED_COLOR, "Employed pop (point) | orbits its labor buyer");
                        swatch(l, SUBSISTENCE_COLOR, "Subsistence pop | lazy drift");
                        swatch(l, CRAFT_COLOR, "Craft pop | lazy drift");
                        l.spawn(label("Height = relative wealth (log scale). All fliers stream left to right.", 11.0, 0x5E5952));
                    });
                });
                body.spawn((
                    Node {
                        width: px(300),
                        flex_shrink: 0.0,
                        flex_direction: FlexDirection::Column,
                        row_gap: px(4),
                        padding: UiRect::all(px(12)),
                        border: UiRect::all(px(2)),
                        overflow: Overflow::scroll_y(),
                        ..default()
                    },
                    BackgroundColor(hex(CREAM).with_alpha(0.95)),
                    BorderColor::all(hex(INK)),
                ))
                .with_children(|d| {
                    d.spawn((label("Actor details", 20.0, INK), ActorDetailText::Title));
                    detail_line(d, ActorDetailText::Kind, 13.0, INK);
                    detail_line(d, ActorDetailText::Role, 13.0, INK);
                    detail_line(d, ActorDetailText::Wealth, 13.0, INK);
                    detail_line(d, ActorDetailText::Cash, 13.0, INK);
                    detail_line(d, ActorDetailText::Relative, 13.0, INK);
                    detail_line(d, ActorDetailText::Households, 13.0, INK);
                    detail_line(d, ActorDetailText::Activity, 13.0, INK);
                    d.spawn((label("", 13.0, 0x5E5952), ActorDetailText::ParentTitle));
                    d.spawn((ActorParentChips, Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6), ..default() }));
                    d.spawn((label("", 13.0, 0x5E5952), ActorDetailText::WorkersTitle));
                    d.spawn((ActorWorkerChips, Node { flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6), ..default() }));
                    d.spawn((label("Click a flier to inspect it. Click an employer or worker to jump to it.", 12.0, 0x5E5952), ActorDetailText::Empty));
                    d.spawn(Node { margin: UiRect::top(px(8)), flex_direction: FlexDirection::Column, row_gap: px(2), ..default() })
                        .with_children(|c| {
                            detail_line(c, ActorDetailText::Counts, 12.0, 0x5E5952);
                        });
                });
            });
        });
    // Labels and tooltip.
    commands.spawn((
        ActorPiece,
        ActorTooltip,
        Text::new(""),
        TextFont { font_size: FontSize::Px(13.0), ..default() },
        TextColor(hex(INK)),
        Node { position_type: PositionType::Absolute, padding: UiRect::axes(px(6), px(3)), border: UiRect::all(px(1)), ..default() },
        BackgroundColor(hex(CREAM).with_alpha(0.95)),
        BorderColor::all(hex(INK)),
        GlobalZIndex(30),
        Visibility::Hidden,
        bevy::picking::Pickable::IGNORE,
    ));
}

fn spawn_label(commands: &mut Commands, key: ActorKey) {
    commands.spawn((
        ActorPiece,
        ActorLabel(key),
        Text::new(""),
        TextFont { font_size: FontSize::Px(12.0), ..default() },
        TextColor(hex(INK)),
        Node { position_type: PositionType::Absolute, padding: UiRect::horizontal(px(3)), ..default() },
        BackgroundColor(hex(CREAM).with_alpha(0.78)),
        bevy::picking::Pickable::IGNORE,
    ));
}

pub fn fmt_num(v: f64) -> String {
    let a = v.abs();
    if a >= 1_000_000.0 {
        format!("{:.2}M", v / 1_000_000.0)
    } else if a >= 10_000.0 {
        format!("{:.1}k", v / 1_000.0)
    } else if a >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

fn node_of(snapshot: &SimSnapshot, key: ActorKey) -> Option<&ActorNodeSnapshot> {
    snapshot.actors.iter().find(|n| n.key == key)
}

fn name_of(snapshot: &SimSnapshot, key: ActorKey) -> String {
    node_of(snapshot, key).map(|n| n.name.clone()).unwrap_or_else(|| format!("{} {}", key.kind().name(), key.id()))
}

fn chip(p: &mut ChildSpawnerCommands, text: String, key: ActorKey, color: u32) {
    p.spawn((
        Button,
        UiAction::SelectActor(key),
        Node { padding: UiRect::axes(px(6), px(2)), border: UiRect::all(px(1)), ..default() },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(color)),
    ))
    .with_child((Text::new(text), TextFont { font_size: FontSize::Px(12.0), ..default() }, TextColor(hex(INK)), bevy::picking::Pickable::IGNORE));
}

fn set_text(t: &mut Text, s: &str) {
    if t.0 != s {
        t.0 = s.to_string();
    }
}

/// Memory of what the detail panel shows, so chips rebuild only on change.
#[derive(Resource, Default)]
pub struct ActorSummaryMemory {
    chips_for: Option<(Option<ActorKey>, Vec<ActorKey>, Option<ActorKey>)>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct ActorUi<'w, 's> {
    roots: Query<'w, 's, Entity, With<ActorSummaryRoot>>,
    texts: Query<'w, 's, (&'static mut Text, &'static ActorDetailText), Without<ActorTooltip>>,
    summary: Query<'w, 's, &'static mut Text, (With<ActorSummaryLine>, Without<ActorDetailText>, Without<ActorTooltip>)>,
    parents: Query<'w, 's, (Entity, Option<&'static Children>), With<ActorParentChips>>,
    workers: Query<'w, 's, (Entity, Option<&'static Children>), (With<ActorWorkerChips>, Without<ActorParentChips>)>,
    labels: Query<'w, 's, (Entity, &'static mut ActorLabel, &'static mut Node, &'static mut Visibility, &'static mut Text), (Without<ActorTooltip>, Without<ActorDetailText>, Without<ActorSummaryLine>)>,
    tooltip: Query<'w, 's, (&'static mut Node, &'static mut Visibility, &'static mut Text), (With<ActorTooltip>, Without<ActorLabel>)>,
    cameras: Query<'w, 's, (&'static Camera, &'static GlobalTransform), With<crate::MainCamera>>,
    windows: Query<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
}

/// # Refresh Actor Summary
///
/// Spawns or despawns the screen UI with the open state, and refreshes the
/// detail panel, labels, and hover tooltip.
#[allow(clippy::too_many_arguments)]
pub fn refresh_actor_summary(
    mut commands: Commands,
    state: Res<ActorSummaryState>,
    snapshot: Res<SimSnapshot>,
    sim: Res<ActorSummarySim>,
    mode: Res<State<crate::AppMode>>,
    mut mem: ResMut<ActorSummaryMemory>,
    mut ui: ActorUi,
) {
    let want = state.open && *mode.get() == crate::AppMode::Playing;
    let live = !ui.roots.is_empty();
    if want && !live {
        spawn_actor_ui(&mut commands);
        mem.chips_for = None;
        return;
    }
    if !want {
        if live {
            for e in ui.roots.iter() {
                commands.entity(e).despawn();
            }
        }
        return;
    }

    // Summary line.
    let count = |k: ActorSummaryKind| snapshot.actors.iter().filter(|n| n.kind == k).count();
    let pops = |m: WorkMode| snapshot.actors.iter().filter(|n| n.kind == ActorSummaryKind::Pop && n.work_mode == m).count();
    let summary = format!(
        "Day {} | {} governments | {} institutions | {} firms | {} pops ({} employed, {} subsistence, {} craft, {} independent)",
        snapshot.day,
        count(ActorSummaryKind::Government),
        count(ActorSummaryKind::Institution),
        count(ActorSummaryKind::Firm),
        count(ActorSummaryKind::Pop),
        pops(WorkMode::Employed),
        pops(WorkMode::Subsistence),
        pops(WorkMode::Craft),
        pops(WorkMode::Independent),
    );
    for mut t in ui.summary.iter_mut() {
        set_text(&mut t, &summary);
    }

    // Detail panel.
    let selected = state.selected.filter(|k| node_of(&snapshot, *k).is_some());
    let sel_node = selected.and_then(|k| node_of(&snapshot, k));
    let children: Vec<ActorKey> = selected
        .map(|k| snapshot.actors.iter().filter(|n| n.parent == Some(k)).map(|n| n.key).collect())
        .unwrap_or_default();
    for (mut t, field) in ui.texts.iter_mut() {
        let s = match (field, sel_node) {
            (ActorDetailText::Title, Some(n)) => n.name.clone(),
            (ActorDetailText::Title, None) => "Actor details".into(),
            (ActorDetailText::Kind, Some(n)) => format!("Type: {} {}", n.kind.name(), n.key.id()),
            (ActorDetailText::Role, Some(n)) => format!("Role: {}", n.work_mode.label()),
            (ActorDetailText::Wealth, Some(n)) => format!("Wealth: {}", fmt_num(n.wealth)),
            (ActorDetailText::Cash, Some(n)) => format!("Purse: {}", fmt_num(n.cash)),
            (ActorDetailText::Relative, Some(n)) => format!("Relative wealth: {:.0}%", n.relative_wealth * 100.0),
            (ActorDetailText::Households, Some(n)) if n.kind == ActorSummaryKind::Pop => format!("Households: {:.1} | Labor sold today: {}", n.households, fmt_num(n.labor_sold)),
            (ActorDetailText::Activity, Some(n)) => format!("Activity: {}", n.activity),
            (ActorDetailText::ParentTitle, Some(n)) => match n.parent {
                Some(_) if n.kind == ActorSummaryKind::Pop => "Employer (buys its labor)".into(),
                Some(_) => "Parent".into(),
                None => "Employer: none (follows its own point)".into(),
            },
            (ActorDetailText::WorkersTitle, Some(_)) => {
                let workers = children.iter().filter(|c| matches!(c, ActorKey::Pop(_))).count();
                let subs = children.len() - workers;
                if subs > 0 {
                    format!("Orbiting: {workers} workers, {subs} sub-actors")
                } else {
                    format!("Orbiting workers: {workers}")
                }
            }
            (ActorDetailText::Empty, None) => "Click a flier to inspect it. Click an employer or worker to jump to it.".into(),
            (ActorDetailText::Empty, Some(_)) => String::new(),
            (ActorDetailText::Counts, _) => format!("{} actors in this world", snapshot.actors.len()),
            _ => String::new(),
        };
        set_text(&mut t, &s);
    }

    let chips_key = (selected, children.clone(), sel_node.and_then(|n| n.parent));
    if mem.chips_for.as_ref() != Some(&chips_key) {
        mem.chips_for = Some(chips_key);
        for (e, kids) in ui.parents.iter() {
            if let Some(kids) = kids {
                for k in kids.iter() {
                    commands.entity(k).despawn();
                }
            }
            if let Some(p) = sel_node.and_then(|n| n.parent) {
                let text = name_of(&snapshot, p);
                let color = node_of(&snapshot, p).map(actor_color).unwrap_or(PAPER_SHADE);
                commands.entity(e).with_children(|c| chip(c, text, p, mix(color, CREAM, 0.5)));
            }
        }
        for (e, kids) in ui.workers.iter() {
            if let Some(kids) = kids {
                for k in kids.iter() {
                    commands.entity(k).despawn();
                }
            }
            commands.entity(e).with_children(|c| {
                for k in children.iter().take(24) {
                    let color = node_of(&snapshot, *k).map(actor_color).unwrap_or(PAPER_SHADE);
                    chip(c, name_of(&snapshot, *k), *k, mix(color, CREAM, 0.5));
                }
                if children.len() > 24 {
                    c.spawn(label(format!("+{} more", children.len() - 24), 12.0, 0x5E5952));
                }
            });
        }
    }

    // Labels: governments, institutions, firms, plus the selection group and hover.
    let hi = highlighted(&sim.fliers, selected);
    let want_labels: HashSet<ActorKey> = sim
        .fliers
        .iter()
        .filter(|f| f.kind != ActorKind::Pop || hi.contains(&f.key) || state.hovered == Some(f.key))
        .map(|f| f.key)
        .collect();
    let mut have: HashSet<ActorKey> = HashSet::new();
    for (e, l, _, _, _) in ui.labels.iter() {
        if want_labels.contains(&l.0) {
            have.insert(l.0);
        } else {
            commands.entity(e).despawn();
        }
    }
    for k in &want_labels {
        if !have.contains(k) {
            spawn_label(&mut commands, *k);
        }
    }

    let Ok((camera, cam_tf)) = ui.cameras.single() else { return };
    let mut placed: Vec<(f32, f32, f32, f32)> = Vec::new();
    // Flier bodies are obstacles too, so a label never covers a flier.
    let mut bodies: Vec<(f32, f32, f32, f32)> = Vec::new();
    for f in &sim.fliers {
        if let Ok(p) = camera.world_to_viewport(cam_tf, LENS_ORIGIN + f.pos) {
            let r = 7.0 + 6.0 * f.scale;
            bodies.push((p.x - r, p.y - r * 0.7, r * 2.0, r * 1.4));
        }
    }
    let overlaps = |x: f32, y: f32, w: f32, h: f32, list: &[(f32, f32, f32, f32)]| list.iter().any(|&(bx, by, bw, bh)| x < bx + bw && x + w > bx && y < by + bh && y + h > by);
    // Place bigger actors first so their labels win.
    let mut items: Vec<(Entity, ActorKey)> = ui.labels.iter().map(|(e, l, _, _, _)| (e, l.0)).collect();
    items.sort_by_key(|(_, k)| (k.kind() == ActorSummaryKind::Pop, k.kind() as u8, k.id()));
    let view_w = ui.windows.single().map(|w| w.width()).unwrap_or(1600.0);
    let panel_left = view_w - crate::FAVORITES_WIDTH - 16.0 - 300.0;
    for (e, key) in items {
        let Ok((_, _, mut node, mut vis, mut text)) = ui.labels.get_mut(e) else { continue };
        let Some(f) = sim.flier(key) else {
            *vis = Visibility::Hidden;
            continue;
        };
        let name = name_of(&snapshot, key);
        set_text(&mut text, &name);
        let Ok(p) = camera.world_to_viewport(cam_tf, LENS_ORIGIN + f.pos) else {
            *vis = Visibility::Hidden;
            continue;
        };
        let w = name.len() as f32 * 6.4 + 8.0;
        let h = 15.0;
        let gap = 8.0 + 5.0 * f.scale;
        // Candidate slots: above, below, right, left, then stacked further above/below.
        let mut candidates: Vec<(f32, f32)> = vec![
            (p.x - w / 2.0, p.y - gap - h),
            (p.x - w / 2.0, p.y + gap),
            (p.x + gap + 4.0, p.y - h / 2.0),
            (p.x - gap - 4.0 - w, p.y - h / 2.0),
        ];
        for k in 1..4 {
            candidates.push((p.x - w / 2.0, p.y - gap - h - k as f32 * (h + 1.0)));
            candidates.push((p.x - w / 2.0, p.y + gap + k as f32 * (h + 1.0)));
        }
        let mut chosen = None;
        for (x, y) in candidates {
            if x < 4.0 || x + w > panel_left || y < 104.0 || y + h > 690.0 {
                continue;
            }
            if !overlaps(x, y, w, h, &placed) && !overlaps(x, y, w, h, &bodies) {
                chosen = Some((x, y));
                break;
            }
        }
        match chosen {
            Some((x, y)) => {
                placed.push((x, y, w, h));
                node.left = px(x);
                node.top = px(y);
                *vis = Visibility::Inherited;
            }
            None => {
                *vis = Visibility::Hidden;
            }
        }
    }

    // Tooltip.
    let cursor = ui.windows.single().ok().and_then(|w| w.cursor_position());
    for (mut node, mut vis, mut text) in ui.tooltip.iter_mut() {
        match (state.hovered.and_then(|k| node_of(&snapshot, k)), cursor) {
            (Some(n), Some(c)) if state.hovered != selected => {
                let parent = n.parent.map(|p| format!(" | employer {}", name_of(&snapshot, p))).unwrap_or_default();
                set_text(&mut text, &format!("{} | {} | {} | wealth {}{}", n.name, n.kind.name(), n.work_mode.label(), fmt_num(n.wealth), parent));
                node.left = px(c.x + 14.0);
                node.top = px(c.y + 18.0);
                *vis = Visibility::Inherited;
            }
            _ => {
                if *vis != Visibility::Hidden {
                    *vis = Visibility::Hidden;
                }
            }
        }
    }
}

/// Nearest flier to a chart point, within `radius` (chart units), preferring
/// the closest in screen x/y and then depth.
pub fn flier_at(sim: &ActorSummarySim, point: Vec2, radius: f32) -> Option<ActorKey> {
    let mut best: Option<(f32, ActorKey)> = None;
    for f in &sim.fliers {
        let d = Vec2::new(f.pos.x, f.pos.y).distance(point) / f.scale.max(0.3);
        if d <= radius && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, f.key));
        }
    }
    best.map(|(_, k)| k)
}

pub const PICK_RADIUS: f32 = 0.55;

/// Hover and click picking on the Actor Summary.
#[allow(clippy::too_many_arguments)]
pub fn actor_pointer(
    buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<crate::MainCamera>>,
    hover: Res<bevy::picking::hover::HoverMap>,
    nodes: Query<(), With<Node>>,
    mut state: ResMut<ActorSummaryState>,
    sim: Res<ActorSummarySim>,
) {
    if !state.open {
        if state.hovered.is_some() {
            state.hovered = None;
        }
        return;
    }
    let over_ui = hover.values().any(|hits| hits.keys().any(|e| nodes.get(*e).is_ok()));
    let hit = if over_ui {
        None
    } else {
        let (Ok(window), Ok((camera, cam_tf))) = (windows.single(), cameras.single()) else { return };
        window
            .cursor_position()
            .and_then(|c| crate::lens_ui::cursor_on_chart(camera, cam_tf, c))
            .and_then(|p| flier_at(&sim, p, PICK_RADIUS))
    };
    if state.hovered != hit {
        state.hovered = hit;
    }
    if buttons.just_pressed(MouseButton::Left) && !over_ui && state.selected != hit {
        state.selected = hit;
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    fn world_nodes(days: usize) -> Vec<ActorNodeSnapshot> {
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        for _ in 0..days {
            state.advance_turn();
        }
        crate::sim_bridge::capture_actors(&state)
    }

    fn node(key: ActorKey, wealth: f64, rel: f64, parent: Option<ActorKey>, mode: WorkMode) -> ActorNodeSnapshot {
        ActorNodeSnapshot {
            key,
            name: format!("{key:?}"),
            kind: key.kind(),
            wealth,
            cash: wealth,
            relative_wealth: rel,
            parent,
            work_mode: mode,
            households: 5.0,
            workers: 0,
            labor_sold: 0.0,
            activity: String::new(),
            subsistence_rate: 0.0,
        }
    }

    #[test]
    fn snapshot_uses_real_wealth_and_labor_buyers() {
        let nodes = world_nodes(60);
        assert!(nodes.iter().any(|n| n.kind == ActorSummaryKind::Government));
        assert!(nodes.iter().any(|n| n.kind == ActorSummaryKind::Institution));
        assert!(nodes.iter().any(|n| n.kind == ActorSummaryKind::Firm));
        let employed: Vec<_> = nodes.iter().filter(|n| n.work_mode == WorkMode::Employed).collect();
        assert!(!employed.is_empty(), "some pops sell labor by day 60");
        for n in &employed {
            let p = n.parent.expect("employed pops have a labor buyer");
            assert!(nodes.iter().any(|m| m.key == p), "parent {p:?} is live");
        }
        for n in nodes.iter().filter(|n| matches!(n.work_mode, WorkMode::Subsistence | WorkMode::Craft)) {
            assert_eq!(n.parent, None, "subsistence/craft pops follow their own point");
        }
        assert!(nodes.iter().any(|n| n.work_mode == WorkMode::Subsistence));
        assert!(nodes.iter().any(|n| n.work_mode == WorkMode::Craft));
        for a in &nodes {
            for b in &nodes {
                if a.wealth > b.wealth + 1e-9 {
                    assert!(a.relative_wealth >= b.relative_wealth - 1e-12);
                }
            }
        }
        assert!(nodes.iter().all(|n| (0.0..=1.0).contains(&n.relative_wealth)));
    }

    #[test]
    fn wealthier_independent_actors_sit_above_poorer_ones() {
        let nodes = vec![
            node(ActorKey::Firm(1), 10.0, 0.1, None, WorkMode::Independent),
            node(ActorKey::Government(1), 900.0, 0.9, None, WorkMode::Independent),
            node(ActorKey::Institution(1), 100.0, 0.5, None, WorkMode::Independent),
            node(ActorKey::Pop(1), 20.0, 0.2, None, WorkMode::Subsistence),
        ];
        let anchors = wealth_anchors(&nodes);
        assert!(anchors[&ActorKey::Government(1)].y > anchors[&ActorKey::Institution(1)].y);
        assert!(anchors[&ActorKey::Institution(1)].y > anchors[&ActorKey::Pop(1)].y);
        assert!(anchors[&ActorKey::Pop(1)].y > anchors[&ActorKey::Firm(1)].y);
        let live = world_nodes(60);
        let anchors = wealth_anchors(&live);
        let own: Vec<_> = live.iter().filter(|n| n.parent.is_none()).collect();
        for a in &own {
            for b in &own {
                if a.relative_wealth > b.relative_wealth + 1e-9 {
                    assert!(anchors[&a.key].y > anchors[&b.key].y, "{:?} above {:?}", a.key, b.key);
                }
            }
        }
    }

    #[test]
    fn employed_pops_orbit_their_buyer_while_others_drift_lazily() {
        let nodes = vec![
            node(ActorKey::Firm(1), 500.0, 0.8, None, WorkMode::Independent),
            node(ActorKey::Pop(1), 10.0, 0.2, Some(ActorKey::Firm(1)), WorkMode::Employed),
            node(ActorKey::Pop(2), 10.0, 0.2, None, WorkMode::Subsistence),
            node(ActorKey::Pop(3), 10.0, 0.3, None, WorkMode::Craft),
        ];
        let mut sim = ActorSummarySim::default();
        sync_fliers(&mut sim, &nodes);
        assert_eq!(sim.flier(ActorKey::Pop(1)).unwrap().style, OrbitStyle::Tight);
        assert_eq!(sim.flier(ActorKey::Pop(2)).unwrap().style, OrbitStyle::Lazy);
        assert_eq!(sim.flier(ActorKey::Pop(3)).unwrap().style, OrbitStyle::Lazy);
        for _ in 0..120 {
            step_fliers(&mut sim, 1.0 / 60.0);
        }
        let mut max_d: f32 = 0.0;
        let mut worker_path = 0.0;
        let mut lazy_path = 0.0;
        let mut worker_prev = sim.flier(ActorKey::Pop(1)).unwrap().pos;
        let mut lazy_prev = sim.flier(ActorKey::Pop(2)).unwrap().pos;
        let mut rel_angles = Vec::new();
        for _ in 0..600 {
            step_fliers(&mut sim, 1.0 / 60.0);
            let firm = sim.flier(ActorKey::Firm(1)).unwrap().pos;
            let w = sim.flier(ActorKey::Pop(1)).unwrap().pos;
            max_d = max_d.max((w - firm).length());
            worker_path += (w - worker_prev).length();
            worker_prev = w;
            rel_angles.push((w - firm).xy());
            let l = sim.flier(ActorKey::Pop(2)).unwrap().pos;
            lazy_path += (l - lazy_prev).length();
            lazy_prev = l;
        }
        assert!(max_d < TIGHT_RADIUS + 0.45 + 0.6, "worker stays near employer: {max_d}");
        assert!(worker_path > lazy_path * 1.5, "worker {worker_path} lazy {lazy_path}");
        // The worker swings around the employer: its offset changes direction.
        let first = rel_angles[0];
        assert!(rel_angles.iter().any(|v| v.dot(first) < 0.0), "worker circles its employer");
        let lazy = sim.flier(ActorKey::Pop(2)).unwrap();
        assert!((lazy.pos - lazy.anchor).length() < LAZY_RADIUS * 1.6);

        // The employer moves: the worker follows its live position.
        {
            let i = sim.index_of(ActorKey::Firm(1)).unwrap();
            sim.fliers[i].anchor += Vec3::new(3.0, 2.0, 0.0);
        }
        for _ in 0..900 {
            step_fliers(&mut sim, 1.0 / 60.0);
        }
        let firm = sim.flier(ActorKey::Firm(1)).unwrap().pos;
        let w = sim.flier(ActorKey::Pop(1)).unwrap().pos;
        assert!((w - firm).length() < TIGHT_RADIUS + 1.1, "worker follows moved employer");
        assert!(firm.x > 1.0 || firm.y > 1.0);
    }

    #[test]
    fn packing_makes_shape_batches_and_selection_outlines() {
        let nodes = vec![
            node(ActorKey::Firm(1), 500.0, 0.8, None, WorkMode::Independent),
            node(ActorKey::Government(1), 800.0, 0.9, None, WorkMode::Independent),
            node(ActorKey::Institution(1), 300.0, 0.6, None, WorkMode::Independent),
            node(ActorKey::Pop(1), 10.0, 0.2, Some(ActorKey::Firm(1)), WorkMode::Employed),
            node(ActorKey::Pop(2), 10.0, 0.2, Some(ActorKey::Firm(1)), WorkMode::Employed),
            node(ActorKey::Pop(3), 10.0, 0.2, None, WorkMode::Subsistence),
        ];
        let mut sim = ActorSummarySim::default();
        sync_fliers(&mut sim, &nodes);
        step_fliers(&mut sim, 0.016);
        let mut packed = PackedActors::default();
        pack_actors(&sim.fliers, None, None, &mut packed);
        for kind in [ActorKind::Pop, ActorKind::Firm, ActorKind::Government, ActorKind::Institution] {
            assert!(!packed.bodies[kind.index()].is_empty(), "{kind:?} batch");
            assert!(packed.outlines[kind.index()].is_empty());
        }
        assert_eq!(packed.bodies[ActorKind::Pop.index()].len(), 3);
        // Every flier faces right (+X).
        for list in &packed.bodies {
            for inst in list {
                let q = Quat::from_array(inst.rotation);
                assert!((q * Vec3::Y).x > 0.0, "faces left to right");
            }
        }
        pack_actors(&sim.fliers, Some(ActorKey::Firm(1)), None, &mut packed);
        assert_eq!(packed.outlines[ActorKind::Firm.index()].len(), 1, "selected firm outlined");
        assert_eq!(packed.outlines[ActorKind::Pop.index()].len(), 2, "its workers outlined");
        pack_actors(&sim.fliers, Some(ActorKey::Pop(1)), None, &mut packed);
        assert_eq!(packed.outlines[ActorKind::Pop.index()].len(), 1);
        assert_eq!(packed.outlines[ActorKind::Firm.index()].len(), 1, "its employer outlined");
        let hi = highlighted(&sim.fliers, Some(ActorKey::Pop(2)));
        assert!(hi.contains(&ActorKey::Firm(1)) && hi.contains(&ActorKey::Pop(2)) && !hi.contains(&ActorKey::Pop(1)));
    }

    #[test]
    fn picking_finds_the_nearest_flier() {
        let nodes = vec![
            node(ActorKey::Firm(1), 500.0, 0.8, None, WorkMode::Independent),
            node(ActorKey::Pop(3), 10.0, 0.1, None, WorkMode::Subsistence),
        ];
        let mut sim = ActorSummarySim::default();
        sync_fliers(&mut sim, &nodes);
        step_fliers(&mut sim, 0.016);
        let f = sim.flier(ActorKey::Firm(1)).unwrap().pos;
        assert_eq!(flier_at(&sim, Vec2::new(f.x, f.y), PICK_RADIUS), Some(ActorKey::Firm(1)));
        assert_eq!(flier_at(&sim, Vec2::new(100.0, 100.0), PICK_RADIUS), None);
    }

    fn lifecycle_world() -> World {
        let mut world = World::new();
        world.insert_resource(crate::View::HomeHex);
        world.insert_resource(crate::CameraBlend(0.0));
        world.insert_resource(crate::good_details::ExpandedDetails::default());
        world.insert_resource(crate::tech_tree::TechTreeState::default());
        world.insert_resource(ActorSummaryState::default());
        world.insert_resource(State::new(crate::AppMode::Playing));
        world.insert_resource(crate::scene::BoardCache {
            quad: default(),
            ground_mesh: default(),
            ground_mat: default(),
            base_mat: default(),
            plate_mats: vec![default(); 8],
            sail_mat: default(),
            ship_mat: default(),
            smoke_mat: default(),
            flow_mesh: default(),
            flow_mat: default(),
            ring_mesh: default(),
            ring_mat: default(),
            images: Vec::new(),
        });
        world.insert_resource(crate::lens::LensCache {
            backdrop_mesh: default(),
            backdrop_mat: default(),
            anchor_ring: default(),
            anchor_dot: default(),
            anchor_ink: default(),
            anchor_paper: default(),
        });
        world.insert_resource(ActorMeshes { meshes: default() });
        world
            .run_system_once(|mut commands: Commands, cache: Res<crate::scene::BoardCache>| {
                crate::scene::spawn_board_entities(&mut commands, &cache, false);
                crate::spawn_sector_labels(&mut commands, false);
            })
            .unwrap();
        world
    }

    fn count<C: Component>(world: &mut World) -> usize {
        world.query_filtered::<Entity, With<C>>().iter(world).count()
    }

    fn actor_batches(world: &mut World) -> usize {
        world.query_filtered::<Entity, With<ActorBatch>>().iter(world).count()
    }

    fn lens_batches(world: &mut World) -> usize {
        world.query_filtered::<Entity, (With<BoidBatch>, Without<ActorBatch>)>().iter(world).count()
    }

    #[test]
    fn lifecycle_unloads_other_views_and_unloads_actor_summary_on_leave() {
        let mut w = lifecycle_world();
        assert_eq!(count::<crate::scene::BoardRoot>(&mut w), 1);
        w.resource_mut::<ActorSummaryState>().open = true;
        w.run_system_once(crate::sync_view_lifecycle).unwrap();
        assert_eq!(count::<crate::scene::BoardRoot>(&mut w), 0, "Home Hex unloads under the Actor Summary");
        assert_eq!(actor_batches(&mut w), 10, "five shapes + five outline batches");
        w.run_system_once(crate::sync_view_lifecycle).unwrap();
        assert_eq!(actor_batches(&mut w), 10, "no duplicate stage");

        w.resource_mut::<ActorSummaryState>().open = false;
        w.run_system_once(crate::sync_view_lifecycle).unwrap();
        assert_eq!(count::<ActorPiece>(&mut w), 0, "Actor Summary unloads when leaving");
        assert_eq!(count::<crate::scene::BoardRoot>(&mut w), 1, "Home Hex returns");

        // From the Market Lens.
        *w.resource_mut::<crate::View>() = crate::View::MarketLens;
        w.resource_mut::<crate::CameraBlend>().0 = 1.0;
        w.run_system_once(crate::sync_view_lifecycle).unwrap();
        assert_eq!(lens_batches(&mut w), 10);
        w.resource_mut::<ActorSummaryState>().open = true;
        w.run_system_once(crate::sync_view_lifecycle).unwrap();
        assert_eq!(lens_batches(&mut w), 0, "Market Lens unloads under the Actor Summary");
        assert_eq!(actor_batches(&mut w), 10);
        w.resource_mut::<ActorSummaryState>().open = false;
        w.run_system_once(crate::sync_view_lifecycle).unwrap();
        assert_eq!(actor_batches(&mut w), 0);
        assert_eq!(lens_batches(&mut w), 10, "Market Lens returns");
    }
}
