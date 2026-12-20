// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The towns' light, on the CPU: what `hillaire.wgsl`'s `town_light` draws
//! of the night lights over a ground point, the twin its GPU tests are
//! checked against.
//!
//! Two parts, each a continuous function of its inputs:
//!
//! - **The level** of the brightest town: a share of the frame's least
//!   light ([`SkyLight::least`](crate::SkyLight::least)), today's level,
//!   raised to a display level of its own where the frame's least light is
//!   under it ([`TownLook::level`]): a smooth maximum, exactly the larger of
//!   the two away from where they meet, with no crease where they do.
//! - **The passage**: towns come on as the ground's own light — its sun,
//!   Moon and sky, unclamped — falls towards the night floor
//!   ([`SkyLight::added`](crate::SkyLight::added)). Both lights are
//!   pre-exposed by the same factor, so their ratio, in stops, is the same
//!   in every frame: the passage sits at one place on the globe, whatever
//!   the exposure. A smoothstep over those stops, [`TownLook::passage`].
//!
//! Every light here is in the renderer's units, pre-exposed: as the uniform
//! holds them. Every number of the drawing is the look's ([`TownLook`]);
//! the module's own constants are its defaults, named once.

use crate::REC709_LUMA;

/// A town's colour temperature by default, kelvin: a warm white for
/// sodium and LED street light, the black body whose colour against the
/// sun's white ([`crate::stars::colour_of`]), its largest channel one, is
/// within a display code of the warm white towns were first drawn with
/// (1, 0.78, 0.5): 1, 0.772, 0.500 ([`TownLook::colour`]).
pub const DEFAULT_TOWN_COLOUR_KELVIN: f32 = 4130.0;

/// The display level of the brightest town by default: none of its own
/// ([`TownLook::level`]).
pub const DEFAULT_TOWN_LEVEL: f32 = 0.0;

/// The width of the rounding between the least light's share and the
/// look's level by default, as a share of the level: rounded over one whole
/// level on either side of where they meet ([`TownLook::level_rounding`]).
pub const DEFAULT_TOWN_LEVEL_ROUNDING: f32 = 1.0;

/// The brightest town's share of the frame's least light by default:
/// about eight times ground of a tenth's reflectance under it — the
/// brightest thing on a night side, never a flare.
pub const DEFAULT_TOWN_FLOOR_SHARE: f32 = 0.8;

/// The passage by default, in stops of the ground's own light over the
/// night floor: centred 15 stops over it, 6 wide — towns fully on 12 stops
/// over the floor (about where the sun is 6° under the horizon, the end of
/// civil twilight) and gone 18 stops over it (about 1° under the horizon,
/// before the sun reaches the ground, which is 19 stops over it).
pub const DEFAULT_TOWN_PASSAGE: TownPassage = TownPassage {
    centre: 15.0,
    width: 6.0,
};

/// The exponent that takes the night map's stored value back to light by
/// default: the map is a picture, encoded for a display of gamma 2.2 — the
/// sRGB reference display's (IEC 61966-2-1, its reference conditions) —
/// and decoded by it ([`TownLook::lights_exponent`]).
pub const DEFAULT_TOWN_LIGHTS_EXPONENT: f32 = 2.2;

/// The least light a ratio or a logarithm is taken of: under any light the
/// renderer holds, over `f32`'s smallest normal — a guard against nought,
/// not a level (`hillaire.wgsl` guards alike).
const NO_LIGHT: f32 = 1e-30;

/// The quadratic smooth maximum's own coefficient: `max + h² / (4 w)`
/// over a rounding `w` meets each side with the slope it has there (one,
/// nought) — the polynomial smooth minimum's form, turned to a maximum.
const SMOOTH_MAX_QUADRATIC: f32 = 4.0;

/// The towns' passage across the terminator, in stops of the ground's own
/// light over the night floor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TownPassage {
    /// Where towns are half on.
    pub centre: f32,
    /// Over how many stops they come on: fully on half of it under the
    /// centre, gone half of it over. Nought or less: a step at the centre.
    pub width: f32,
}

