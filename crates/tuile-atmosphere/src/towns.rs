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
//! holds them.

/// A town's colour: sodium and LED, a warm white.
pub const TOWN_COLOUR: [f32; 3] = [1.0, 0.78, 0.5];

/// The luminance weights the shader takes (Rec. 709).
pub const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The display level of the brightest town by default: none of its own
/// ([`TownLook::level`]).
pub const DEFAULT_TOWN_LEVEL: f32 = 0.0;

/// The brightest town's share of the frame's least light by default:
/// about eight times ground of a tenth's reflectance under it — the
/// brightest thing on a night side, never a flare.
pub const DEFAULT_TOWN_FLOOR_SHARE: f32 = 0.8;

/// The passage by default, in stops of the ground's own light over the
/// night floor: centred 15 stops over it, 6 wide — towns fully on 12 stops
/// over the floor (about where the sun is 6° under the horizon, the end of
/// civil twilight) and gone 18 stops over it (about 1° under the horizon,
/// before the sun reaches the ground, which is 19 stops over it).
pub const DEFAULT_TOWN_PASSAGE: [f32; 2] = [15.0, 6.0];

/// How towns are drawn: the specification's values, with their defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TownLook {
    /// The display level the brightest town is raised to where the frame's
    /// least light would draw it dimmer, in the uniform's units (pre-exposed
    /// light; one is a white texel under a light of one). 0: none — the
    /// level is the share of the least light alone.
    pub level: f32,
    /// The brightest town's share of the frame's least light.
    pub floor_share: f32,
    /// The passage: its centre and its width, in stops of the ground's own
    /// light over the night floor.
    pub passage: [f32; 2],
}

impl Default for TownLook {
    fn default() -> Self {
        Self {
            level: DEFAULT_TOWN_LEVEL,
            floor_share: DEFAULT_TOWN_FLOOR_SHARE,
            passage: DEFAULT_TOWN_PASSAGE,
        }
    }
}

impl TownLook {
    /// As the uniform holds it: x the level, y the share, z and w the
    /// passage's centre and width.
    pub fn uniform(&self) -> [f32; 4] {
        [
            self.level.max(0.0),
            self.floor_share.max(0.0),
            self.passage[0],
            self.passage[1].max(0.0),
        ]
    }
}

fn luma(v: [f32; 3]) -> f32 {
    LUMA[0] * v[0] + LUMA[1] * v[1] + LUMA[2] * v[2]
}

/// `a` and `b`'s larger, rounded over `b` on either side of where they
/// meet: exactly the larger where they differ by `b` or more — so exactly
/// `a` where `b` is nought — and in between `max + h² / 4b`, `h = b − |a −
/// b|`, whose slope runs from one to nought with no step.
pub fn smooth_max(a: f32, b: f32) -> f32 {
    let m = a.max(b);
    if b <= 0.0 {
        return m;
    }
    let h = (b - (a - b).abs()).max(0.0);
    m + h * h / (4.0 * b)
}

/// WGSL's `smoothstep`.
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The brightest town's level under a frame whose least light has the
/// luminance `least`: [`smooth_max`] of its share and the look's level.
pub fn town_level(least: f32, towns: [f32; 4]) -> f32 {
    smooth_max(towns[1] * least, towns[0])
}

/// How much of a town shows over ground whose own light, unclamped, has
/// the luminance `ground`, the night floor `floor`: 1 at night, 0 where
/// the sun reaches, the passage between.
pub fn town_passage(ground: f32, floor: f32, towns: [f32; 4]) -> f32 {
    let stops = (ground.max(1e-30) / floor.max(1e-30)).log2();
    let half = 0.5 * towns[3].max(1e-3);
    1.0 - smoothstep(towns[2] - half, towns[2] + half, stops)
}

