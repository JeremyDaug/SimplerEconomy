// GPU-instanced Market Lens boids. One draw call per actor shape (and one
// per shape for the selected flock's ink outline hulls). Each instance
// carries its world position, uniform scale, rotation, and linear color.
// The meshes' UV attribute is not read: the star and diamond meshes have
// no UVs.

import bevy_pbr::render::view_transformations::position_world_to_clip;

struct Vertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,

    @location(3) i_pos_scale: vec4<f32>,
    @location(4) i_rotation: vec4<f32>,
    @location(5) i_color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) color: vec4<f32>,
};

fn rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

@vertex
fn vertex(vertex: Vertex) -> VertexOutput {
    let local = rotate(vertex.i_rotation, vertex.position * vertex.i_pos_scale.w);
    let world = local + vertex.i_pos_scale.xyz;
    var out: VertexOutput;
    out.clip_position = position_world_to_clip(world);
    out.world_normal = rotate(vertex.i_rotation, vertex.normal);
    out.color = vertex.i_color;
    return out;
}

// Matte cartographic shading: soft directional light plus a warm ambient,
// no specular, so the flat print colors stay as authored.
@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let to_light = normalize(vec3<f32>(-10.0, 20.0, 10.0));
    let diffuse = max(dot(n, to_light), 0.0);
    let shade = 0.70 + 0.30 * diffuse;
    return vec4<f32>(in.color.rgb * shade, 1.0);
}

// Flat ink for the back-face outline hull.
@fragment
fn fragment_outline(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color.rgb, 1.0);
}
