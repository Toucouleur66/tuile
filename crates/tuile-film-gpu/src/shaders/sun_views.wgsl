// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The sun's maps by how far they reach: the two nearer, then the whole
// frame's. Layer `cascade · sun_maps(k) + map` of the texture.
const SUN_CASCADES: u32 = 3u;
fn sun_view_of(cascade: u32) -> mat4x4f {
    if (cascade == 0u) { return frame.sun_near[0]; }
    if (cascade == 1u) { return frame.sun_near[1]; }
    return frame.sun_view_proj;
}
fn sun_shape_of(cascade: u32) -> vec4f {
    if (cascade == 0u) { return frame.shadow_near[0]; }
    if (cascade == 1u) { return frame.shadow_near[1]; }
    return frame.shadow;
}
