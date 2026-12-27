// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// Imagery that is the ground's own colour and no photograph (snow laid over
// it, its shade taken out) takes all of its facing: its colour as given is
// what ground square to the sun shows, and everything else is darker by what
// of that light it has.
const PHOTO_SHADE: f32 = 0.5;
const PHOTO_SHADE_MOST: f32 = 1.5;
const PHOTO_SHADE_TINT: f32 = 0.8;
const PHOTO_SUNLIT_TINT: f32 = 0.25;
const PHOTO_LIGHT_COLOUR: f32 = 0.5;
const PHOTO_REFERENCE_FACING: f32 = 0.5;
const ALBEDO_SHADE_TINT: f32 = 1.0;
const ALBEDO_SHADE_BLUE: vec3f = vec3f(0.58, 1.04, 1.84);
const ALBEDO_SHADE_BY_DAY: f32 = 0.8;
const ALBEDO_SUN_TINT: f32 = 0.38;
const ALBEDO_HIGH_SUN_TINT: f32 = 0.06;
const ALBEDO_BOUNCE: f32 = 0.05;
const ALBEDO_PALE: f32 = 0.8;
const ALBEDO_SHADE_EVEN: f32 = 0.85;
const ALBEDO_SKY_SIDE: f32 = 0.9;
const ALBEDO_SKY_LEAST: f32 = 0.15;
const ALBEDO_NEAR_VEIL: f32 = 0.25;
const ALBEDO_LEVEL: f32 = 0.78;
const ALBEDO_LOW_SUN: f32 = 0.75;

// Ground, or a thing on it, of the colour `base` as a reflectance: its own
// facing's light over that of ground square to the sun (`ALBEDO_*`), shown
// as bright as a photograph of the place is under the same sky, so that the
// two sit side by side.
fn reflectance_seen(
    base: vec3f, ground: vec3f, facing: vec3f, ambient: vec3f, sun_share: f32, veil_in: vec3f, through: vec3f,
) -> vec3f {
    let luma = vec3f(0.2126, 0.7152, 0.0722);
    let lights = lights_at(ground);
    let up = normalize(ground - atmosphere.centre.xyz);
    let toward = max(max(dot(up, atmosphere.sun.xyz), 0.0), PHOTO_REFERENCE_FACING);
    let facing_sun = max(dot(facing, atmosphere.sun.xyz), 0.0) * sun_share;
    let sky_level = ground_light_of(lights, up, ambient, 0.0);
    let own = ground_light_of(lights, facing, ambient, 0.0) + lights.sun * facing_sun;
    let beams = lights.sun * toward;
    let level = dot(sky_level + beams, luma);
    let share = dot(own, luma) / max(dot(sky_level + lights.sun, luma), 1e-30);
    // Its own light's colour, and none of the reference's.
    let own_colour = own / max(dot(own, luma), 1e-30);
    let height = dot(up, atmosphere.sun.xyz);
    // From the dusk to the dawn too, until the night is deep.
    let day = mix(0.5, 1.0, smoothstep(-0.3, -0.12, height));
    // The part of its light that is the sun's: a slope the sun grazes is lit
    // by it, and no shade.
    let sunny = smoothstep(0.0, 0.4, dot(lights.sun * facing_sun, luma) / max(dot(own, luma), 1e-30));
    let shade = mix(vec3f(1.0), mix(own_colour, ALBEDO_SHADE_BLUE, ALBEDO_SHADE_BY_DAY * day), ALBEDO_SHADE_TINT);
    let hue = mix(shade, mix(vec3f(1.0), own_colour, mix(ALBEDO_SUN_TINT, ALBEDO_HIGH_SUN_TINT, smoothstep(0.03, 0.22, height))), sunny);
    // Over that of level ground, so that a snowfield in the shade is as it was.
    let side = normalize(atmosphere.sun.xyz - up * height + up * 0.8);
    let open = clamp((dot(facing, side) + 0.3) / (dot(up, side) + 0.3), ALBEDO_SKY_LEAST, 1.5);
    let relief = mix(1.0, open, ALBEDO_SKY_SIDE * day * (1.0 - sunny));
    let shown = relief * ALBEDO_LEVEL * mix(ALBEDO_LOW_SUN, 1.0, smoothstep(0.0, 0.3, height)) * share * hue
        + base * hue * (ALBEDO_BOUNCE * (1.0 - facing_sun));
    // How bright, from the photograph's own rule; its colour, warm with the
    // sun's in the shade too, is the hue's to say here.
    let baked = baked_light(base, vec3f(level), beams);
    // That rule's contrast is a sunlit picture's: in the shade it takes dark
    // rock to black, its detail with it. There rock is under the snow beside
    // it by what it reflects, and no more. By a low sun and at night
    // the contrast is all there is to tell one from the other.
    let pale = vec3f(ALBEDO_PALE);
    let even = dot(base, luma) / ALBEDO_PALE * dot(baked_light(pale, vec3f(level), beams), luma);
    let shown_luma = mix(dot(baked, luma), even, ALBEDO_SHADE_EVEN * (1.0 - sunny) * smoothstep(-0.05, 0.25, height));
    let lit = base * (shown_luma / max(dot(base, luma), 1e-6));
    // Towards a low sun a kilometre of air is a warm veil that turns the blue
    // of a shade to grey: near ground is seen through clearer, bluer air.
    let hazed = veil_graded(veil_in);
    let clear = ALBEDO_NEAR_VEIL * dot(hazed, luma) * ALBEDO_SHADE_BLUE;
    let veil = mix(clear, hazed, smoothstep(2500.0, 15000.0, length(ground)));
    return through_the_air(
        lit * shown,
        // The night's least light is the night's: by day it lifted every rock
        // in the shade to one flat tone, its relief and its strata under it.
        base * (1.0 - smoothstep(-0.12, 0.0, height)), lights, up, ambient,
        veil, through,
    );
}