/// How towns are drawn: the specification's values, with their defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TownLook {
    /// The display level the brightest town is raised to where the frame's
    /// least light would draw it dimmer, in the uniform's units (pre-exposed
    /// light; one is a white texel under a light of one). 0: none — the
    /// level is the share of the least light alone.
    pub level: f32,
    /// The width of the rounding between the share and [`Self::level`], as
    /// a share of the level: the two meet with no crease over that much on
    /// either side.
    pub level_rounding: f32,
    /// The brightest town's share of the frame's least light.
    pub floor_share: f32,
    /// Where towns come on across the terminator.
    pub passage: TownPassage,
    /// A town's colour temperature, kelvin: its colour is a black body's
    /// against the sun's white ([`Self::colour`]).
    pub colour_kelvin: f32,
    /// The exponent that takes the night map's stored value (0 to 1) back
    /// to light.
    pub lights_exponent: f32,
}

impl Default for TownLook {
    fn default() -> Self {
        Self {
            level: DEFAULT_TOWN_LEVEL,
            level_rounding: DEFAULT_TOWN_LEVEL_ROUNDING,
            floor_share: DEFAULT_TOWN_FLOOR_SHARE,
            passage: DEFAULT_TOWN_PASSAGE,
            colour_kelvin: DEFAULT_TOWN_COLOUR_KELVIN,
            lights_exponent: DEFAULT_TOWN_LIGHTS_EXPONENT,
        }
    }
}

/// [`TownLook`] as `hillaire.wgsl`'s `Towns` holds it, byte for byte: the
/// packed form, at the GPU boundary only.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TownUniform {
    /// x the level, y the floor share, z and w the passage's centre and
    /// width.
    pub law: [f32; 4],
    /// xyz the colour, w the night map's exponent.
    pub colour: [f32; 4],
    /// x the rounding's width, in the level's units; yzw unused.
    pub rounding: [f32; 4],
}

impl TownLook {
    /// The look as drawn: every value in its domain — no negative level,
    /// share, width, temperature or exponent.
    pub fn drawn(&self) -> Self {
        Self {
            level: self.level.max(0.0),
            level_rounding: self.level_rounding.max(0.0),
            floor_share: self.floor_share.max(0.0),
            passage: TownPassage {
                centre: self.passage.centre,
                width: self.passage.width.max(0.0),
            },
            colour_kelvin: self.colour_kelvin.max(0.0),
            lights_exponent: self.lights_exponent.max(0.0),
        }
    }

    /// A town's colour, linear sRGB: a black body's at
    /// [`Self::colour_kelvin`] against the sun's white, its largest channel
    /// one — a fully lit texel draws its brightest channel at the level. No
    /// light at all (a temperature of nought): no colour.
    pub fn colour(&self) -> [f32; 3] {
        let c = crate::stars::colour_of(f64::from(self.colour_kelvin.max(0.0)));
        let most = c.iter().copied().fold(0.0, f64::max);
        if most > 0.0 {
            c.map(|v| (v / most) as f32)
        } else {
            [0.0; 3]
        }
    }

    /// The width of the rounding, in the level's units.
    fn rounding(&self) -> f32 {
        self.level * self.level_rounding
    }

    /// As the uniform holds it.
    pub fn uniform(&self) -> TownUniform {
        let d = self.drawn();
        TownUniform {
            law: [d.level, d.floor_share, d.passage.centre, d.passage.width],
            colour: {
                let c = d.colour();
                [c[0], c[1], c[2], d.lights_exponent]
            },
            rounding: [d.rounding(), 0.0, 0.0, 0.0],
        }
    }
}

/// The luminance of linear sRGB `v`.
pub fn luma(v: [f32; 3]) -> f32 {
    (0..3).map(|i| REC709_LUMA[i] as f32 * v[i]).sum()
}

/// `a` and `b`'s larger, rounded over `width` on either side of where they
/// meet: exactly the larger where they differ by `width` or more, and in
/// between `max + h² / 4w`, `h = w − |a − b|`, whose slope runs from one to
/// nought with no step. A width of nought or less: the plain maximum.
pub fn smooth_max(a: f32, b: f32, width: f32) -> f32 {
    let m = a.max(b);
    if width <= 0.0 {
        return m;
    }
    let h = (width - (a - b).abs()).max(0.0);
    m + h * h / (SMOOTH_MAX_QUADRATIC * width)
}

