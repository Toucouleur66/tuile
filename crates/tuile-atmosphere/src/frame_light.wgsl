// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// A frame's light on the GPU, every frame: the twin of
// `LutAtmosphere::light`, sum for sum. Two steps, for whichever pass makes
// them — compute where the device has it, a fragment pass where it has not
// (WebGL2):
//
// - `light_partial(x, row)`: one of LIGHT_THREADS shares of the frame's
//   sums — the sky's light on five facings under the sun and under the
//   Moon, over LIGHT_DIRECTIONS directions, and the meter's rays, marched;
// - `light_slot(j)`: the shares added up and the light finished — the
//   calibration, the harmonic, the meter, the night floor, the exposure,
//   the white balance — as slot `j` of the frame's uniform (`Atmosphere`),
//   pre-exposed, or one of the extras after it.
//
// Nothing here is kept from one frame to the next: the light is a function
// of the frame's own inputs, and a camera that moves a little moves it a
// little. Included after `hillaire.wgsl`, with `atmosphere` (the frame's
// uniform: the air and where the sun and the Moon are), the tables, and
// `light_in` and `light_rays` declared, and the shares' textures each pass
// reads (`light_sky_*`, `light_meter_*`).

struct LightInputs {
    // Unit east, north and up at the ground under the eye, ECEF; w of
    // each: that ground's height, the compensation in stops, the Moon's
    // strength (its irradiance outside the air over the sun's, 0: none).
    enu_x: vec4f,
    enu_y: vec4f,
    enu_z: vec4f,
    // Towards the sun and the Moon, ECEF; w: the eye's height, how many
    // rays the meter has.
    to_sun: vec4f,
    to_moon: vec4f,
    // Towards the sun and the Moon in the eye's own frame (z up); w: the
    // reflectance a texel stands for, the meter's reflectance.
    eye_sun: vec4f,
    eye_moon: vec4f,
    // What one unit of the model's irradiance is on the ground, times pi;
    // w: how much of a light's difference the exposure makes up.
    scale: vec4f,
    // The look's lights on level ground under the reference; w: how dark
    // a dim light is shown, in stops.
    calibrated: vec4f,
    // The look's white balance; w: how far the camera adapts to the white.
    look_white: vec4f,
    // x: the look's exposure, stops; y: the meter's floor, in night
    // floors; z: the share of the frame in daylight from which the meter
    // is the day's alone; w: nothing.
    look: vec4f,
    // The w of the extras: the sky's ambient, the sun, the white balance.
    extras_w: vec4f,
    // The meter's cells: towards the centre of the ground's sphere, in the
    // eye's frame, w its distance; x: the ground's radius, y: the top of
    // the air's.
    meter_toward: vec4f,
    meter_radii: vec4f,
    // The eye's frame, ECEF: its east, north and up.
    eye_x: vec4f,
    eye_y: vec4f,
    eye_z: vec4f,
}

const GROUND_NODES: array<vec2f, 4> = array<vec2f, 4>(
    vec2f(-0.8611363115940526, 0.3478548451374539),
    vec2f(-0.3399810435848563, 0.6521451548625461),
    vec2f(0.3399810435848563, 0.6521451548625461),
    vec2f(0.8611363115940526, 0.3478548451374539),
);
const SKY_NODES: array<vec2f, 8> = array<vec2f, 8>(
    vec2f(-0.9602898564975363, 0.1012285362903763),
    vec2f(-0.7966664774136267, 0.2223810344533745),
    vec2f(-0.5255324099163290, 0.3137066458778873),
    vec2f(-0.1834346424956498, 0.3626837833783620),
    vec2f(0.1834346424956498, 0.3626837833783620),
    vec2f(0.5255324099163290, 0.3137066458778873),
    vec2f(0.7966664774136267, 0.2223810344533745),
    vec2f(0.9602898564975363, 0.1012285362903763),
);

const LIGHT_LUMA: vec3f = vec3f(0.2126, 0.7152, 0.0722);

fn light_ground_light(l: vec3f) -> vec3f {
    return vec3f(dot(l, light_in.enu_x.xyz), dot(l, light_in.enu_y.xyz), dot(l, light_in.enu_z.xyz));
}

