//! # GPU-Instanced Boids
//!
//! The Market Lens draws every boid through GPU instancing instead of one
//! ECS mesh entity per boid (plus one outline child each). There is one
//! batch entity per actor shape (point, brick, star, cylinder, diamond)
//! and one outline batch per shape for the selected flock's ink hull, so
//! the whole boid chart is at most ten entities and ten instanced draws.
//!
//! Each frame the lens packs InstanceData straight from LensState::boids;
//! flocks growing, shrinking, or being hidden never spawn or despawn
//! entities.
//!
//! The render half (BoidInstancePlugin) is only installed when the app
//! has a render sub-app, so headless unit tests run without a GPU.

use bevy::camera::visibility::NoFrustumCulling;
use bevy::prelude::*;

use crate::boids::ActorKind;
use crate::lens::{Boid, Flock, LensPiece, LENS_ORIGIN, OUTLINE_SCALE};
use crate::palette::{hex, CREAM, INK};

/// Per-instance data uploaded to the GPU. Layout matches the vertex
/// attributes in assets/shaders/boid_instanced.wesl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct InstanceData {
    /// World position (xyz) and uniform scale (w).
    pub pos_scale: [f32; 4],
    /// Rotation quaternion (x, y, z, w).
    pub rotation: [f32; 4],
    /// Linear RGBA color.
    pub color: [f32; 4],
}

/// Instance list of one batch entity.
#[derive(Component, Clone, Debug, Default, Deref, DerefMut)]
pub struct InstanceMaterialData(pub Vec<InstanceData>);

/// Which actor shape a batch draws, and whether it draws outline hulls.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoidBatch {
    pub kind: ActorKind,
    pub outline: bool,
}

/// How a flock's boids are tinted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Normal,
    Dim,
    Selected,
}

/// The packed instance lists, indexed by actor kind.
#[derive(Resource, Clone, Debug, Default)]
pub struct PackedBoids {
    pub bodies: [Vec<InstanceData>; 5],
    pub outlines: [Vec<InstanceData>; 5],
}

fn mix(a: u32, b: u32, t: f32) -> Color {
    hex(a).mix(&hex(b), t)
}

/// Linear color of a good's boids for a look, matching the old per-boid
/// StandardMaterial colors (selected is lightened and slightly emissive).
pub fn look_color(color: u32, look: Look) -> [f32; 4] {
    let lin = |c: Color| LinearRgba::from(c);
    let base = match look {
        Look::Selected => {
            let c = lin(mix(color, 0xFFFFFF, 0.18));
            let e = lin(hex(color));
            LinearRgba::rgb(c.red + e.red * 0.12, c.green + e.green * 0.12, c.blue + e.blue * 0.12)
        }
        Look::Dim => lin(mix(color, CREAM, 0.6)),
        Look::Normal => lin(hex(color)),
    };
    [base.red, base.green, base.blue, 1.0]
}

/// The look of a flock given the selected and hovered slots.
pub fn flock_look(slot: usize, selected_slot: Option<usize>, hovered_slot: Option<usize>) -> Look {
    if selected_slot == Some(slot) {
        Look::Selected
    } else if selected_slot.is_some() {
        Look::Dim
    } else if hovered_slot == Some(slot) {
        Look::Selected
    } else {
        Look::Normal
    }
}

/// Builds the per-shape instance lists from the live boids. color_of
/// gives a flock slot's display color.
pub fn pack_instances(
    boids: &[Boid],
    flocks: &[Flock],
    selected_slot: Option<usize>,
    hovered_slot: Option<usize>,
    color_of: impl Fn(usize) -> u32,
    out: &mut PackedBoids,
) {
    for list in out.bodies.iter_mut().chain(out.outlines.iter_mut()) {
        list.clear();
    }
    let ink = {
        let c = LinearRgba::from(hex(INK));
        [c.red, c.green, c.blue, 1.0]
    };
    for b in boids {
        let kind = b.kind.index();
        let sel = selected_slot == Some(b.flock);
        let size = flocks.get(b.flock).map(|f| f.size).unwrap_or(1.0);
        let scale = b.scale.max(0.001) * size * if sel { 1.15 } else { 1.0 };
        let pos = LENS_ORIGIN + b.pos;
        // Meshes point along local +Y; face the velocity but never backward.
        let rot = Quat::from_rotation_arc(Vec3::Y, crate::boids::forward_facing(b.vel));
        let look = flock_look(b.flock, selected_slot, hovered_slot);
        out.bodies[kind].push(InstanceData {
            pos_scale: [pos.x, pos.y, pos.z, scale],
            rotation: rot.to_array(),
            color: look_color(color_of(b.flock), look),
        });
        if sel {
            out.outlines[kind].push(InstanceData {
                pos_scale: [pos.x, pos.y, pos.z, scale * OUTLINE_SCALE],
                rotation: rot.to_array(),
                color: ink,
            });
        }
    }
}

