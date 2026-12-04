// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// A stitched vertex's normal, folded onto the octahedron
// (`tuile_core::stitch::folded_normal`), unfolded: that function undone,
// operation for operation as `tuile_core::stitch::unfolded_normal`. A
// stitched vertex carries the folded normal in the first two of three
// floats and how far the ground is above it in the third.
fn unfolded_normal(e: vec2f) -> vec3f {
    var n = vec3f(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    let t = max(-n.z, 0.0);
    n.x += select(t, -t, n.x >= 0.0);
    n.y += select(t, -t, n.y >= 0.0);
    return normalize(n);
}