// The `i`th of the directions every facing's sky is summed over: a golden
// spiral, `LutAtmosphere::sky_irradiance`'s.
fn light_direction(i: u32) -> vec3f {
    let n = f32(LIGHT_DIRECTIONS);
    let z = 1.0 - 2.0 * (f32(i) + 0.5) / n;
    let ring = sqrt(max(1.0 - z * z, 0.0));
    // The golden angle's turns, folded to one before the cosine.
    let turns = fract(f32(i) * 0.38196601125010515);
    let phi = turns * 2.0 * ATMOSPHERE_PI;
    return vec3f(ring * cos(phi), ring * sin(phi), z);
}

// The light's horizontal direction, `toward`, and the one beside it.
fn light_toward(l: vec3f) -> vec3f {
    let flat_l = vec3f(l.x, l.y, 0.0);
    if (dot(flat_l, flat_l) < 1e-24) { return vec3f(1.0, 0.0, 0.0); }
    return normalize(flat_l);
}

// The five facings a light's sky is summed on: up, towards it, away from
// it, and the two sides.
fn light_facing(l: vec3f, f: u32) -> vec3f {
    let toward = light_toward(l);
    let aside = cross(vec3f(0.0, 0.0, 1.0), toward);
    switch (f) {
        case 0u: { return vec3f(0.0, 0.0, 1.0); }
        case 1u: { return toward; }
        case 2u: { return -toward; }
        case 3u: { return aside; }
        default: { return -aside; }
    }
}

// A ray from `height` along `dir`, the light along `light` (unit, z up at
// the start), for `length` metres at most: `LutAtmosphere::march` with a
// length, its steps even. From above the air, from where it enters it.
// The light's disc of angular radius `radius` is cut by the planet's
// horizon (`LutAtmosphere::march_under`): the sun's, or the Moon's own.
fn light_march(height: f32, dir: vec3f, light: vec3f, radius: f32, length_: f32, steps: u32) -> AirRay {
    var ray: AirRay;
    ray.inscattered = vec3f(0.0);
    ray.transmittance = vec3f(1.0);
    let top = LUT_RADIUS + atmosphere.shape.y;
    let r0 = LUT_RADIUS + max(height, 0.0);
    var entry = 0.0;
    if (r0 > top) {
        let disc = (top - r0) * (top + r0) + r0 * r0 * dir.z * dir.z;
        if (dir.z >= 0.0 || disc < 0.0) { return ray; }
        entry = -r0 * dir.z - sqrt(disc);
    }
    let start = vec3f(0.0, 0.0, r0) + dir * entry;
    let r = length(start);
    let up = start / r;
    var axis = vec3f(0.0, 1.0, 0.0);
    if (abs(up.y) > 0.9) { axis = vec3f(1.0, 0.0, 0.0); }
    let east = normalize(cross(axis, up));
    let north = cross(up, east);
    let d = vec3f(dot(dir, east), dot(dir, north), dot(dir, up));
    let l = vec3f(dot(light, east), dot(light, north), dot(light, up));
    let mu = d.z;
    var to_end = 0.0;
    let c = (r - LUT_RADIUS) * (r + LUT_RADIUS);
    let ground_disc = r * r * mu * mu - c;
    // The near root without cancellation, as `ground_distance`.
    let ground = c / (-r * mu + sqrt(max(ground_disc, 0.0)));
    if (mu < 0.0 && ground_disc >= 0.0 && ground >= 0.0) {
        to_end = ground;
    } else {
        let exit_disc = (top - r) * (top + r) + r * r * mu * mu;
        if (exit_disc >= 0.0) { to_end = -r * mu + sqrt(exit_disc); }
    }
    let t_max = max(min(length_ - entry, max(to_end, 0.0)), 0.0);
    let one = light_along(dot(d, l), 1.0, radius);
    let none = light_along(0.0, 0.0, radius);
    let origin = vec3f(0.0, 0.0, r);
    var t_prev = 0.0;
    for (var s = 0u; s < steps; s++) {
        let t = t_max * (f32(s) + 0.5) / f32(steps);
        let t_next = t_max * (f32(s) + 1.0) / f32(steps);
        let dt = t_next - t_prev;
        t_prev = t_next;
        let p = origin + d * t;
        let pr = length(p);
        air_step(&ray, pr - LUT_RADIUS, dot(p, l) / pr, 0.0, one, none, dt);
    }
    return ray;
}

