// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The colours a host lays over the ground (`ground_paint.rs`): sheets of one
// piece of the map, read straight down. Written into the ground's own module
// where its stage has a texture unit left for them, and nowhere else.
struct GroundPaint {
    anchor: vec4f,
    // In `w`: the tangent of the anchor's latitude, and one over the globe's
    // radii there, along the meridian and across it.
    east: vec4f,
    north: vec4f,
    up: vec4f,
    // One over the sheets' width, over the latitude's cosine, and over their
    // height; the square of how far from the anchor the ground under them
    // ends.
    map: vec4f,
    strength: vec4f,
}
@group(0) @binding(6) var<uniform> paint: GroundPaint;
@group(0) @binding(7) var paint_tex: texture_2d_array<f32>;

// Where on the sheets the place `d` from their anchor is: its longitude and
// Mercator latitude from the anchor's, to the second order in the distance.
// `ground_paint.rs`'s `place`.
fn paint_place(d: vec3f) -> vec2f {
    let z = dot(d, paint.up.xyz);
    var at = vec2f(dot(d, paint.east.xyz), dot(d, paint.north.xyz));
    // A summit stands farther from its neighbour than their feet do.
    at /= 1.0 + (z + dot(at, at) * 0.5 * paint.up.w) * paint.up.w;
    let lon = at.x * paint.up.w * paint.map.y * (1.0 + at.y * paint.east.w * paint.north.w);
    let lat = at.y * paint.north.w - 0.5 * at.x * at.x * paint.east.w * paint.up.w * paint.north.w;
    let m = lat * paint.map.y * (1.0 + 0.5 * lat * paint.east.w);
    return vec2f(0.5 + lon * paint.map.x, 0.5 - m * paint.map.z);
}

// `colour`, the ground's own at `world`, under the sheets: each over the ones
// before it, by its own cover and its strength. Their edge is as wide as a
// texel, or as the pixel where that is wider.
fn painted(colour: vec3f, world: vec3f) -> vec3f {
    let d = world - paint.anchor.xyz;
    let uv = paint_place(d);
    let across = dpdx(uv);
    let down = dpdy(uv);
    if (dot(paint.strength, vec4f(1.0)) <= 0.0 || dot(d, d) > paint.map.w) { return colour; }
    let edge = max(1.0 / vec2f(textureDimensions(paint_tex)), abs(across) + abs(down));
    let within = clamp(min(uv, 1.0 - uv) / edge, vec2f(0.0), vec2f(1.0));
    let share = within.x * within.y;
    if (share <= 0.0) { return colour; }
    var c = colour;
    for (var i = 0; i < 4; i++) {
        let strength = paint.strength[i] * share;
        if (strength > 0.0) {
            let p = textureSampleGrad(paint_tex, base_samp, uv, i, across, down);
            c = c * (1.0 - p.a * strength) + p.rgb * strength;
        }
    }
    return c;
}
