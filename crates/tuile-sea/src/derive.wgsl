// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// What a tile's sea texture holds, derived on the GPU from the tile's
// water mask and the imagery it wears: per texel, the water colour the
// imagery has there (display bytes, black where it has none) and a depth
// (alpha, the log ladder `sea_depth_of` reads; 0 is land). The proof of
// concept's `loadBase()`, texel by texel, in two compute passes:
//
// - `sea_bake`, once per batch of imagery the tile binds: the imagery at
//   the texel, and whether it is water. The mask decides, except within a
//   band about its shoreline, where the imagery's colour does — the mask
//   has the terrain's texels, the imagery has its own, finer ones, and a
//   lagoon the mask calls land is sea.
// - `sea_derive`, once: the distance to the shore, the depth the colour
//   says capped by that distance so the sea bed leaves the beach gently,
//   the colour of the water about the texel, and the colour lent to the
//   land texels along the waterline so the texture filtered across it
//   stays the sea's.
//
// Prepended are the bindings (`derive_wgsl`): `derive` the parameters,
// `derive_samp`, `derive_imagery` the placement table, `derive_mask` (one
// channel, the coverage), `derive_out` the texture written, `derive_baked`
// the first pass's result read by the second, `derive_near{0..3}` the
// neighbours' masks past the west, east, north and south edges
// (`derive.neighbours` says which were lent, and where in them), and
// `derive_img{n}` the imagery slots.

const SEA_DERIVE_RINGS: u32 = 14u;
const SEA_DERIVE_DIRECTIONS: u32 = 16u;

fn sea_derive_to_srgb(c: vec3f) -> vec3f {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3f(0.0)), vec3f(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3f(0.0031308));
}

// One imagery layer over what is already there: `blend_layer`
// (tuile-core's raster.wgsl) for a compute pass, the level picked from the
// texel's own footprint rather than from screen derivatives.
fn sea_bake_layer(dst: vec4f, tex: texture_2d<f32>, uv: vec2f, slot: u32, grad: f32) -> vec4f {
    let coverage = derive_imagery.layers[2u * slot];
    let placement = derive_imagery.layers[2u * slot + 1u];
    let above = step(coverage.xy, uv);
    let below = step(uv, coverage.zw);
    let mask = above.x * above.y * below.x * below.y;
    let texel = textureSampleGrad(
        tex,
        derive_samp,
        uv * placement.zw + placement.xy,
        vec2f(grad * placement.z, 0.0),
        vec2f(0.0, grad * placement.w),
    );
    return vec4f(mix(dst.rgb, texel.rgb, mask * texel.a), dst.a + mask);
}

// Whether a colour of the imagery, display bytes, is water: blue and green
// against red, and blue not far under green — which keeps vegetation (green
// over blue) and sand (red over blue) on land. A neutral colour is surf
// where the mask has water, and concrete or a grey roof where it has not.
fn sea_water_coloured(c: vec3f, mask_water: bool) -> bool {
    let mn = min(c.r, min(c.g, c.b));
    let mx = max(c.r, max(c.g, c.b));
    if (mx - mn < 12.0) {
        return mask_water && mn > 150.0;
    }
    return c.b > c.r - 18.0 && c.g > c.r - 8.0 && c.b >= 0.78 * c.g;
}

// The mask's coverage at a place in the tile's uv square — or past one of
// its edges, in the neighbour's mask lent for that side, so that a shore
// just over the edge is seen and the sea bed leaves it as gently as any
// other. Past an edge with no neighbour lent, the tile's own edge stands
// for what is beyond it.
fn sea_mask_at(uv: vec2f) -> f32 {
    var side = -1;
    var q = uv;
    if (uv.x < 0.0) {
        side = 0;
        q.x += 1.0;
    } else if (uv.x > 1.0) {
        side = 1;
        q.x -= 1.0;
    } else if (uv.y < 0.0) {
        side = 2;
        q.y += 1.0;
    } else if (uv.y > 1.0) {
        side = 3;
        q.y -= 1.0;
    }
    if (side < 0) {
        return textureSampleLevel(derive_mask, derive_samp, uv, 0.0).r;
    }
    let lent = derive.neighbours[side];
    if (lent.w < 0.5) {
        return textureSampleLevel(derive_mask, derive_samp, clamp(uv, vec2f(0.0), vec2f(1.0)), 0.0).r;
    }
    let at = clamp(q, vec2f(0.0), vec2f(1.0)) * lent.z + lent.xy;
    switch side {
        case 0: { return textureSampleLevel(derive_near0, derive_samp, at, 0.0).r; }
        case 1: { return textureSampleLevel(derive_near1, derive_samp, at, 0.0).r; }
        case 2: { return textureSampleLevel(derive_near2, derive_samp, at, 0.0).r; }
        default: { return textureSampleLevel(derive_near3, derive_samp, at, 0.0).r; }
    }
}