// How much a meter's ray of the sky counts: by its optical depth, whole
// from METER_AIR of the column over the ground, nothing past the air.
fn light_meter_weight(height: f32, mu: f32) -> f32 {
    let column = -log(max(transmittance(0.0, 1.0).g, 1e-30));
    let depth = -log(max(transmittance(height, mu).g, 1e-30));
    return clamp(depth / (METER_AIR * column), 0.0, 1.0);
}

// The Moon's light against the sun's in its own colour
// (`moon::moon_colour`, the uniform's `moon_colour`): its `strength`,
// nought for none, times that colour. `hillaire.wgsl`'s `moonlight`, from
// the light's own inputs.
fn light_moon(strength: f32) -> vec3f {
    return strength * atmosphere.moon_colour.xyz;
}

// Level ground's light at `height`, up `up` (ECEF), from the tables: the
// sun's beam and sky, the Moon's by its strength in its colour, in the
// renderer's units — each body's beam where the air's refraction shows it
// from there (`lifted_mu`), its sky at its true elevation (`ground_lights`).
fn light_tabled(height: f32, up: vec3f) -> vec3f {
    let ground = light_in.scale.xyz / ATMOSPHERE_PI;
    let mu_s = dot(light_in.to_sun.xyz, up);
    let seen_s = lifted_mu(height, mu_s);
    var out = sunlight(height, seen_s) * max(seen_s, 0.0) + level_irradiance(height, mu_s);
    let strength = light_in.enu_z.w;
    let moon_rgb = light_moon(strength);
    if (strength > 0.0) {
        let mu_m = dot(light_in.to_moon.xyz, up);
        let seen_m = lifted_mu(height, mu_m);
        out += (body_light(height, seen_m, atmosphere.moon_disc.w) * max(seen_m, 0.0)
            + level_irradiance(height, mu_m)) * moon_rgb;
    }
    return out * ground;
}

// How far ground is in daylight, 0 to 1, by the sun's beam on it: half
// where the beam gives it what the whole sky does as the sun rises
// (`daylit` in `LutAtmosphere::light`).
fn light_daylit(beam: vec3f) -> f32 {
    let sunrise = level_irradiance(light_in.enu_x.w, 0.0) * light_in.scale.xyz / ATMOSPHERE_PI;
    let b = max(dot(beam, LIGHT_LUMA), 0.0);
    return b / max(b + dot(sunrise, LIGHT_LUMA), 1e-30);
}

// The sun's beam alone on level ground at `height`, up `up` (ECEF): what
// the meter weighs a node by (`hillaire::Seen`).
fn light_beam_on(height: f32, up: vec3f) -> vec3f {
    let mu_s = lifted_mu(height, dot(light_in.to_sun.xyz, up));
    return sunlight(height, mu_s) * max(mu_s, 0.0) * light_in.scale.xyz / ATMOSPHERE_PI;
}

// One share of the sky's sums under one light (0 the sun, 1 the Moon):
// its light on the five facings, over every LIGHT_THREADS-th direction,
// one radiance read for all five — packed in four vec4s, the facings' rgb
// one after the other.
struct SkyShare {
    a: vec4f,
    b: vec4f,
    c: vec4f,
    d: vec4f,
}

