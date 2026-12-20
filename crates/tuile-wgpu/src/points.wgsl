// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// Point clouds: each point a square facing the screen, drawn from one
// instance and six corners, placed as the ground's vertices are and tested
// against the depth they left. Unlit: a point's colour is what the source
// measured.

// The frame's view, as the ground reads it: only its matrix here.
struct ViewUniform {
    view_proj: mat4x4f,
}
@group(0) @binding(0) var<uniform> view: ViewUniform;

// The tile's uniform, as the ground reads it: its model and the remainder
// from the lattice point to the render origin (`tuile_core::stitch::placed`).
struct TileUniform {
    model: mat4x4f,
    stitch: vec4f,
    fine: vec4f,
}
@group(1) @binding(0) var<uniform> tile: TileUniform;

// The frame's point size law (`PointsFrame`).
// picture: x, y the picture's size in pixels; z the pixels a metre spans
//   at a depth of one metre; w the most pixels a point is drawn at.
// law: x 0 for a size in pixels, 1 for a size in metres; y the size in
//   pixels, or the scale on a cloud's spacing.
struct PointsFrame {
    picture: vec4f,
    law: vec4f,
}
@group(2) @binding(0) var<uniform> frame: PointsFrame;

// The cloud's own: x its spacing, metres.
struct CloudUniform {
    spacing: vec4f,
}
@group(3) @binding(0) var<uniform> cloud: CloudUniform;

struct VsIn {
    @builtin(vertex_index) corner: u32,
    @location(0) position: vec3f,
    @location(1) colour: vec4f,
}

struct VsOut {
    @builtin(position) clip: vec4f,
    @location(0) colour: vec4f,
}

// The sRGB transfer function, encoded to linear: the colours cross as the
// source stored them.
fn srgb_to_linear(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

// How many pixels across a point at depth `depth` is drawn.
fn size_px(depth: f32) -> f32 {
    var px = frame.law.y;
    if (frame.law.x > 0.5) {
        // Behind the eye, it is clipped whatever its size.
        px = select(1.0, cloud.spacing.x * frame.law.y * frame.picture.z / depth, depth > 0.0);
    }
    return clamp(px, 1.0, frame.picture.w);
}

@vertex
fn vs_points(in: VsIn) -> VsOut {
    let world = vec4f((tile.model * vec4f(in.position, 1.0)).xyz + tile.fine.xyz, 1.0);
    let centre = view.view_proj * world;
    // Two triangles: corners 0 1 2 and 3 4 5 of a square from (−1, −1) to
    // (1, 1).
    let i = in.corner;
    let x = select(-1.0, 1.0, i == 1u || i == 2u || i == 4u);
    let y = select(-1.0, 1.0, i == 2u || i == 4u || i == 5u);
    // Half the size in pixels is size / picture in clip units per w.
    let half = vec2f(x, y) * size_px(centre.w) / frame.picture.xy;
    var out: VsOut;
    out.clip = centre + vec4f(half * centre.w, 0.0, 0.0);
    out.colour = vec4f(srgb_to_linear(in.colour.rgb), in.colour.a);
    return out;
}

@fragment
fn fs_points(in: VsOut) -> @location(0) vec4f {
    // Drawn opaque: a translucent cloud's alpha is carried, not yet blended.
    return vec4f(in.colour.rgb, 1.0);
}