/// The towns' light over a ground point lit `lit` (the night lights' 0 to
/// 1), under its own light `ground` (unclamped), in a frame whose least
/// light is `least` and night floor `floor`, drawn as `towns`
/// ([`TownLook::uniform`]).
pub fn town_light(
    lit: f32,
    ground: [f32; 3],
    least: [f32; 3],
    floor: [f32; 3],
    towns: [f32; 4],
) -> [f32; 3] {
    let level = town_level(luma(least).max(1e-30), towns);
    let fade = town_passage(luma(ground), luma(floor), towns);
    let shown = lit.max(0.0).powf(2.2) * level * fade;
    TOWN_COLOUR.map(|c| c * shown)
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

    fn air() -> &'static LutAtmosphere {
        static AIR: OnceLock<LutAtmosphere> = OnceLock::new();
        AIR.get_or_init(LutAtmosphere::today)
    }

    fn place() -> Geodetic {
        Geodetic {
            lon: 0.5f64.to_radians(),
            lat: 43.0f64.to_radians(),
            height: 500.0,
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

    /// Level ground's own light where the sun is `elevation` degrees up,
    /// unclamped, pre-exposed: its sky, its sun, the night floor.
    fn ground(light: &SkyLight, k: f32, elevation: f64) -> [f32; 3] {
        let mu = elevation.to_radians().sin();
        let sky = air().level_irradiance(place().height, mu);
        let sun = air().sunlight(LUT_RADIUS + place().height, mu);
        [0, 1, 2].map(|c| {
            let g = f64::from(light.ground[c]);
            ((g * (sky[c] + sun[c] * mu.max(0.0)) + f64::from(light.added[c])) * f64::from(k))
                as f32
        })
    }

    fn town(light: &SkyLight, k: f32, elevation: f64, towns: [f32; 4]) -> f32 {
        let (least, floor) = lights(light, k);
        luma(town_light(
            1.0,
            ground(light, k, elevation),
            least,
            floor,
            towns,
        ))
    }

    const COLOUR: f32 = 0.2126 * 1.0 + 0.7152 * 0.78 + 0.0722 * 0.5;

    #[test]
    fn in_a_frame_exposed_for_the_day_the_brightest_town_reads_at_its_level() {
        let (light, k) = frame(30.0);
        let (least, _) = lights(&light, k);
        // At the default, the frame's least light's share.
        let towns = TownLook::default().uniform();
        let shown = town(&light, k, -18.0, towns) / COLOUR;
        let share = 0.8 * luma(least);
        assert!(
            (shown - share).abs() <= 1e-5 * share,
            "{shown} against {share}"
        );
        // Given a level well over it, the level: raised by the smooth
        // maximum's rounding, a sixteenth of the share's square over it.
        let level = 4.0 * share;
        let towns = TownLook {
            level,
            ..TownLook::default()
        }
        .uniform();
        let shown = town(&light, k, -18.0, towns) / COLOUR;
        let rounded = level + share * share / (4.0 * level);
        assert!(
            (shown - rounded).abs() <= 1e-5 * level,
            "{shown} against {level}"
        );
        assert!(shown <= 1.02 * level, "{shown} against {level}");
    }

    #[test]
    fn in_a_frame_exposed_for_the_night_a_town_reads_as_it_always_did() {
        // Today's law: the least light's 0.8, faded between twice and forty
        // times it by the ground's light as drawn.
        let (light, k) = frame(-30.0);
        let (least, floor) = lights(&light, k);
        let towns = TownLook::default().uniform();
        for elevation in [-18.0, -25.0, -40.0] {
            let g = ground(&light, k, elevation);
            let drawn = luma(g).max(luma(least));
            let f = luma(least);
            let fade = 1.0 - smoothstep(2.0 * f, 40.0 * f, drawn);
            let before = COLOUR * 0.8 * f * fade;
            let now = luma(town_light(1.0, g, least, floor, towns));
            assert!(fade == 1.0, "{elevation}°: {fade}");
            assert!(
                (now - before).abs() <= 1e-5 * before,
                "{elevation}°: {now} against {before}"
            );
        }
    }

    #[test]
    fn towns_come_on_as_the_sun_goes_down_and_never_go_back() {
        let towns = TownLook::default().uniform();
        for e0 in [30.0, -30.0] {
            let (light, k) = frame(e0);
            let mut last = 0.0;
            let mut at = 20.0;
            while at >= -25.0 {
                let now = town(&light, k, at, towns);
                assert!(now >= last, "frame {e0}°, sun {at}°: {now} after {last}");
                last = now;
                at -= 0.05;
            }
            // Fully on by the end of civil twilight.
            let full = town(&light, k, -25.0, towns);
            assert!(town(&light, k, -6.5, towns) >= 0.99 * full, "frame {e0}°");
        }
    }

    #[test]
    fn ground_the_sun_reaches_has_no_town() {
        let towns = TownLook::default().uniform();
        for e0 in [30.0, 2.0, -30.0] {
            let (light, k) = frame(e0);
            for at in [60.0, 30.0, 10.0, 2.0, 0.0] {
                assert_eq!(town(&light, k, at, towns), 0.0, "frame {e0}°, sun {at}°");
            }
        }
    }

    #[test]
    fn a_town_moves_through_the_passage_and_through_an_exposure_ramp_without_a_step() {
        let towns = TownLook::default().uniform();
        let (light, k) = frame(30.0);
        // The terminator moving: a ground point's sun 0.05° lower each
        // frame, a minute of a day each at 60 frames a second of a fast
        // time-lapse. Never more than a twentieth of the town between two.
        let full = town(&light, k, -25.0, towns);
        let mut at = 2.0;
        let mut last = town(&light, k, at, towns);
        while at > -12.0 {
            at -= 0.05;
            let now = town(&light, k, at, towns);
            assert!(
                (now - last).abs() <= 0.05 * full,
                "sun {at}°: {last} → {now}"
            );
            last = now;
        }
        // The frame's least light ramping through the look's level: the
        // level follows it with no crease — its slope never changes by more
        // than a few hundredths of the ramp between two frames.
        let level = 0.3;
        let towns = [level, 0.8, 15.0, 6.0];
        let steps = 400;
        let levels: Vec<f32> = (0..=steps)
            .map(|i| {
                let least = 2.0 * level / 0.8 * i as f32 / steps as f32;
                town_level(least, towns)
            })
            .collect();
        let ramp = 2.0 * level / steps as f32;
        for w in levels.windows(3) {
            let (d0, d1) = (w[1] - w[0], w[2] - w[1]);
            assert!(d0 >= -1e-6 && d1 <= ramp + 1e-6, "{w:?}");
            assert!((d1 - d0).abs() <= 0.02 * ramp, "a crease: {d0} then {d1}");
        }
    }
}