/// Spawns the ten batch entities (five shapes, five outline hulls).
pub fn spawn_batches(commands: &mut Commands, meshes: &crate::lens::ActorMeshes) {
    for kind in ActorKind::ALL {
        for outline in [false, true] {
            commands.spawn((
                LensPiece,
                BoidBatch { kind, outline },
                InstanceMaterialData::default(),
                Mesh3d(meshes.get(kind)),
                Transform::default(),
                Visibility::Hidden,
                NoFrustumCulling,
                ::bevy::render::sync_world::SyncToRenderWorld::default(),
            ));
        }
    }
}

/// Copies packed lists into the batch entities, only writing changed lists.
pub fn write_batches<F: bevy::ecs::query::QueryFilter>(packed: &PackedBoids, batches: &mut Query<(&BoidBatch, &mut InstanceMaterialData), F>) {
    for (batch, mut data) in batches.iter_mut() {
        let want = if batch.outline { &packed.outlines[batch.kind.index()] } else { &packed.bodies[batch.kind.index()] };
        if data.0 != *want {
            data.0.clone_from(want);
        }
    }
}

pub use render::BoidInstancePlugin;

mod render {
    use super::{BoidBatch, InstanceData, InstanceMaterialData};
    use ::bevy::camera::visibility::ViewVisibility;
    use bevy::core_pipeline::core_3d::{Opaque3d, Opaque3dBatchSetKey, Opaque3dBinKey};
    use bevy::ecs::{
        query::QueryItem,
        system::{lifetimeless::*, SystemParamItem},
    };
    use bevy::mesh::{MeshVertexBufferLayoutRef, VertexBufferLayout};
    use bevy::pbr::{MeshPipeline, MeshPipelineKey, MeshPipelineSystems, RenderMeshInstances, SetMeshBindGroup, SetMeshViewBindGroup, SetMeshViewBindingArrayBindGroup};
    use bevy::prelude::*;
    use bevy::render::{
        extract_component::{ExtractComponent, ExtractComponentPlugin},
        mesh::{allocator::MeshAllocator, allocator::MeshSlabs, RenderMesh, RenderMeshBufferInfo},
        render_asset::RenderAssets,
        render_phase::{
            AddRenderCommand, BinnedRenderPhaseType, DrawFunctions, InputUniformIndex, PhaseItem, RenderCommand,
            RenderCommandResult, SetItemPipeline, TrackedRenderPass, ViewBinnedRenderPhases,
        },
        render_resource::*,
        renderer::RenderDevice,
        sync_component::SyncComponent,
        sync_world::MainEntity,
        Render, RenderApp, RenderStartup, RenderSystems,
    };

    const SHADER: &str = "shaders/boid_instanced.wesl";

    /// Installs GPU instancing for the boid batches, if rendering exists.
    pub struct BoidInstancePlugin;

    impl Plugin for BoidInstancePlugin {
        fn build(&self, app: &mut App) {
            if app.get_sub_app(RenderApp).is_none() {
                return;
            }
            app.add_plugins((
                ExtractComponentPlugin::<InstanceMaterialData>::default(),
                ExtractComponentPlugin::<BoidBatch>::default(),
            ));
            let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
            render_app
                .add_render_command::<Opaque3d, DrawBoidBatch>()
                .init_resource::<SpecializedMeshPipelines<BoidPipeline>>()
                .add_systems(RenderStartup, init_pipeline.after(MeshPipelineSystems))
                .add_systems(
                    Render,
                    (
                        queue_batches.in_set(RenderSystems::QueueMeshes),
                        prepare_instance_buffers.in_set(RenderSystems::PrepareResources),
                    ),
                );
        }
    }

    impl SyncComponent<RenderApp> for InstanceMaterialData {
        type Target = Self;
    }

