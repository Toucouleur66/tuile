// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// The air between the eye and the ground, worked out once a frame at a
// table's nodes rather than once a fragment: an aerial perspective table
// after Hillaire 2020 (§5.5), its nodes the very march a fragment made
// (`air_between`), so that the table agrees with it exactly at every node
// and a fragment reads it between them.
//
// Its nodes are not laid along lines of sight but over the ground: points
// at a height over the air's sphere (AERIAL_SLICES layers, from a sea's
// depth to over the highest summits, closest about the sea), at an azimuth
// about the eye's up (AERIAL_WIDTH columns, all the way round, spread by
// the sun's azimuth), and at a
// distance from the eye (AERIAL_HEIGHT rows, from straight under or over
// the eye to the farthest a point at that height can be seen: the eye's
// horizon and the point's own, bunched towards it as the sky-view's rows
// are towards its horizon). The air up to a point is a smooth function of
// where the point is, and the ground a fragment draws lies between these
// layers: a fragment reads its air between the eight nodes about it,
// wherever it is, under the eye or on the limb, in a valley or on a
// summit seen over the sea's horizon. Nothing of it is the camera's: it
// holds every direction, and turning the camera reads another part of it.
//
// One 2D texture: its layers side by side, AERIAL_GRID a row of tiles of
// AERIAL_WIDTH by AERIAL_HEIGHT texels; the veil — the light the air
// scatters towards the eye, in the renderer's units — in the top half,
// the optical depth of what it lets through in the bottom half. The depth,
// not the transmittance: along a line of sight that grazes the planet the
// transmittance falls exponentially with the point's height and distance,
// and read linearly between nodes it came out far too clear at the limb
// (0.040 read for 0.023 marched, 21 code values, from 500 km); the depth
// is the sum the march makes, close to linear between nodes, and the
// transmittance is its exponential once read. Filtered by the sampler within
// a layer: one texture unit against the ground's imagery, and half floats
// — the veil is pre-exposed, as the picture is, so a night's air keeps its
// digits.
//
// Prepended by `gpu::aerial_wgsl`: AERIAL_WIDTH, AERIAL_HEIGHT,
// AERIAL_SLICES and AERIAL_GRID. Included after `hillaire.wgsl`; `air_seen`
// reads `aerial_lut` and `lut_sampler`, which only a module that reads the
// table has to bind.

// The layers' heights reach this far under and over the sphere, metres:
// the highest summits, and the ellipsoid's own departure from the sphere
// osculating it under the eye, a few kilometres at the limb.
const AERIAL_REACH: f32 = 12000.0;

// The eye's frame: its up, from the sphere's centre, and an east and a
// north about it — the same for the table's maker and its reader, both
// from the frame's uniform.
struct AerialFrame {
    up: vec3f,
    east: vec3f,
    north: vec3f,
}

fn aerial_frame() -> AerialFrame {
    var f: AerialFrame;
    f.up = -normalize(atmosphere.centre.xyz);
    var axis = vec3f(0.0, 0.0, 1.0);
    if (abs(f.up.z) > 0.9) { axis = vec3f(1.0, 0.0, 0.0); }
    f.east = normalize(cross(axis, f.up));
    f.north = cross(f.up, f.east);
    return f;
}

// The layer at the sphere itself, counted from the deepest: fewer layers
// under it, where only the ellipsoid's departure from the sphere reaches,
// than over it, where the ground stands and the air is lit.
const AERIAL_SPHERE_LAYER: f32 = 7.0;

// The height of the layer coordinate `v` (0 the deepest layer, 1 the
// highest), and its inverse: the layers closest about the sphere, where
// the air is densest and changes fastest with height — a square on each
// side of it, whose slope is nought at the sphere on both: one smooth law.
fn aerial_layer_height(v: f32) -> f32 {
    let v0 = AERIAL_SPHERE_LAYER / f32(AERIAL_SLICES - 1u);
    if (v < v0) {
        let w = (v0 - v) / v0;
        return -AERIAL_REACH * w * w;
    }
    let w = (v - v0) / (1.0 - v0);
    return AERIAL_REACH * w * w;
}

fn aerial_layer_of(height: f32) -> f32 {
    let v0 = AERIAL_SPHERE_LAYER / f32(AERIAL_SLICES - 1u);
    let w = sqrt(clamp(abs(height) / AERIAL_REACH, 0.0, 1.0));
    if (height < 0.0) { return v0 * (1.0 - w); }
    return v0 + (1.0 - v0) * w;
}