fn light_sky(x: u32, light: u32) -> SkyShare {
    var share: SkyShare;
    share.a = vec4f(0.0);
    share.b = vec4f(0.0);
    share.c = vec4f(0.0);
    share.d = vec4f(0.0);
    let height = light_in.enu_x.w;
    var l = light_ground_light(light_in.to_sun.xyz);
    var radius = SUN_ANGULAR_RADIUS;
    if (light == 1u) {
        if (light_in.enu_z.w <= 0.0) { return share; }
        l = light_ground_light(light_in.to_moon.xyz);
        radius = atmosphere.moon_disc.w;
    }
    let solid = 4.0 * ATMOSPHERE_PI / f32(LIGHT_DIRECTIONS);
    var e0 = vec3f(0.0);
    var e1 = vec3f(0.0);
    var e2 = vec3f(0.0);
    var e3 = vec3f(0.0);
    var e4 = vec3f(0.0);
    let n1 = light_facing(l, 1u);
    let n3 = light_facing(l, 3u);
    for (var i = x; i < LIGHT_DIRECTIONS; i += LIGHT_THREADS) {
        let dir = light_direction(i);
        let radiance = sky_radiance(height, dir, l, radius) * solid;
        e0 += radiance * max(dir.z, 0.0);
        e1 += radiance * max(dot(n1, dir), 0.0);
        e2 += radiance * max(-dot(n1, dir), 0.0);
        e3 += radiance * max(dot(n3, dir), 0.0);
        e4 += radiance * max(-dot(n3, dir), 0.0);
    }
    share.a = vec4f(e0, e1.x);
    share.b = vec4f(e1.yz, e2.xy);
    share.c = vec4f(e2.z, e3);
    share.d = vec4f(e4, 0.0);
    return share;
}

// The sky's shares added up a slice at a time: row `4 l + part` of the
// totals, slice `x` of LIGHT_TOTALS, under light `l`.
fn light_sky_total(x: u32, row: u32) -> vec4f {
    let light = i32(row / 4u);
    let part = row % 4u;
    let per = LIGHT_THREADS / LIGHT_TOTALS;
    var sum = vec4f(0.0);
    for (var i = x * per; i < (x + 1u) * per; i++) {
        let at = vec2i(i32(i), light);
        if (part == 0u) {
            sum += textureLoad(light_sky_a, at, 0);
        } else if (part == 1u) {
            sum += textureLoad(light_sky_b, at, 0);
        } else if (part == 2u) {
            sum += textureLoad(light_sky_c, at, 0);
        } else {
            sum += textureLoad(light_sky_d, at, 0);
        }
    }
    return sum;
}

// The five facings' sums under `light`, the totals added up.
fn light_facings(light: u32) -> array<vec3f, 5> {
    var a = vec4f(0.0);
    var b = vec4f(0.0);
    var c = vec4f(0.0);
    var d = vec4f(0.0);
    let first = i32(light * 4u);
    for (var x = 0; x < i32(LIGHT_TOTALS); x++) {
        a += textureLoad(light_sky_totals, vec2i(x, first), 0);
        b += textureLoad(light_sky_totals, vec2i(x, first + 1), 0);
        c += textureLoad(light_sky_totals, vec2i(x, first + 2), 0);
        d += textureLoad(light_sky_totals, vec2i(x, first + 3), 0);
    }
    return array<vec3f, 5>(a.xyz, vec3f(a.w, b.xy), vec3f(b.zw, c.x), c.yzw, d.xyz);
}

// The meter's floor ε, under which every part of a frame counts alike.
fn light_meter_epsilon() -> f32 {
    return light_in.look.y * NIGHT_FLOOR * dot(light_in.calibrated.xyz, LIGHT_LUMA);
}

// The level light here, from the five facings' sums: the sun's beam and
// sky, and the Moon's, in the renderer's units — and what the meter's
// ground, read from the tables, is set to agree with.
fn light_level() -> vec3f {
    let height = light_in.enu_x.w;
    let strength = light_in.enu_z.w;
    let moon_rgb = light_moon(strength);
    let sun_z = lifted_mu(height, light_ground_light(light_in.to_sun.xyz).z);
    var level = sunlight(height, sun_z) * max(sun_z, 0.0) + light_facings(0u)[0];
    if (strength > 0.0) {
        let moon_z = lifted_mu(height, light_ground_light(light_in.to_moon.xyz).z);
        level += body_light(height, moon_z, atmosphere.moon_disc.w) * moon_rgb * max(moon_z, 0.0)
            + light_facings(1u)[0] * moon_rgb;
    }
    return level * light_in.scale.xyz / ATMOSPHERE_PI;
}

// Over the meter's floor: under it the light here is none, and the ratio of
// two nothings says nothing of ground elsewhere in the frame.
fn light_agree() -> vec3f {
    let level = light_level();
    let here = light_tabled(light_in.enu_x.w, light_in.enu_z.xyz);
    let epsilon = light_meter_epsilon();
    return (level + epsilon) / (here + epsilon);
}