    impl ExtractComponent<RenderApp> for InstanceMaterialData {
        type QueryData = &'static InstanceMaterialData;
        type QueryFilter = ();
        type Out = Self;
        fn extract_component(item: QueryItem<'_, '_, Self::QueryData>) -> Option<Self> {
            Some(InstanceMaterialData(item.0.clone()))
        }
    }

    impl SyncComponent<RenderApp> for BoidBatch {
        type Target = Self;
    }

    impl ExtractComponent<RenderApp> for BoidBatch {
        type QueryData = &'static BoidBatch;
        type QueryFilter = ();
        type Out = Self;
        fn extract_component(item: QueryItem<'_, '_, Self::QueryData>) -> Option<Self> {
            Some(*item)
        }
    }

    #[derive(Component)]
    struct InstanceBuffer {
        buffer: Buffer,
        length: usize,
    }

    fn prepare_instance_buffers(mut commands: Commands, query: Query<(Entity, &InstanceMaterialData)>, device: Res<RenderDevice>) {
        for (entity, data) in &query {
            if data.is_empty() {
                commands.entity(entity).remove::<InstanceBuffer>();
                continue;
            }
            let buffer = device.create_buffer_with_data(&BufferInitDescriptor {
                label: Some("boid instance buffer"),
                contents: bytemuck::cast_slice(data.as_slice()),
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            });
            commands.entity(entity).insert(InstanceBuffer { buffer, length: data.len() });
        }
    }

    #[derive(Resource)]
    struct BoidPipeline {
        shader: Handle<Shader>,
        mesh_pipeline: MeshPipeline,
    }

    fn init_pipeline(mut commands: Commands, asset_server: Res<AssetServer>, mesh_pipeline: Res<MeshPipeline>) {
        commands.insert_resource(BoidPipeline { shader: asset_server.load(SHADER), mesh_pipeline: mesh_pipeline.clone() });
    }

