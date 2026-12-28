// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The veil over the ground as the renderers draw it: the air's light
//! between the eye and the ground, bounded where the ground is still seen
//! and let go as the air hides it. `hillaire.wgsl`'s `veil_over_ground` is
//! its twin, in f32.
//!
//! The bound keeps the relief under a twilight sky: there the air, still
//! lit high above, would lay over ground lit by little a uniform grey
//! many times the ground's own light. Bounded, the veil is never more than
//! a few times the light of ground of a tenth's reflectance under it (the
//! bound `B` of [`VeilLaw`]), softly (`v / √(1 + (v/B)²)`), keeping its
//! colour.
//!
//! The bound is there for the ground the eye still sees, and the air lets
//! through `T` of it: the veil drawn is the bounded veil where all of the
//! ground is seen and the air's whole veil where none of it is, in
//! proportion — `mix(bounded, veil, 1 − T)`. The share released is the
//! share of the ground the air hides, the very share by which the air's
//! own light replaces the ground's along the line (`L = L₀·T + L_air·(1 −
//! T)`), so the law adds no scale of its own: no threshold, no power, no
//! distance. It is smooth in `T`, so two grounds one behind the other
//! (a ridge before a plain) differ by what their transmittances differ by,
//! never by a switch one has crossed and the other has not; and towards
//! the horizon seen from a height, where `T` goes to nought, the ground
//! goes to the air's light beside it and the horizon merges into the sky.

use crate::REC709_LUMA;

/// The share of the ground's light a tenth's reflectance sends back: the
/// reflectance the bound is stated against.
pub const BOUND_REFLECTANCE: f64 = 0.1;

fn luma(c: [f64; 3]) -> f64 {
    c[0] * REC709_LUMA[0] + c[1] * REC709_LUMA[1] + c[2] * REC709_LUMA[2]
}

/// The law of the veil drawn over the ground: one continuous family.
///
/// - `strength` is the bound's, `1/B`: the veil is held softly under `B`
///   times the radiance of ground of [`BOUND_REFLECTANCE`] under the same
///   light. Nought is no bound: the air's whole veil, the physics.
/// - `release` is the power `p` of the share let go, `1 − T^p`: the share
///   of the ground the air hides when `p` is one. At nought the bound
///   never lets go, `v / √(1 + (v/B)²)` over the whole of the ground, the
///   hidden ground included; towards infinity it lets go wherever the air
///   takes anything — no bound again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VeilLaw {
    pub strength: f64,
    pub release: f64,
}

impl VeilLaw {
    /// No bound: the air's whole veil.
    pub const PHYSICAL: Self = Self {
        strength: 0.0,
        release: 1.0,
    };

    /// The law of a bound `bound` (how many times the light of ground of
    /// [`BOUND_REFLECTANCE`] the veil may reach; 0, none) and a release of
    /// power `release`: the tuning values' ([`crate::tuning::VEIL_BOUND`],
    /// [`crate::tuning::VEIL_RELEASE`]).
    pub fn of(bound: f64, release: f64) -> Self {
        Self {
            strength: if bound > 0.0 { 1.0 / bound } else { 0.0 },
            release,
        }
    }

    /// The engine's default: no bound. Fitted against Koschmieder's
    /// contrast transmittance and the edges a bound adds at depth steps
    /// (the calibration program's `veil` fit), the strength goes to its
    /// bound of nought; the release, with nothing left to release, is not
    /// identified.
    pub const DEFAULT: Self = Self::PHYSICAL;