// One share of the meter, over its cells: the light seen — its mean's sum,
// rgb — and the weight counted; and the sum of the log of its luminance
// over the floor ε, for the log-average.
struct MeterShare {
    seen: vec4f,
    logs: vec4f,
}

// What the meter keeps of a node, unweighted: `ln(ε + L)` of its light `v`;
// the luminance of the sun's beam on ground, `v_sun` (none in the sky);
// a sky node's share, the light the sun gives it, `v_sun`, against
// daylight's, `daylight` (none on ground); and how far it is in daylight,
// ground by `daylit`, the sky by its share — `hillaire::Seen`. Its
// weight is its `seen`'s.
fn light_meter_node(
    v: vec3f, v_sun: vec3f, daylit: f32, sky: bool, epsilon: f32, daylight: f32,
) -> vec4f {
    let ln = log(epsilon + max(dot(v, LIGHT_LUMA), 0.0));
    let sun = max(dot(v_sun, LIGHT_LUMA), 0.0);
    if (sky) {
        let share = sun / max(sun + daylight, 1e-30);
        return vec4f(ln, 0.0, share, share);
    }
    return vec4f(ln, sun, 0.0, daylit);
}

// The sum of two of the meter's beam sums (`Σ w ℓ`, `Σ w b ℓ`, `Σ w b`,
// `max b`): the sums added, the beam the larger.
fn light_meter_beam_add(a: vec4f, b: vec4f) -> vec4f {
    return vec4f(a.xyz + b.xyz, max(a.w, b.w));
}

fn light_meter(k: u32, j: u32) -> MeterShare {
    var share: MeterShare;
    share.seen = vec4f(0.0);
    share.logs = vec4f(0.0);
    let rays = u32(light_in.to_moon.w);
    if (j >= rays || k >= METER_NODES) { return share; }
    let strength = light_in.enu_z.w;
    let moon_rgb = light_moon(strength);
    let eye_height = light_in.to_sun.w;
    let scale = light_in.scale.xyz;
    let meter = light_in.eye_moon.w;
    let agree = textureLoad(light_levels, vec2i(0, 0), 0).xyz;
    let daylight = dot(light_in.calibrated.xyz, LIGHT_LUMA);
    let epsilon = light_meter_epsilon();
    let toward = light_in.meter_toward.xyz;
    let distance = light_in.meter_toward.w;
    let ground_radius = light_in.meter_radii.x;
    let top = light_in.meter_radii.y;
    var limb = ATMOSPHERE_PI;
    if (distance > ground_radius) { limb = asin(ground_radius / distance); }
    var edge = 1e30;
    if (distance > top) { edge = asin(top / distance); }
    let a = textureLoad(light_rays, vec2i(i32(j), 0), 0);
    let across = a.xyz;
    let start = a.w;
    let stop = textureLoad(light_rays, vec2i(i32(j), 1), 0).x;
    let width = stop - start;
    // The cell's pieces, as `MeterCell::nodes` lays them: the ground under
    // the limb, the air between it and its top, nothing past — and this
    // invocation's node on them.
    let g0 = start;
    let g1 = min(stop, limb);
    let s0 = max(start, limb);
    let s1 = min(stop, edge);
    var theta = 0.0;
    var w = 0.0;
    var on_ground = false;
    if (width <= 1e-12) {
        if (k > 0u) { return share; }
        theta = start;
        w = 1.0;
        on_ground = start < limb;
        if (!on_ground && start >= edge) { return share; }
    } else if (k < 4u) {
        if (g1 <= g0) { return share; }
        let node = GROUND_NODES[k];
        theta = g0 + (g1 - g0) * (node.x + 1.0) / 2.0;
        w = node.y * (g1 - g0) / 2.0 / width;
        on_ground = true;
    } else {
        if (s1 <= s0) { return share; }
        let node = SKY_NODES[k - 4u];
        let u = (node.x + 1.0) / 2.0;
        theta = s0 + (s1 - s0) * u * u;
        w = 2.0 * (s1 - s0) * u * (node.y / 2.0) / width;
    }
    let d = toward * cos(theta) + across * sin(theta);
    if (on_ground) {
        let b = distance * sin(theta);
        let t = max(distance * cos(theta) - sqrt(max(ground_radius * ground_radius - b * b, 0.0)), 0.0);
        let p = d * t;
        let up = normalize(p - toward * distance);
        // The ground's up in ECEF: the eye's frame turned back.
        let up_ecef = light_in.eye_x.xyz * up.x + light_in.eye_y.xyz * up.y + light_in.eye_z.xyz * up.z;
        let l = light_tabled(light_in.enu_x.w, up_ecef);
        let beam = light_beam_on(light_in.enu_x.w, up_ecef);
        let sun = light_march(eye_height, d, light_in.eye_sun.xyz, SUN_ANGULAR_RADIUS, t, METER_STEPS);
        var through = sun.transmittance;
        var air = sun.inscattered;
        if (strength > 0.0) {
            let moon = light_march(
                eye_height, d, light_in.eye_moon.xyz, atmosphere.moon_disc.w, t, METER_STEPS);
            through = moon.transmittance;
            air += moon.inscattered * moon_rgb;
        }
        let v = l * agree * through + air * scale / meter;
        let v_sun = beam * agree * through;
        share.seen = vec4f(v * w, w);
        share.logs = light_meter_node(
            v, v_sun, light_daylit(beam), false, epsilon, daylight);
    } else {
        // Grazing the air over the ground it grazes (`lut_direction`), and
        // counted by the air it crosses (`meter_weight`).
        let dir = lut_direction(d, vec3f(0.0, 0.0, 1.0), eye_height);
        let weight = light_meter_weight(eye_height, dir.z);
        if (weight <= 0.0) { return share; }
        let l_sun = sky_radiance(eye_height, dir, light_in.eye_sun.xyz, SUN_ANGULAR_RADIUS);
        var l = l_sun;
        if (strength > 0.0) {
            l += sky_radiance(eye_height, dir, light_in.eye_moon.xyz, atmosphere.moon_disc.w) * moon_rgb;
        }
        let v = l * scale / meter;
        share.seen = vec4f(v * weight * w, weight * w);
        share.logs = light_meter_node(v, l_sun * scale / meter, 0.0, true, epsilon, daylight);
    }
    return share;
}