// The columns' azimuths, counted from the sun's (`aerial_sun_azimuth`):
// more of them where the veil turns fastest with the azimuth. The share of
// the columns about an azimuth `δ` from the sun's goes as
// 1 + a₁ cos δ + a₂ cos 2δ: `a₁` more towards the sun than away from it,
// `a₂` (negative) more across the sun's direction than along it — where,
// seen from orbit, the terminator crosses the columns. Nought and −0.4:
// across the sun 1.4 times the even spread, along it 0.6; −0.3 to −0.5 hold
// `tests/aerial_table.rs` alike. A smooth law all the way round, the same
// for the table's maker and its reader.
const AERIAL_SUN_WARP: vec2f = vec2f(0.0, -0.4);

// The sun's azimuth in the eye's frame (`AerialFrame`).
fn aerial_sun_azimuth(f: AerialFrame) -> f32 {
    return atan2(dot(atmosphere.sun.xyz, f.north), dot(atmosphere.sun.xyz, f.east));
}

// The column coordinate (0 to 1) of an azimuth `delta` from the sun's
// (−π to π): the integral of the columns' share.
fn aerial_column_of(delta: f32) -> f32 {
    let a = AERIAL_SUN_WARP;
    return (delta + a.x * sin(delta) + 0.5 * a.y * sin(2.0 * delta)) / (2.0 * ATMOSPHERE_PI) + 0.5;
}

// Its inverse: the azimuth from the sun's of the column coordinate `x`,
// by Newton's steps from the even spread — the share is never under
// 1 − |a₁| − |a₂|, so each step closes on it.
fn aerial_column_azimuth(x: f32) -> f32 {
    let a = AERIAL_SUN_WARP;
    var delta = ATMOSPHERE_PI * (2.0 * x - 1.0);
    for (var i = 0; i < 8; i++) {
        let share = 1.0 + a.x * cos(delta) + a.y * cos(2.0 * delta);
        delta = clamp(delta - (aerial_column_of(delta) - x) * 2.0 * ATMOSPHERE_PI / share, -ATMOSPHERE_PI, ATMOSPHERE_PI);
    }
    return delta;
}

// Where a layer's rows reach, for a layer `height` metres over the sphere,
// seen from the eye: its points from straight under the eye (or over it,
// for a layer over the eye) out to where its lines of sight graze it — the
// first of its rows, down to AERIAL_SPLIT, spread evenly in the angle from
// the eye's nadir (or zenith), and bunched towards that grazing line — then
// past it out to the farthest of its points that can be seen over the
// sphere — the rest, by distance, bunched towards that farthest point.
// The eye's height from the CPU, in f64 there: from the centre's distance
// f32 would lose metres to the radius.
struct AerialLayer {
    // (ρ² − (R + H)²): positive for a layer under the eye.
    c: f32,
    rho: f32,
    // The zenith angles the first rows run between, and the distance of
    // the last of them; the farthest point's distance.
    theta0: f32,
    theta1: f32,
    t1: f32,
    t_far: f32,
}

// The rows' share of a layer spread by angle; the rest by distance.
const AERIAL_SPLIT: f32 = 0.6666667;

fn aerial_layer(height: f32) -> AerialLayer {
    let h = max(atmosphere.sun.w, 0.0);
    let radius = atmosphere.centre.w;
    var l: AerialLayer;
    l.rho = radius + h;
    l.c = (h - height) * (2.0 * radius + h + height);
    let low = max(height, 0.0);
    l.t_far = sqrt(h * (2.0 * radius + h)) + sqrt(low * (2.0 * radius + low));
    if (l.c > 0.0) {
        // Under the eye: from its nadir to where a line of sight grazes it.
        l.theta0 = ATMOSPHERE_PI;
        l.t1 = sqrt(l.c);
        l.theta1 = acos(clamp(-l.t1 / l.rho, -1.0, 1.0));
        l.t_far = max(l.t_far, l.t1 * 1.0001 + 1.0);
    } else {
        // Over it: from its zenith to its farthest point.
        l.theta0 = 0.0;
        l.t_far = max(l.t_far, -l.c / (2.0 * l.rho) + 1.0);
        l.t1 = l.t_far;
        l.theta1 = acos(aerial_cosine(l, l.t1));
    }
    return l;
}