    /// The veil `veil` over ground that the air lets `through` of (the
    /// luminance of its transmittance), the ground lit by `light` (the
    /// luminance of the irradiance on it, in the veil's units).
    pub fn over_ground(&self, veil: [f64; 3], through: f64, light: f64) -> [f64; 3] {
        let base = BOUND_REFLECTANCE * light / std::f64::consts::PI;
        let x = self.strength * luma(veil) / base.max(1e-30);
        let held = 1.0 / (1.0 + x * x).sqrt();
        // A power of nought lets nothing go, ground the air hides whole
        // included: the shader's `pow` does not promise `0^0`, so neither
        // twin relies on it.
        let let_go = if self.release > 0.0 {
            1.0 - through.clamp(0.0, 1.0).powf(self.release)
        } else {
            0.0
        };
        let scale = held + (1.0 - held) * let_go;
        veil.map(|c| c * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hillaire::LUT_RADIUS;
    use crate::{AtmosphereParams, LutAtmosphere};
    use glam::DVec3;

    /// The bound of six, let go linearly: a point inside the family.
    const BOUNDED: VeilLaw = VeilLaw {
        strength: 1.0 / 6.0,
        release: 1.0,
    };

    #[test]
    fn the_ground_seen_whole_is_bounded_and_the_ground_hidden_is_all_air() {
        let veil = [0.04, 0.03, 0.05];
        let light = 0.1;
        let whole = BOUNDED.over_ground(veil, 1.0, light);
        assert!(luma(whole) < luma(veil));
        assert_eq!(BOUNDED.over_ground(veil, 0.0, light), veil);
        assert_eq!(VeilLaw::PHYSICAL.over_ground(veil, 0.7, light), veil);
        // Between, never under the bound nor over the air, and its colour
        // the air's.
        for i in 0..=100 {
            let t = f64::from(i) / 100.0;
            let v = BOUNDED.over_ground(veil, t, light);
            for c in 0..3 {
                assert!(
                    v[c] >= whole[c] - 1e-15 && v[c] <= veil[c] + 1e-15,
                    "{t}: {v:?}"
                );
                assert!((v[c] / veil[c] - v[1] / veil[1]).abs() < 1e-12);
            }
        }
    }

    /// A release of nought is the veil drawn before there was one: held
    /// softly under the bound wherever the ground is, `v / √(1 + (v/B)²)`,
    /// whatever the air lets through of it, ground it hides whole included.
    #[test]
    fn a_release_of_nought_holds_the_bound_over_all_the_ground() {
        let law = VeilLaw::of(6.0, 0.0);
        let veil = [0.04, 0.03, 0.05];
        let light = 0.1;
        let cap = 6.0 * BOUND_REFLECTANCE * light / std::f64::consts::PI;
        let v = luma(veil);
        let held = veil.map(|c| c / (1.0 + (v / cap) * (v / cap)).sqrt());
        for t in [0.0, 1e-9, 0.25, 0.5, 1.0] {
            let drawn = law.over_ground(veil, t, light);
            for c in 0..3 {
                assert!((drawn[c] - held[c]).abs() < 1e-15, "{t}: {drawn:?}");
            }
        }
    }

    #[test]
    fn the_veil_drawn_is_smooth_in_what_the_air_lets_through() {
        // No step anywhere in T: a change of T by δ moves the veil by no
        // more than p·δ times the veil the bound took away (p ≥ 1 here).
        for law in [
            BOUNDED,
            VeilLaw {
                strength: 0.5,
                release: 2.0,
            },
        ] {
            for (veil, light) in [([0.04; 3], 0.1), ([0.01; 3], 0.3), ([1e-5; 3], 0.03)] {
                let taken = luma(veil) - luma(law.over_ground(veil, 1.0, light));
                let mut last = luma(law.over_ground(veil, 0.0, light));
                for i in 1..=10_000 {
                    let t = f64::from(i) / 10_000.0;
                    let now = luma(law.over_ground(veil, t, light));
                    assert!(
                        (now - last).abs() <= law.release * taken * 1e-4 * (1.0 + 1e-6) + 1e-18,
                        "{t}"
                    );
                    last = now;
                }
            }
        }
    }

    /// The light drawn of ground of a tenth's reflectance `distance`
    /// metres along `dir` from `height` (ground there at the line's own
    /// height), under `law` and with the air's whole veil, and the
    /// luminance of what the air lets through.
    struct Seen {
        drawn: f64,
        free: f64,
        through: f64,
    }

    fn seen(
        air: &LutAtmosphere,
        law: VeilLaw,
        height: f64,
        dir: DVec3,
        sun: DVec3,
        distance: f64,
    ) -> Seen {
        let ray = air.march(height, dir, sun, Some(distance), 256, false);
        let p = DVec3::new(0.0, 0.0, LUT_RADIUS + height) + dir * distance;
        let up = p.normalize();
        let mu = up.dot(sun);
        let h = p.length() - LUT_RADIUS;
        let beam = air.sunlight(p.length(), mu);
        let sky = air.level_irradiance(h, mu);
        let light = luma([0, 1, 2].map(|c| beam[c] * mu.max(0.0) + sky[c]));
        let ground = BOUND_REFLECTANCE * light / std::f64::consts::PI;
        let through = luma(ray.transmittance);
        Seen {
            drawn: ground * through + luma(law.over_ground(ray.inscattered, through, light)),
            free: ground * through + luma(ray.inscattered),
            through,
        }
    }

    /// Where the line from `height` at elevation `el` meets the ground.
    fn ground_distance(height: f64, el: f64) -> Option<f64> {
        let r0 = LUT_RADIUS + height;
        let s = el.sin();
        let disc = r0 * r0 * s * s - (r0 * r0 - LUT_RADIUS * LUT_RADIUS);
        let t = -r0 * s - disc.max(0.0).sqrt();
        (disc >= 0.0 && t > 0.0).then_some(t)
    }

    /// The largest step a depth step draws beyond the air's own: along
    /// lines under the horizon from `height`, a ground before (a ridge
    /// whose top the line grazes a tenth to nine tenths of the way) against
    /// the plain behind it, both of a tenth's reflectance, under a sun from
    /// 60° up to 4° under, towards it, across and away. The air alone makes
    /// a step there — the nearer ground is seen through less air; what the
    /// drawing adds to it is an edge the air does not make.
    fn largest_added_step(air: &LutAtmosphere, law: VeilLaw, height: f64) -> (f64, String) {
        let dip = (LUT_RADIUS / (LUT_RADIUS + height)).acos();
        let mut worst = (0.0, String::new());
        for sun_el in [60.0_f64, 5.0, 0.0, -4.0] {
            for sun_az in [0.0_f64, 90.0, 176.0] {
                let (a, e) = (sun_az.to_radians(), sun_el.to_radians());
                let sun = DVec3::new(e.cos() * a.cos(), e.cos() * a.sin(), e.sin());
                for under_deg in [0.01, 0.03, 0.1, 0.3, 1.0, 3.0, 10.0, 30.0] {
                    let el = -dip - f64::to_radians(under_deg);
                    let dir = DVec3::new(el.cos(), 0.0, el.sin());
                    let Some(far) = ground_distance(height, el) else {
                        continue;
                    };
                    let back = seen(air, law, height, dir, sun, far);
                    for share in [0.1, 0.3, 0.6, 0.9] {
                        let front = seen(air, law, height, dir, sun, far * share);
                        let added =
                            ((front.drawn / back.drawn).ln() - (front.free / back.free).ln()).abs();
                        if added > worst.0 {
                            worst = (
                                added,
                                format!(
                                    "sun {sun_el}° up {sun_az}° off, {under_deg}° under, front at \
                                     {share} (T {:.3}) before T {:.3}",
                                    front.through, back.through
                                ),
                            );
                        }
                    }
                }
            }
        }
        worst
    }

    /// Edges a law adds at depth steps: 2 m, 300 m, 3 km and 36 km up.
    fn added_steps(law: VeilLaw) -> Vec<(f64, f64, String)> {
        let air = LutAtmosphere::of(AtmosphereParams::default());
        [2.0, 300.0, 3_000.0, 36_000.0]
            .into_iter()
            .map(|h| {
                let (added, at) = largest_added_step(&air, law, h);
                println!("{h:>7} m: largest step added {added:.3} ({at})");
                (h, added, at)
            })
            .collect()
    }

    /// No edge at a depth step: under the default law, a ridge before a
    /// plain is drawn with the air's own step between them, to within a
    /// thirtieth of a stop (ln 1.02) from 2 m to 36 km up. Under the bound
    /// of six the step added reaches 1.0 to 1.5 (ln) let go linearly and
    /// 1.8 to 5.4 under the release #620 first had: no bound draws no edge
    /// the air does not make.
    #[test]
    fn no_edge_at_a_depth_step() {
        let failures: Vec<String> = added_steps(VeilLaw::DEFAULT)
            .into_iter()
            .filter(|(_, added, _)| *added > 0.02)
            .map(|(h, added, at)| format!("{h} m: {added:.3} at {at}"))
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// The horizon merges into the air from a height under any law of the
    /// family: the farthest ground a line a hundredth of a degree under the
    /// horizon meets is drawn within a tenth of the air's whole light.
    #[test]
    fn the_far_ground_goes_to_the_air() {
        let air = LutAtmosphere::of(AtmosphereParams::default());
        for law in [VeilLaw::DEFAULT, BOUNDED] {
            for height in [3_000.0, 10_000.0, 36_000.0] {
                let dip = (LUT_RADIUS / (LUT_RADIUS + height)).acos();
                for sun_el in [30.0_f64, 5.0, -2.0] {
                    let e = sun_el.to_radians();
                    let sun = DVec3::new(-e.cos(), 0.0, e.sin());
                    let el = -dip - 0.01_f64.to_radians();
                    let dir = DVec3::new(el.cos(), 0.0, el.sin());
                    let far = ground_distance(height, el).expect("under the horizon");
                    let s = seen(&air, law, height, dir, sun, far);
                    let off = (s.drawn / s.free).ln().abs();
                    assert!(off < 0.1, "{law:?} {height} m, sun {sun_el}°: {off:.3}");
                }
            }
        }
    }
}