// The meter's shares added up a slice of its cells at a time, every node
// of the slice `x`: its light seen (row 0), its logs and their sums
// weighted by the beam on ground (row 1: `Σ w ℓ`, `Σ w b ℓ`, `Σ w b`,
// `max b`), and by the sky's shares, with how much of it is in daylight
// (row 2: `Σ w s ℓ`, `Σ w s`, `Σ w d`).
fn light_meter_total(x: u32, row: u32) -> vec4f {
    let per = (METER_RAYS + LIGHT_TOTALS - 1u) / LIGHT_TOTALS;
    let rays = min(u32(light_in.to_moon.w), (x + 1u) * per);
    var sum = vec4f(0.0);
    for (var j = x * per; j < rays; j++) {
        for (var k = 0u; k < METER_NODES; k++) {
            let at = vec2i(i32(k), i32(j));
            let seen = textureLoad(light_meter_seen, at, 0);
            let w = seen.w;
            let node = textureLoad(light_meter_logs, at, 0);
            if (row == 0u) {
                sum += seen;
            } else if (w > 0.0) {
                if (row == 1u) {
                    let ln = node.x;
                    let b = node.y;
                    sum = light_meter_beam_add(sum, vec4f(w * ln, w * b * ln, w * b, b));
                } else {
                    sum += vec4f(w * node.z * node.x, w * node.z, w * node.w, 0.0);
                }
            }
        }
    }
    return sum;
}

fn light_meter_sum(row: u32) -> vec4f {
    var sum = vec4f(0.0);
    for (var x = 0; x < i32(LIGHT_TOTALS); x++) {
        let total = textureLoad(light_meter_totals, vec2i(x, i32(row)), 0);
        if (row == 1u) {
            sum = light_meter_beam_add(sum, total);
        } else {
            sum += total;
        }
    }
    return sum;
}

fn light_shown_ev(ev: f32) -> f32 {
    let kept = 1.0 - light_in.scale.w;
    if (ev >= 0.0) { return kept * ev; }
    let depth = light_in.calibrated.w;
    let b = depth / (kept * 0.6931471805599453);
    return -depth * log2(1.0 - ev / b);
}