// The cosine of the zenith angle of the layer's point `t` from the eye:
// (R + H)² = ρ² + t² + 2 t ρ μ.
fn aerial_cosine(l: AerialLayer, t: f32) -> f32 {
    return clamp((-l.c - t * t) / (2.0 * max(t, 1e-3) * l.rho), -1.0, 1.0);
}

// The layer's point at row coordinate `u` (0 to 1): its distance from the
// eye and the cosine of its zenith angle.
fn aerial_row_point(l: AerialLayer, u: f32) -> vec2f {
    if (u <= AERIAL_SPLIT) {
        let theta = l.theta0 + (l.theta1 - l.theta0) * aerial_share(u / AERIAL_SPLIT);
        let mu = cos(theta);
        let disc = max(l.rho * l.rho * mu * mu - l.c, 0.0);
        var t: f32;
        if (l.c > 0.0) {
            // The near root as the product of the roots over the far one.
            t = l.c / max(-l.rho * mu + sqrt(disc), 1e-3);
        } else {
            t = -l.rho * mu + sqrt(disc);
        }
        return vec2f(t, mu);
    }
    let b = (u - AERIAL_SPLIT) / (1.0 - AERIAL_SPLIT);
    let t = l.t1 + (l.t_far - l.t1) * aerial_share(b);
    return vec2f(t, aerial_cosine(l, t));
}

// The row coordinate of the layer's point `t` from the eye.
fn aerial_row_at(l: AerialLayer, t: f32) -> f32 {
    if (t <= l.t1) {
        let theta = acos(aerial_cosine(l, t));
        let a = aerial_row_of((theta - l.theta0) / (l.theta1 - l.theta0));
        return a * AERIAL_SPLIT;
    }
    let b = aerial_row_of((t - l.t1) / (l.t_far - l.t1));
    return AERIAL_SPLIT + b * (1.0 - AERIAL_SPLIT);
}

// The share at the coordinate `u` (0 to 1) of a span bunched towards its
// far end, where a line of sight grazes and its air changes fastest — and
// `aerial_row_of` its inverse.
fn aerial_share(u: f32) -> f32 {
    let v = 1.0 - u;
    return 1.0 - v * v;
}

fn aerial_row_of(share: f32) -> f32 {
    return 1.0 - sqrt(1.0 - clamp(share, 0.0, 1.0));
}

// How many rows of texels the veil's half of the table has.
fn aerial_half_rows() -> u32 {
    return AERIAL_HEIGHT * (AERIAL_SLICES / AERIAL_GRID);
}

// The point of the table's node at column `i`, row `j` of layer `k`, from
// the eye: at its azimuth, its distance and its height over the sphere.
fn aerial_point(i: u32, j: u32, k: u32, f: AerialFrame) -> vec3f {
    let l = aerial_layer(aerial_layer_height(f32(k) / f32(AERIAL_SLICES - 1u)));
    let p = aerial_row_point(l, f32(j) / f32(AERIAL_HEIGHT - 1u));
    let c = sqrt(max(1.0 - p.y * p.y, 0.0));
    let phi = aerial_sun_azimuth(f) + aerial_column_azimuth(f32(i) / f32(AERIAL_WIDTH - 1u));
    return (f.east * (c * cos(phi)) + f.north * (c * sin(phi)) + f.up * p.y) * p.x;
}

// The air of the table's node at texel `texel` of its veil's half: the
// march a fragment there would have made.
fn aerial_node(texel: vec2u) -> AirRay {
    let tile = texel / vec2u(AERIAL_WIDTH, AERIAL_HEIGHT);
    let k = tile.y * AERIAL_GRID + tile.x;
    return air_between(aerial_point(texel.x % AERIAL_WIDTH, texel.y % AERIAL_HEIGHT, k, aerial_frame()));
}

// The node's two texels: its veil, pre-exposed, and what it lets through.
fn aerial_veil(air: AirRay) -> vec4f {
    return vec4f(air.inscattered * atmosphere.illuminance.xyz, 1.0);
}

// What it lets through as an optical depth (`−ln T`), bounded so that an
// opaque line of sight stays a finite half float.
fn aerial_through(air: AirRay) -> vec4f {
    return vec4f(min(-log(max(air.transmittance, vec3f(1e-30))), vec3f(69.0)), 1.0);
}