@compute @workgroup_size(8, 8, 1)
fn sea_bake(@builtin(global_invocation_id) id: vec3u) {
    let side = u32(derive.size.x);
    if (id.x >= side || id.y >= side) {
        return;
    }
    let uv = (vec2f(id.xy) + 0.5) / f32(side);
    let grad = 1.0 / f32(side);
    var ground = vec4f(0.0);
    //#SEA_BAKE_SAMPLES
    let covered = ground.a > 0.5;
    // A later batch leaves what the first wrote where it brings nothing.
    if (!covered && derive.size.w == 0.0) {
        return;
    }
    let m = sea_mask_at(uv);
    var water = m >= 0.5;
    var colour = vec3f(0.0);
    if (covered) {
        colour = sea_derive_to_srgb(ground.rgb);
        // Within the band about the mask's shoreline the imagery decides:
        // a fraction of the tile, two texels of a full grid.
        let reach = derive.reach.x;
        var lo = m;
        var hi = m;
        for (var j = -1; j <= 1; j++) {
            for (var i = -1; i <= 1; i++) {
                let s = sea_mask_at(uv + vec2f(f32(i), f32(j)) * reach);
                lo = min(lo, s);
                hi = max(hi, s);
            }
        }
        if (lo < 0.5 && hi >= 0.5) {
            water = sea_water_coloured(colour * 255.0, water);
        }
    }
    textureStore(derive_out, vec2i(id.xy), vec4f(colour, select(0.0, 1.0, water)));
}

fn sea_baked(p: vec2i) -> vec4f {
    let last = i32(derive.size.x) - 1;
    return textureLoad(derive_baked, clamp(p, vec2i(0), vec2i(last)), 0);
}

// What is at a texel for the search for the shore: inside the tile what
// the bake wrote, its colour and whether it is water; past an edge the
// neighbour's mask, water or land, with no colour to lend.
fn sea_about(p: vec2i) -> vec4f {
    let side = i32(derive.size.x);
    if (p.x >= 0 && p.y >= 0 && p.x < side && p.y < side) {
        return sea_baked(p);
    }
    let uv = (vec2f(p) + 0.5) / f32(side);
    let edge = select(select(select(3, 2, uv.y < 0.0), 1, uv.x > 1.0), 0, uv.x < 0.0);
    if (derive.neighbours[edge].w < 0.5) {
        return sea_baked(p);
    }
    return vec4f(0.0, 0.0, 0.0, select(0.0, 1.0, sea_mask_at(uv) >= 0.5));
}

// The depth the proof of concept reads off a water colour, display bytes:
// a hundred and fifty metres in black water, a metre over bright sand,
// and the reef crest where the surf is white.
fn sea_depth_of_colour(c: vec3f) -> f32 {
    let t = clamp((c.g - 15.0) / 155.0, 0.0, 1.0);
    var d = 150.0 * pow(1.0 / 150.0, t);
    if (min(c.r, min(c.g, c.b)) > 150.0) {
        d = 0.3;
    }
    return d;
}

// The inverse of `sea_depth_of`: the byte of the log ladder, as a texel.
fn sea_depth_texel(depth: f32) -> f32 {
    let t = clamp(log(depth / 0.1) / log(2000.0), 0.0, 1.0);
    return (1.0 + 254.0 * t) / 255.0;
}