// A light's sky as an L1 harmonic, from its five facings' sums: the
// constant, the gradient (rows of ECEF x, y and z, one channel a
// component), and level ground's.
struct LightHarmonic {
    mean: vec3f,
    gx: vec3f,
    gy: vec3f,
    gz: vec3f,
    level: vec3f,
}

fn light_harmonic(light: u32, l: vec3f) -> LightHarmonic {
    let e = light_facings(light);
    let e0 = e[0];
    let e1 = e[1];
    let e2 = e[2];
    let e3 = e[3];
    let e4 = e[4];
    let mean = (e1 + e2 + e3 + e4) / 4.0;
    let b0 = (e1 - e2) / 2.0;
    let b1 = (e3 - e4) / 2.0;
    let b2 = e0 - mean;
    let toward_l = light_toward(l);
    let aside_l = cross(vec3f(0.0, 0.0, 1.0), toward_l);
    let east = light_in.enu_x.xyz;
    let north = light_in.enu_y.xyz;
    let up = light_in.enu_z.xyz;
    let toward = east * toward_l.x + north * toward_l.y + up * toward_l.z;
    let aside = east * aside_l.x + north * aside_l.y + up * aside_l.z;
    var h: LightHarmonic;
    h.mean = mean;
    h.gx = toward.x * b0 + aside.x * b1 + up.x * b2;
    h.gy = toward.y * b0 + aside.y * b1 + up.y * b2;
    h.gz = toward.z * b0 + aside.z * b1 + up.z * b2;
    h.level = e0;
    return h;
}