    /// Pipeline key: the mesh key plus whether this is an outline hull.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    struct BoidKey {
        mesh: MeshPipelineKey,
        outline: bool,
    }

    impl SpecializedMeshPipeline for BoidPipeline {
        type Key = BoidKey;

        fn specialize(&self, key: Self::Key, layout: &MeshVertexBufferLayoutRef) -> Result<RenderPipelineDescriptor, SpecializedMeshPipelineError> {
            // Specialize as an opaque mesh so depth is written and tested.
            let opaque_key = key.mesh.difference(MeshPipelineKey::BLEND_RESERVED_BITS);
            let mut descriptor = self.mesh_pipeline.specialize(opaque_key, layout)?;
            descriptor.label = Some(if key.outline { "boid_outline_instanced".into() } else { "boid_instanced".into() });
            descriptor.vertex.shader = self.shader.clone();
            descriptor.vertex.entry_point = Some("vertex".into());
            descriptor.vertex.buffers.push(VertexBufferLayout {
                array_stride: size_of::<InstanceData>() as u64,
                step_mode: VertexStepMode::Instance,
                attributes: vec![
                    VertexAttribute { format: VertexFormat::Float32x4, offset: 0, shader_location: 3 },
                    VertexAttribute { format: VertexFormat::Float32x4, offset: 16, shader_location: 4 },
                    VertexAttribute { format: VertexFormat::Float32x4, offset: 32, shader_location: 5 },
                ],
            });
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader = self.shader.clone();
                fragment.entry_point = Some(if key.outline { "fragment_outline".into() } else { "fragment".into() });
                for target in fragment.targets.iter_mut().flatten() {
                    target.blend = None;
                }
            }
            if let Some(depth) = descriptor.depth_stencil.as_mut() {
                depth.depth_write_enabled = Some(true);
            }
            descriptor.primitive.cull_mode = Some(if key.outline { Face::Front } else { Face::Back });
            Ok(descriptor)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_batches(
        draw_functions: Res<DrawFunctions<Opaque3d>>,
        pipeline: Res<BoidPipeline>,
        mut pipelines: ResMut<SpecializedMeshPipelines<BoidPipeline>>,
        pipeline_cache: Res<PipelineCache>,
        meshes: Res<RenderAssets<RenderMesh>>,
        render_mesh_instances: Res<RenderMeshInstances>,
        batches: Query<(Entity, &MainEntity, &BoidBatch, Option<&ViewVisibility>, &InstanceMaterialData)>,
        mut phases: ResMut<ViewBinnedRenderPhases<Opaque3d>>,
        views: Query<&bevy::render::view::ExtractedView>,
        view_keys: Res<bevy::pbr::ViewKeyCache>,
    ) {
        let draw = draw_functions.read().id::<DrawBoidBatch>();
        for view in &views {
            let Some(phase) = phases.get_mut(&view.retained_view_entity) else { continue };
            let Some(&view_key) = view_keys.get(&view.retained_view_entity) else { continue };
            for (entity, main_entity, batch, visible, data) in &batches {
                let visible = visible.is_none_or(|v| v.get());
                // Binned phases keep items across frames, so always clear
                // last frame's entry before deciding whether to add it.
                phase.remove(*main_entity);
                if !visible || data.is_empty() {
                    continue;
                }
                let Some(mesh_instance) = render_mesh_instances.render_mesh_queue_data(*main_entity) else { continue };
                let Some(mesh) = meshes.get(mesh_instance.mesh_asset_id()) else { continue };
                let key = BoidKey {
                    mesh: view_key
                        | MeshPipelineKey::from_primitive_topology_and_strip_index(mesh.primitive_topology(), mesh.index_format()),
                    outline: batch.outline,
                };
                let Ok(pipeline_id) = pipelines.specialize(&pipeline_cache, &pipeline, key, &mesh.layout) else { continue };
                phase.add(
                    Opaque3dBatchSetKey {
                        pipeline: pipeline_id,
                        draw_function: draw,
                        material_bind_group_index: None,
                        slabs: MeshSlabs::default(),
                        lightmap_slab: None,
                    },
                    Opaque3dBinKey { asset_id: mesh_instance.mesh_asset_id().untyped() },
                    (entity, *main_entity),
                    InputUniformIndex::default(),
                    BinnedRenderPhaseType::NonMesh,
                );
            }
        }
    }

    type DrawBoidBatch = (
        SetItemPipeline,
        SetMeshViewBindGroup<0>,
        SetMeshViewBindingArrayBindGroup<1>,
        SetMeshBindGroup<2>,
        DrawInstanced,
    );

    struct DrawInstanced;

    impl<P: PhaseItem> RenderCommand<P> for DrawInstanced {
        type Param = (SRes<RenderAssets<RenderMesh>>, SRes<RenderMeshInstances>, SRes<MeshAllocator>);
        type ViewQuery = ();
        type ItemQuery = Read<InstanceBuffer>;

        fn render<'w>(
            item: &P,
            _view: (),
            instance_buffer: Option<&'w InstanceBuffer>,
            (meshes, render_mesh_instances, mesh_allocator): SystemParamItem<'w, '_, Self::Param>,
            pass: &mut TrackedRenderPass<'w>,
        ) -> RenderCommandResult {
            let mesh_allocator = mesh_allocator.into_inner();
            let Some(mesh_instance) = render_mesh_instances.render_mesh_queue_data(item.main_entity()) else {
                return RenderCommandResult::Skip;
            };
            let Some(gpu_mesh) = meshes.into_inner().get(mesh_instance.mesh_asset_id()) else {
                return RenderCommandResult::Skip;
            };
            let Some(instances) = instance_buffer else { return RenderCommandResult::Skip };
            let Some(vertices) = mesh_allocator.mesh_vertex_slice(&mesh_instance.mesh_asset_id()) else {
                return RenderCommandResult::Skip;
            };
            pass.set_vertex_buffer(0, vertices.buffer.slice(..));
            pass.set_vertex_buffer(1, instances.buffer.slice(..));
            match &gpu_mesh.buffer_info {
                RenderMeshBufferInfo::Indexed { index_format, count } => {
                    let Some(indices) = mesh_allocator.mesh_index_slice(&mesh_instance.mesh_asset_id()) else {
                        return RenderCommandResult::Skip;
                    };
                    pass.set_index_buffer(indices.buffer.slice(..), *index_format);
                    pass.draw_indexed(
                        indices.range.start..(indices.range.start + count),
                        vertices.range.start as i32,
                        0..instances.length as u32,
                    );
                }
                RenderMeshBufferInfo::NonIndexed => {
                    pass.draw(vertices.range.clone(), 0..instances.length as u32);
                }
            }
            RenderCommandResult::Success
        }
    }
}
