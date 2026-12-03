// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// A surface that covers the ground (a 3D Tiles tileset over the globe)
// replaces it where it is drawn, rather than fighting it pixel by pixel for
// the nearer depth: the two are the same place surveyed twice, a metre or so
// apart, and a depth test between them is z-fighting.
//
// Appended to `raster.wgsl`, whose vertex stage both entries share: the
// covering tiles first mark the pixels they cover, then the ground is
// rastered with a fragment stage that leaves those pixels alone. Where the
// covering surface has nothing, the ground is there, as it always was.

@group(2) @binding(0) var covered: texture_2d<f32>;

// Marks a pixel the covering surface reaches.
@fragment
fn fs_mark(in: Out) -> @location(0) vec4f {
    return vec4f(1.0);
}

// The ground, where nothing covers it.
@fragment
fn fs_uncovered(in: Out) -> @location(0) vec2u {
    if (textureLoad(covered, vec2u(in.clip.xy), 0).r > 0.5) {
        discard;
    }
    return in.id;
}