/// WGSL's `smoothstep`, and its step where the edges meet.
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The brightest town's level under a frame whose least light has the
/// luminance `least`: [`smooth_max`] of its share and the look's level.
pub fn town_level(least: f32, look: &TownLook) -> f32 {
    let d = look.drawn();
    smooth_max(d.floor_share * least, d.level, d.rounding())
}

/// How much of a town shows over ground whose own light, unclamped, has
/// the luminance `ground`, the night floor `floor`: 1 at night, 0 where
/// the sun reaches, the passage between.
pub fn town_passage(ground: f32, floor: f32, look: &TownLook) -> f32 {
    let p = look.drawn().passage;
    let stops = (ground.max(NO_LIGHT) / floor.max(NO_LIGHT)).log2();
    let half = p.width / 2.0;
    1.0 - smoothstep(p.centre - half, p.centre + half, stops)
}

/// The towns' light over a ground point lit `lit` (the night map's 0 to
/// 1), under its own light `ground` (unclamped), in a frame whose least
/// light is `least` and night floor `floor`, drawn as `look`.
pub fn town_light(
    lit: f32,
    ground: [f32; 3],
    least: [f32; 3],
    floor: [f32; 3],
    look: &TownLook,
) -> [f32; 3] {
    let d = look.drawn();
    let level = town_level(luma(least).max(NO_LIGHT), &d);
    let fade = town_passage(luma(ground), luma(floor), &d);
    let shown = lit.max(0.0).powf(d.lights_exponent) * level * fade;
    d.colour().map(|c| c * shown)
}

/// The reflectance the towns' light is stated for: [`town_light`] is what
/// ground of a tenth's reflectance shows under the towns' light — the
/// level's own definition ([`DEFAULT_TOWN_FLOOR_SHARE`]: about eight times
/// such ground under the frame's least light), the same tenth the night
/// floor and the veil's bound take in `seen.wgsl`. A reflectance, no unit.
pub const TOWN_REFERENCE_REFLECTANCE: f32 = 0.1;