@compute @workgroup_size(8, 8, 1)
fn sea_derive(@builtin(global_invocation_id) id: vec3u) {
    let side = i32(derive.size.x);
    if (i32(id.x) >= side || i32(id.y) >= side) {
        return;
    }
    let p = vec2i(id.xy);
    let here = sea_baked(p);
    let water = here.a > 0.5;
    let texel_m = derive.size.y;
    // The nearest texel of the other kind — the shore. For water its
    // distance caps the depth; for land the water found lends its colour.
    let far = derive.reach.z;
    var d = far * 1.5;
    var lent = vec3f(0.0);
    var lent_any = false;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            if (i == 0 && j == 0) {
                continue;
            }
            let s = sea_about(p + vec2i(i, j));
            if ((s.a > 0.5) != water) {
                d = min(d, length(vec2f(f32(i), f32(j))));
                if (!lent_any && max(s.r, max(s.g, s.b)) > 0.0) {
                    lent = s.rgb;
                    lent_any = true;
                }
            }
        }
    }
    // Rings out to `far`, tighter near: the first ring at a texel and a
    // half, the last at `far`, geometric between.
    for (var k = 0u; k < SEA_DERIVE_RINGS; k++) {
        let r = 1.5 * pow(far / 1.5, f32(k) / f32(SEA_DERIVE_RINGS - 1u));
        if (r >= d) {
            break;
        }
        for (var a = 0u; a < SEA_DERIVE_DIRECTIONS; a++) {
            let ang = (f32(a) + 0.5 * f32(k % 2u)) * (6.2831853 / f32(SEA_DERIVE_DIRECTIONS));
            let q = p + vec2i(round(vec2f(cos(ang), sin(ang)) * r));
            let s = sea_about(q);
            if ((s.a > 0.5) != water) {
                d = min(d, r);
                if (!lent_any && max(s.r, max(s.g, s.b)) > 0.0) {
                    lent = s.rgb;
                    lent_any = true;
                }
            }
        }
    }
    let shore_m = d * texel_m;
    // The water colour about here — near, and wide at the blur's stride —
    // over water texels that have a colour only, so no land is ever dragged
    // into the sea.
    let stride = i32(derive.reach.y);
    var near = vec4f(0.0);
    var mid = vec4f(0.0);
    var wide = vec4f(0.0);
    for (var j = -4; j <= 4; j++) {
        for (var i = -4; i <= 4; i++) {
            let s = sea_baked(p + vec2i(i, j) * stride);
            let w = select(0.0, 1.0, s.a > 0.5 && max(s.r, max(s.g, s.b)) > 0.0);
            wide += vec4f(s.rgb, 1.0) * w;
            if (abs(i) <= 1 && abs(j) <= 1) {
                mid += vec4f(s.rgb, 1.0) * w;
                let n = sea_baked(p + vec2i(i, j));
                let wn = select(0.0, 1.0, n.a > 0.5 && max(n.r, max(n.g, n.b)) > 0.0);
                near += vec4f(n.rgb, 1.0) * wn;
            }
        }
    }
    if (!water) {
        // Land: no depth, and the water's colour about it — averaged, or
        // the nearest found — so the texture filtered across the waterline
        // stays the sea's.
        if (wide.a > 0.0) {
            lent = wide.rgb / wide.a;
        }
        textureStore(derive_out, p, vec4f(lent, 0.0));
        return;
    }
    // Open water where the imagery says nothing; else the colour's depth,
    // smoothed near and, away from the shore where the imagery is only a
    // patchwork of acquisitions, blurred wide so no wave stops on a seam.
    var depth = 150.0;
    var colour = vec3f(0.0);
    if (near.a > 0.0) {
        let c_near = near.rgb / near.a * 255.0;
        var c_wide = c_near;
        if (wide.a > 0.0) {
            c_wide = wide.rgb / wide.a * 255.0;
        }
        let blend = smoothstep(108.0, 324.0, shore_m);
        depth = mix(sea_depth_of_colour(c_near), sea_depth_of_colour(c_wide), blend);
        colour = c_near / 255.0;
        if (mid.a > 0.0) {
            colour = mid.rgb / mid.a;
        }
    }
    // The sea bed leaves the beach gently whatever the imagery's colour
    // right at the coast.
    let cap = 0.6 + 0.7 * (shore_m / 36.0) * (shore_m / 36.0);
    depth = min(depth, cap);
    textureStore(derive_out, p, vec4f(colour, sea_depth_texel(depth)));
}