fn light_smooth_step(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// Slot `j` of the frame's uniform, the light finished and pre-exposed —
// or, past the uniform's last, the extras: the sky's ambient and the sun
// for a renderer's own light, the white balance, and the exposure.
fn light_slot(j: u32) -> vec4f {
    let height = light_in.enu_x.w;
    let strength = light_in.enu_z.w;
    let moon_rgb = light_moon(strength);
    let scale = light_in.scale.xyz;
    let ground = scale / ATMOSPHERE_PI;
    let sun_l = light_ground_light(light_in.to_sun.xyz);
    let sun_sky = light_harmonic(0u, sun_l);
    // Each body's beam comes down where the air's refraction shows it from
    // the ground here.
    let sun_z = lifted_mu(height, sun_l.z);
    let transmitted = sunlight(height, sun_z);
    var mean = sun_sky.mean;
    var gx = sun_sky.gx;
    var gy = sun_sky.gy;
    var gz = sun_sky.gz;
    var level = transmitted * max(sun_z, 0.0) + sun_sky.level;
    // Level ground's light here from the sun's beam alone: what the meter
    // weighs the light here by.
    let level_sun = transmitted * max(sun_z, 0.0) * ground;
    if (strength > 0.0) {
        let moon_l = light_ground_light(light_in.to_moon.xyz);
        let moon_sky = light_harmonic(1u, moon_l);
        let moon_z = lifted_mu(height, moon_l.z);
        let beam = body_light(height, moon_z, atmosphere.moon_disc.w) * moon_rgb;
        mean += moon_sky.mean * moon_rgb;
        gx += moon_sky.gx * moon_rgb;
        gy += moon_sky.gy * moon_rgb;
        gz += moon_sky.gz * moon_rgb;
        level += beam * max(moon_z, 0.0) + moon_sky.level * moon_rgb;
    }
    var ambient = mean * ground;
    gx *= ground;
    gy *= ground;
    gz *= ground;
    level *= ground;

    // The meter: its colour the mean's, its luminance the log-average's.
    let wanted = dot(light_in.calibrated.xyz, LIGHT_LUMA);
    // The night floor's light, on all of the frame.
    let tint = NIGHT_TINT;
    let floor_light = NIGHT_FLOOR * wanted;
    let added = tint * floor_light / dot(tint, LIGHT_LUMA);
    var metered = level;
    if (light_in.to_moon.w > 0.0) {
        let seen = light_meter_sum(0u);
        let logs = light_meter_sum(1u);
        let sky = light_meter_sum(2u);
        let epsilon = light_meter_epsilon();
        metered = (seen.xyz + level * METER_FLOOR) / (seen.w + METER_FLOOR) + added;
        // The log-average of the frame, gliding to its sunlit part's with
        // the share of it in daylight: `MeterSums::gliding_log_average`.
        let here_ln = log(epsilon + max(dot(level, LIGHT_LUMA), 0.0));
        let night_ln = (logs.x + here_ln * METER_FLOOR) / (seen.w + METER_FLOOR);
        let b_here = max(dot(level_sun, LIGHT_LUMA), 0.0);
        let most = max(logs.w, b_here) + epsilon;
        let here_w = METER_FLOOR * b_here / most;
        let day_ln = (logs.y / most + sky.x + here_ln * here_w)
            / max(logs.z / most + sky.y + here_w, 1e-30);
        let day_share = (sky.z + light_daylit(level_sun) * METER_FLOOR)
            / (seen.w + METER_FLOOR);
        let glide = light_smooth_step(0.0, light_in.look.z, day_share);
        let geometric = exp(night_ln + (day_ln - night_ln) * glide);
        metered *= geometric / max(dot(metered, LIGHT_LUMA), 1e-30);
    }

    // The night floor, the exposure, the least light.
    metered += added;
    let x = log2(dot(metered, LIGHT_LUMA) / wanted);
    let ev100 = DAYLIGHT_EV100 + x;
    let least_light = SHOWN_FLOOR * wanted * exp2(x - light_shown_ev(x));
    let least = tint * max(least_light, floor_light) / dot(tint, LIGHT_LUMA);
    ambient += added;

    // The white the camera balances to.
    let white_lum = dot(metered, LIGHT_LUMA) / wanted;
    let night = light_smooth_step(-4.0, -20.0, x);
    let physical = metered / max(light_in.calibrated.xyz, vec3f(1e-12)) / max(white_lum, 1e-30);
    let white = max(physical * (1.0 - night) + NIGHT_WHITE * night, vec3f(1e-6));
    let full = vec3f(dot(white, LIGHT_LUMA)) / white;
    let adaptation = clamp(light_in.look_white.w, 0.0, 1.0);
    let balance = light_in.look_white.xyz * (vec3f(1.0) + (full - vec3f(1.0)) * adaptation);

    let air = max(light_in.eye_sun.w, 1e-6);
    let floor_ = added * NIGHT_SKY_ALBEDO / air;
    var sky_here = level_irradiance(height, dot(light_in.to_sun.xyz, light_in.enu_z.xyz));
    if (strength > 0.0) {
        sky_here += level_irradiance(height, dot(light_in.to_moon.xyz, light_in.enu_z.xyz)) * moon_rgb;
    }
    let level_reference = sky_here * ground + added;

    let k = exp2(light_in.look.x + light_in.enu_y.w + light_shown_ev(x) - x);
    switch (j) {
        case SLOT_ILLUMINANCE: { return vec4f(scale / air * k, 0.0); }
        case SLOT_FLOOR: { return vec4f(floor_ * k, 0.0); }
        case SLOT_SH_X: { return vec4f(gx * k, 0.0); }
        case SLOT_SH_Y: { return vec4f(gy * k, 0.0); }
        case SLOT_SH_Z: { return vec4f(gz * k, 0.0); }
        case SLOT_GROUND: { return vec4f(ground * k, 0.0); }
        case SLOT_ADDED: { return vec4f(added * k, 0.0); }
        case SLOT_LEAST: { return vec4f(least * k, 0.0); }
        case SLOT_LEAST_SKY: {
            return vec4f(floor_ * least / max(added, vec3f(1e-30)) * k, 0.0);
        }
        case SLOT_LEVEL_REF: { return vec4f(level_reference * k, 0.0); }
        case SLOT_AMBIENT: { return vec4f(ambient * k, 0.0); }
        case SLOT_GRADE: { return vec4f(balance, atmosphere.grade.w); }
        case EXTRA_AMBIENT: { return vec4f(ambient * k, light_in.extras_w.x); }
        case EXTRA_SUN: { return vec4f(transmitted * ground * k, light_in.extras_w.y); }
        case EXTRA_WHITE: { return vec4f(balance, light_in.extras_w.z); }
        case EXTRA_EXPOSURE: { return vec4f(k, ev100, x, dot(metered, LIGHT_LUMA)); }
        default: { return vec4f(0.0); }
    }
}