// The air between the eye and `ground` (from the eye) as the table holds
// it: what it scatters towards the eye, in the renderer's units, and what
// it lets through.
struct AirSeen {
    veil: vec3f,
    through: vec3f,
}

// The air as the table holds it: the veil and the optical depth, both
// read and blended linearly; the depth becomes a transmittance only once
// blended (`air_seen`).
struct AirDepth {
    veil: vec3f,
    depth: vec3f,
}

// The table's layer `k` read at azimuth coordinate `x` (0 to 1) and
// distance `t`: bilinearly, by the sampler, between its four nodes about
// the point.
fn aerial_read(k: f32, x: f32, t: f32) -> AirDepth {
    let y = aerial_row_at(aerial_layer(aerial_layer_height(k / f32(AERIAL_SLICES - 1u))), t);
    let w = f32(AERIAL_WIDTH);
    let h = f32(AERIAL_HEIGHT);
    let grid = f32(AERIAL_GRID);
    // Texel centres at the nodes: a tile's edges are never reached, so the
    // sampler never blends one layer into the next.
    let at = vec2f((k % grid) * w + x * (w - 1.0) + 0.5, floor(k / grid) * h + y * (h - 1.0) + 0.5);
    let size = vec2f(w * grid, 2.0 * f32(aerial_half_rows()));
    var out: AirDepth;
    out.veil = textureSampleLevel(aerial_lut, lut_sampler, at / size, 0.0).rgb;
    out.depth = textureSampleLevel(aerial_lut, lut_sampler, at / size + vec2f(0.0, 0.5), 0.0).rgb;
    return out;
}

// Where the line of sight from the eye at zenith cosine `mu` crosses the
// layer `l` on its way down — or on its way up, for one that climbs from
// the eye — or a negative number where it never does.
fn aerial_crossing(l: AerialLayer, mu: f32) -> f32 {
    let disc = l.rho * l.rho * mu * mu - l.c;
    if (disc < 0.0) { return -1.0; }
    let root = sqrt(disc);
    if (l.c > 0.0) {
        if (mu >= 0.0) { return -1.0; }
        // The near root as the product of the roots over the far one.
        return l.c / (-l.rho * mu + root);
    }
    return -l.rho * mu + root;
}

// The height over the sphere of the point `t` along the line of sight at
// zenith cosine `mu`, from the eye's, without the difference of two radii:
// ((R + H)² − ρ²) over their sum.
fn aerial_height_at(mu: f32, t: f32) -> f32 {
    let eye = max(atmosphere.sun.w, 0.0);
    let radius = atmosphere.centre.w;
    let rho = radius + eye;
    let far = sqrt(max(rho * rho + t * t + 2.0 * t * rho * mu, 0.0));
    return (t * (t + 2.0 * rho * mu) + eye * (2.0 * radius + eye)) / (far + radius);
}

// The air up to the point `height` metres over the sphere, at azimuth
// coordinate `x` and distance `t`: between the two layers about it, each
// at the point's own azimuth and distance.
fn aerial_about(height: f32, x: f32, t: f32) -> AirDepth {
    let n = f32(AERIAL_SLICES);
    let s = aerial_layer_of(height) * (n - 1.0);
    let k0 = min(floor(s), n - 2.0);
    let low = aerial_read(k0, x, t);
    let high = aerial_read(k0 + 1.0, x, t);
    var out: AirDepth;
    out.veil = mix(low.veil, high.veil, s - k0);
    out.depth = mix(low.depth, high.depth, s - k0);
    return out;
}

// Whether the layer `k` lies at the eye's own height, next to its spacing:
// its rows run from metres to hundreds of kilometres there, and what they
// hold where a line of sight almost level crosses it is far from the march.
fn aerial_beside_eye(k: f32) -> bool {
    let n = f32(AERIAL_SLICES) - 1.0;
    let gap = aerial_layer_height((k + 1.0) / n) - aerial_layer_height((k - 1.0) / n);
    return abs(aerial_layer_height(k / n) - max(atmosphere.sun.w, 0.0)) < 0.125 * gap;
}