/// The towns' light on ground of `reflectance` (per channel, 0 to 1): the
/// streets, roofs and fields under it light up by what they send back of
/// it, as they do by day — ground darker than a tenth's shows less of it,
/// brighter more. `town` is [`town_light`]'s, the light ground of
/// [`TOWN_REFERENCE_REFLECTANCE`] shows. Of the point alone: nothing else
/// the frame holds moves it.
pub fn town_on_ground(town: [f32; 3], reflectance: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| town[c] * reflectance[c] / TOWN_REFERENCE_REFLECTANCE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hillaire::{Moment, SkyLight, LUT_RADIUS};
    use crate::look::SkyLook;
    use crate::LutAtmosphere;
    use glam::DVec3;
    use std::sync::OnceLock;
    use tuile_core::geo::{enu_frame, Geodetic};

    /// Any mid-latitude place on land, a little over the sea: the law has
    /// no place in it (the Pyrenees' foothills, degrees and metres).
    const PLACE: (f64, f64, f64) = (0.5, 43.0, 500.0);

    /// The sun's elevation, degrees, of a frame exposed for the day.
    const DAY_FRAME: f64 = 30.0;
    /// … and of one exposed for the night.
    const NIGHT_FRAME: f64 = -30.0;
    /// Astronomical night begins with the sun 18° under the horizon (the
    /// almanacs' twilight lines: 6°, 12°, 18°).
    const ASTRONOMICAL_NIGHT: f64 = -18.0;
    /// Civil twilight ends with the sun 6° under the horizon.
    const CIVIL_DUSK: f64 = -6.0;
    /// A sun well into the night, for a town fully on.
    const DEEP_NIGHT: f64 = -25.0;
    /// The sun's step between two frames of a fast time-lapse, degrees: a
    /// minute of a day each.
    const SUN_STEP: f64 = 0.05;
    /// Relative agreement between a formula and its twin.
    const SAME: f32 = 1e-5;

    fn air() -> &'static LutAtmosphere {
        static AIR: OnceLock<LutAtmosphere> = OnceLock::new();
        AIR.get_or_init(LutAtmosphere::today)
    }

    fn place() -> Geodetic {
        Geodetic {
            lon: PLACE.0.to_radians(),
            lat: PLACE.1.to_radians(),
            height: PLACE.2,
        }
    }

    /// A frame exposed where the sun is `elevation` degrees up, due south,
    /// under the film's default look; and its exposure's scale.
    fn frame(elevation: f64) -> (SkyLight, f32) {
        let look = SkyLook::default();
        let at = place();
        let e = elevation.to_radians();
        let to_sun = enu_frame(at) * DVec3::new(0.0, -e.cos(), e.sin());
        let moment = Moment {
            to_sun_ecef: to_sun,
            moon: None,
            compensation_ev: 0.0,
        };
        let light = air().light(air(), at, moment, &[], look.calibration);
        let k = look.exposure_scale(&light);
        (light, k)
    }

    /// The pre-exposed lights `town_light` reads in that frame: the least
    /// light and the night floor.
    fn lights(light: &SkyLight, k: f32) -> ([f32; 3], [f32; 3]) {
        (light.least.map(|c| c * k), light.added.map(|c| c * k))
    }

    /// Level ground's own light where the sun is truly `elevation` degrees
    /// up, unclamped, pre-exposed: its sky, its sun's beam where the air
    /// lifts it (`ground_lights`), the night floor.
    fn ground(light: &SkyLight, k: f32, elevation: f64) -> [f32; 3] {
        let mu = elevation.to_radians().sin();
        let seen =
            crate::refraction::RefractionField::of(air().params()).lifted_mu(place().height, mu);
        let sky = air().level_irradiance(place().height, mu);
        let sun = air().sunlight(LUT_RADIUS + place().height, seen);
        [0, 1, 2].map(|c| {
            let g = f64::from(light.ground[c]);
            ((g * (sky[c] + sun[c] * seen.max(0.0)) + f64::from(light.added[c])) * f64::from(k))
                as f32
        })
    }

    fn town(light: &SkyLight, k: f32, elevation: f64, look: &TownLook) -> f32 {
        let (least, floor) = lights(light, k);
        luma(town_light(
            1.0,
            ground(light, k, elevation),
            least,
            floor,
            look,
        ))
    }

    #[test]
    fn in_a_frame_exposed_for_the_day_the_brightest_town_reads_at_its_level() {
        let (light, k) = frame(DAY_FRAME);
        let (least, _) = lights(&light, k);
        let look = TownLook::default();
        let colour = luma(look.colour());
        // At the default, the frame's least light's share.
        let shown = town(&light, k, ASTRONOMICAL_NIGHT, &look) / colour;
        let share = look.floor_share * luma(least);
        assert!(
            (shown - share).abs() <= SAME * share,
            "{shown} against {share}"
        );
        // Given a level well over it — past the rounding's reach — the
        // level, raised by the rounding: `h² / 4w` with `h = w − (level −
        // share)`, `w` the rounding's width.
        let over = 4.0;
        let level = over * share;
        let look = TownLook { level, ..look };
        let shown = town(&light, k, ASTRONOMICAL_NIGHT, &look) / colour;
        let w = level * look.level_rounding;
        let h = (w - (level - share)).max(0.0);
        let rounded = level + h * h / (SMOOTH_MAX_QUADRATIC * w);
        assert!(
            (shown - rounded).abs() <= SAME * level,
            "{shown} against {rounded}"
        );
    }

    #[test]
    fn in_a_frame_exposed_for_the_night_a_town_reads_as_it_always_did() {
        // The law before the passage: the least light's share, faded
        // between twice and forty times it by the ground's light as drawn.
        const BEFORE_FADE: [f32; 2] = [2.0, 40.0];
        let (light, k) = frame(NIGHT_FRAME);
        let (least, floor) = lights(&light, k);
        let look = TownLook::default();
        for elevation in [ASTRONOMICAL_NIGHT, DEEP_NIGHT, 2.0 * DEEP_NIGHT] {
            let g = ground(&light, k, elevation);
            let drawn = luma(g).max(luma(least));
            let f = luma(least);
            let fade = 1.0 - smoothstep(BEFORE_FADE[0] * f, BEFORE_FADE[1] * f, drawn);
            let before = luma(look.colour()) * look.floor_share * f * fade;
            let now = luma(town_light(1.0, g, least, floor, &look));
            assert!(fade == 1.0, "{elevation}°: {fade}");
            assert!(
                (now - before).abs() <= SAME * before,
                "{elevation}°: {now} against {before}"
            );
        }
    }

    #[test]
    fn towns_come_on_as_the_sun_goes_down_and_never_go_back() {
        let look = TownLook::default();
        for e0 in [DAY_FRAME, NIGHT_FRAME] {
            let (light, k) = frame(e0);
            let mut last = 0.0;
            let mut at = DAY_FRAME;
            while at >= DEEP_NIGHT {
                let now = town(&light, k, at, &look);
                assert!(now >= last, "frame {e0}°, sun {at}°: {now} after {last}");
                last = now;
                at -= SUN_STEP;
            }
            // Fully on by the end of civil twilight (the default passage's
            // full end, 12 stops over the floor, lies about there).
            let full = town(&light, k, DEEP_NIGHT, &look);
            let dusk = town(&light, k, CIVIL_DUSK - 10.0 * SUN_STEP, &look);
            assert!(dusk >= 0.99 * full, "frame {e0}°");
        }
    }

    #[test]
    fn ground_the_sun_reaches_has_no_town() {
        let look = TownLook::default();
        for e0 in [DAY_FRAME, 2.0, NIGHT_FRAME] {
            let (light, k) = frame(e0);
            for at in [60.0, DAY_FRAME, 10.0, 2.0, 0.0] {
                assert_eq!(town(&light, k, at, &look), 0.0, "frame {e0}°, sun {at}°");
            }
        }
    }

    #[test]
    fn a_town_moves_through_the_passage_and_through_an_exposure_ramp_without_a_step() {
        let look = TownLook::default();
        let (light, k) = frame(DAY_FRAME);
        // The terminator moving a sun step a frame: never more than a
        // twentieth of the town between two.
        let most = 0.05;
        let full = town(&light, k, DEEP_NIGHT, &look);
        let mut at = 2.0;
        let mut last = town(&light, k, at, &look);
        while at > 2.0 * CIVIL_DUSK {
            at -= SUN_STEP;
            let now = town(&light, k, at, &look);
            assert!(
                (now - last).abs() <= most * full,
                "sun {at}°: {last} → {now}"
            );
            last = now;
        }
        // The frame's least light ramping through the look's level, from
        // nought to twice the light whose share is the level: the level
        // follows it with no crease — its slope never changes by more than
        // a few hundredths of the ramp between two frames.
        let look = TownLook { level: 0.3, ..look };
        let steps = 400;
        let top = 2.0 * look.level / look.floor_share;
        let levels: Vec<f32> = (0..=steps)
            .map(|i| town_level(top * i as f32 / steps as f32, &look))
            .collect();
        let ramp = 2.0 * look.level / steps as f32;
        for w in levels.windows(3) {
            let (d0, d1) = (w[1] - w[0], w[2] - w[1]);
            assert!(d0 >= -1e-6 && d1 <= ramp + 1e-6, "{w:?}");
            assert!((d1 - d0).abs() <= 0.02 * ramp, "a crease: {d0} then {d1}");
        }
    }

    /// Every field of the look reaches the drawing: changed alone, it
    /// changes a town that shows — the test that fails when a field is
    /// ignored.
    #[test]
    fn every_field_of_the_look_changes_the_town_it_draws() {
        let (light, k) = frame(DAY_FRAME);
        let (least, floor) = lights(&light, k);
        let base = TownLook {
            level: 1.5 * look_share(&least),
            ..TownLook::default()
        };
        // In the passage, half lit, a little off its centre, and near
        // where the share and the level meet: every field bites there.
        let lit = 0.5;
        let stops = base.passage.centre + base.passage.width / 4.0;
        let g = luma(floor) * stops.exp2();
        let at = |look: &TownLook| town_light(lit, [g; 3], least, floor, look);
        let drawn = at(&base);
        let moved = [
            (
                "level",
                TownLook {
                    level: 2.0 * base.level,
                    ..base
                },
            ),
            (
                "level_rounding",
                TownLook {
                    level_rounding: 0.5 * base.level_rounding,
                    ..base
                },
            ),
            (
                "floor_share",
                TownLook {
                    floor_share: 1.2 * base.floor_share,
                    ..base
                },
            ),
            (
                "passage.centre",
                TownLook {
                    passage: TownPassage {
                        centre: base.passage.centre + 1.0,
                        ..base.passage
                    },
                    ..base
                },
            ),
            (
                "passage.width",
                TownLook {
                    passage: TownPassage {
                        width: 2.0 * base.passage.width,
                        ..base.passage
                    },
                    ..base
                },
            ),
            (
                "colour_kelvin",
                TownLook {
                    colour_kelvin: 2.0 * base.colour_kelvin,
                    ..base
                },
            ),
            (
                "lights_exponent",
                TownLook {
                    lights_exponent: 1.0,
                    ..base
                },
            ),
        ];
        // Every field is checked before the test fails, so a run names
        // each one ignored.
        let ignored: Vec<&str> = moved
            .iter()
            .filter(|(_, look)| {
                let other = at(look);
                (0..3).all(|c| (other[c] - drawn[c]).abs() <= 1e-3 * drawn[c].abs())
            })
            .map(|(name, _)| *name)
            .collect();
        assert!(ignored.is_empty(), "fields ignored: {ignored:?}");
    }

    /// The least light's share at the default: where the level bites.
    fn look_share(least: &[f32; 3]) -> f32 {
        TownLook::default().floor_share * luma(*least)
    }

    /// The colour the default temperature gives, against the warm white
    /// towns were first drawn with: within a display code — a hundredth of
    /// a channel, linear.
    #[test]
    fn the_default_colour_is_the_warm_white_towns_were_drawn_with() {
        const FIRST_DRAWN: [f32; 3] = [1.0, 0.78, 0.5];
        let colour = TownLook::default().colour();
        for c in 0..3 {
            assert!(
                (colour[c] - FIRST_DRAWN[c]).abs() <= 0.01,
                "channel {c}: {colour:?} against {FIRST_DRAWN:?}"
            );
        }
    }

    /// A town's colour follows its temperature: warmer under fewer kelvin,
    /// its largest channel one.
    #[test]
    fn a_town_s_colour_follows_its_temperature() {
        let at = |k: f32| {
            TownLook {
                colour_kelvin: k,
                ..TownLook::default()
            }
            .colour()
        };
        let (warm, cool) = (
            at(DEFAULT_TOWN_COLOUR_KELVIN / 2.0),
            at(DEFAULT_TOWN_COLOUR_KELVIN),
        );
        assert!(warm[2] / warm[0] < cool[2] / cool[0], "{warm:?}, {cool:?}");
        assert_eq!(warm.iter().copied().fold(0.0, f32::max), 1.0);
        assert_eq!(at(0.0), [0.0; 3]);
    }

    #[test]
    fn a_passage_of_no_width_is_a_step_at_its_centre() {
        let look = TownLook {
            passage: TownPassage {
                width: 0.0,
                ..DEFAULT_TOWN_PASSAGE
            },
            ..TownLook::default()
        };
        let floor = 1.0;
        let c = look.passage.centre;
        assert_eq!(town_passage((c - 0.01).exp2(), floor, &look), 1.0);
        assert_eq!(town_passage((c + 0.01).exp2(), floor, &look), 0.0);
    }

    /// The towns' light on ground is the ground's own share of it: the
    /// town's light itself on ground of the reference reflectance, in
    /// proportion to the reflectance elsewhere, channel by channel.
    #[test]
    fn ground_shows_the_towns_light_by_its_reflectance() {
        let town = [0.6, 0.46, 0.3];
        assert_eq!(town_on_ground(town, [TOWN_REFERENCE_REFLECTANCE; 3]), town);
        let dark = town_on_ground(town, [0.05; 3]);
        let bright = town_on_ground(town, [0.4; 3]);
        for c in 0..3 {
            assert!((bright[c] / dark[c] - 8.0).abs() < 1e-5);
        }
        let tinted = town_on_ground(town, [0.2, 0.1, 0.05]);
        assert!((tinted[0] - 2.0 * town[0]).abs() < 1e-6);
        assert!((tinted[1] - town[1]).abs() < 1e-6);
        assert!((tinted[2] - 0.5 * town[2]).abs() < 1e-6);
        assert_eq!(town_on_ground(town, [0.0; 3]), [0.0; 3]);
    }
}
