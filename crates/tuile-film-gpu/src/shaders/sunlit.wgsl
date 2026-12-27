// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The sun's map, read: by the resolve for the ground and by overlays that
// receive shadows, the same way. A module that includes this declares
// `shadow_map: texture_depth_2d_array` and `shadow_samp: sampler_comparison`.

// How much of the sun reaches `p` (eye-relative, its normal `n`): 1 where
// nothing in the sun's map is nearer the sun, over 3×3 texels each read
// through the comparison's own bilinear filter.
//
// The point is moved off its surface by two texels before it is looked up,
// so that ground does not shade itself across the texel it falls in. And
// what the map does not hold is lit: beyond it nothing is known to stand
// before the sun, and unknown is never dark.
//
// `xy` is the sample's place in the supersampled picture: which of the
// sun's maps it reads (`sun_map_of`).
//
// Out of the finest map that holds the point, each handing over to the next
// one along the last two fifths of its reach.
fn sunlit(p: vec3f, n: vec3f, xy: vec2u) -> f32 {
    let away = length(p);
    var lit = 0.0;
    var left = 1.0;
    for (var c = 0u; c < SUN_CASCADES; c++) {
        let reach = sun_shape_of(c).w;
        if (away >= reach) { continue; }
        let seen = sunlit_in(c, p, n, xy);
        if (seen < 0.0) { continue; }
        let share = left * (1.0 - smoothstep(0.6 * reach, reach, away));
        lit += seen * share;
        left -= share;
        if (left <= 0.001) { break; }
    }
    return lit + left;
}

// The sun at `p` by the maps of one reach; under none where they do not
// hold it.
fn sunlit_in(cascade: u32, p: vec3f, n: vec3f, xy: vec2u) -> f32 {
    let map = sun_map_of(xy, frame.size.z);
    let shape = sun_shape_of(cascade);
    var at = sun_view_of(cascade) * vec4f(p + n * (2.0 * shape.y), 1.0);
    at = vec4f(at.xy + sun_map_shift(map, frame.size.z, shape.z), at.zw);
    let uv = vec2f(at.x, -at.y) * 0.5 + 0.5;
    let texel = 1.0 / shape.z;
    // The nearer maps answer only where all they read is theirs.
    let edge = select(0.0, 3.0 * texel, cascade + 1u < SUN_CASCADES);
    if (any(uv < vec2f(edge)) || any(uv > vec2f(1.0 - edge)) || at.z < 0.0 || at.z > 1.0) {
        return -1.0;
    }
    let layer = cascade * sun_maps(frame.size.z) + map;
    var lit = 0.0;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let to = uv + vec2f(f32(i), f32(j)) * texel;
            lit += textureSampleCompareLevel(shadow_map, shadow_samp, to, layer, at.z);
        }
    }
    return lit / 9.0;
}