// Read between the table's nodes, in the two layers about the point's
// height. Far from the eye, each layer at the point's own azimuth and
// distance: its points there are the ground about the point — where its
// line of sight grazes the planet, the layers' points along it would be
// tens of kilometres apart. Near the eye, along the point's own line of
// sight, between where it crosses the two layers — or the eye itself, for
// a point as high as the eye between them: there the layers' points at
// its distance would be lines of sight tens of degrees apart, one of them
// perhaps into the sun's glare, and along its own the air grows with the
// distance alone. A line of sight near the eye's level crosses the layer
// past the point only far away, or never, for it turns back up over its
// lowest point first: there it is read up to where the layers at one
// distance are close enough to be read across. Every near point is read
// along its line of sight, then, whichever way the line goes: a line read
// otherwise than the one a pixel over it drew a straight edge there.
// Between the near and the far, a blend over a few layers' spacings.
fn air_seen(ground: vec3f) -> AirSeen {
    let air = air_depth_seen(ground);
    var out: AirSeen;
    out.veil = air.veil;
    out.through = exp(-air.depth);
    return out;
}

// `air_seen` before the depth's exponential: the veil and the optical
// depth, blended between the table's nodes.
fn air_depth_seen(ground: vec3f) -> AirDepth {
    var out: AirDepth;
    out.veil = vec3f(0.0);
    out.depth = vec3f(0.0);
    let t = length(ground);
    if (t <= 0.0) { return out; }
    let d = ground / t;
    let f = aerial_frame();
    let mu = dot(d, f.up);
    let eye = max(atmosphere.sun.w, 0.0);
    let height = aerial_height_at(mu, t);
    // The first column and the last are one azimuth, all the way round:
    // the one away from the sun.
    var delta = atan2(dot(d, f.north), dot(d, f.east)) - aerial_sun_azimuth(f);
    delta = delta - 2.0 * ATMOSPHERE_PI * round(delta / (2.0 * ATMOSPHERE_PI));
    let x = aerial_column_of(delta);
    out = aerial_about(height, x, t);
    // Along the line of sight, near the eye.
    let n = f32(AERIAL_SLICES);
    let k0 = min(floor(aerial_layer_of(height) * (n - 1.0)), n - 2.0);
    let h0 = aerial_layer_height(k0 / (n - 1.0));
    let h1 = aerial_layer_height((k0 + 1.0) / (n - 1.0));
    let spacing = h1 - h0;
    let reach = 16.0 * spacing;
    let near = 1.0 - smoothstep(4.0 * spacing, reach, t);
    if (near <= 0.0) { return out; }
    // The layer on the eye's side of the point, and the one past it.
    let up = height >= eye;
    let k_eye = select(k0 + 1.0, k0, up);
    var k_past = select(k0, k0 + 1.0, up);
    if (aerial_beside_eye(k_past)) {
        k_past = clamp(k_past + select(-1.0, 1.0, up), 0.0, n - 1.0);
    }
    var t_eye = 0.0;
    var at_eye: AirDepth;
    at_eye.veil = vec3f(0.0);
    at_eye.depth = vec3f(0.0);
    let h_eye = aerial_layer_height(k_eye / (n - 1.0));
    if ((h_eye - eye) * (height - eye) > 0.0 && !aerial_beside_eye(k_eye)) {
        t_eye = clamp(aerial_crossing(aerial_layer(h_eye), mu), 0.0, t);
        at_eye = aerial_read(k_eye, x, t_eye);
    }
    var past = aerial_crossing(aerial_layer(aerial_layer_height(k_past / (n - 1.0))), mu);
    var at_past: AirDepth;
    if (past >= t && past <= reach) {
        at_past = aerial_read(k_past, x, past);
    } else {
        past = reach;
        at_past = aerial_about(aerial_height_at(mu, reach), x, reach);
    }
    let along = clamp((t - t_eye) / max(past - t_eye, 1e-3), 0.0, 1.0);
    // The depth grows with the distance; the veil as the light the air on
    // the way takes, which it is scattered from: fast at first, then less.
    let depth = mix(at_eye.depth, at_past.depth, along);
    let before = exp(-at_eye.depth);
    let taken = (before - exp(-depth)) / max(before - exp(-at_past.depth), vec3f(1e-6));
    let veil = mix(at_eye.veil, at_past.veil, clamp(taken, vec3f(0.0), vec3f(1.0)));
    out.veil = mix(out.veil, veil, near);
    out.depth = mix(out.depth, depth, near);
    return out;
}
