// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The sun's disc as the sky draws it, on the CPU: `disc_seen` in
//! `seen.wgsl` for an emitter, in f64, held to the shader by
//! `tests/disc_seen.rs`. A reflector's branch of the shader — the Moon's
//! phase, its surface's albedo and relief read from its table — is not
//! twinned here.
//!
//! What a line of sight sends the eye of the disc is its law at the point
//! of the disc the line meets — the limb darkened, the law divided by its
//! mean so that the disc carries its light — over the disc's solid angle,
//! and the share of the pixel it covers; a disc a few pixels across is
//! drawn as a star is, an image as spread as its light and the pixel's,
//! carrying the same light. In units of the sun's irradiance outside the
//! air, as everything of [`crate::LutAtmosphere`]: the air before the disc
//! is not taken here, a caller multiplies by the transmittance along the
//! line, as the shader does. What this gives is what an instrument holds
//! the sky's aureole against: at the disc's centre the sun is some fifteen
//! thousand times its irradiance per steradian.

use glam::DVec3;

use crate::hillaire::SUN_ANGULAR_RADIUS;

/// The sun's linear limb darkening, `1 − u (1 − μ)`: grey, `u = 0.6`.
pub const SUN_LIMB_DARKENING: f64 = 0.6;

/// How far, in its own standard deviations, the image of a disc too small
/// for its law to be drawn point by point reaches: a Gaussian cut there and
/// lowered to nought at the cut — `SOFT_CUT` in `seen.wgsl`, which says why
/// two and a half.
pub const SOFT_CUT: f64 = 2.5;

/// The solid angle of a disc of angular radius `rho`, radians: `2π (1 −
/// cos ρ)`, written as `4π sin²(ρ/2)` — the same in f64, and a disc a
/// quarter of a degree across keeps its digits.
pub fn disc_solid_angle(rho: f64) -> f64 {
    let s = (0.5 * rho).sin();
    4.0 * std::f64::consts::PI * s * s
}

/// The mean over its disc of the linear limb darkening `1 − u (1 − μ)`:
/// `1 − u/3`.
pub fn limb_darkening_mean(u: f64) -> f64 {
    1.0 - u / 3.0
}

/// Where the light of a disc darkened as `1 − u (1 − μ)` is spread, along
/// any axis, in units of its radius squared: `∫x²I dA / ∫I dA` — what
/// `body_of` in `seen.wgsl` works out for the sun.
pub fn limb_darkening_variance(u: f64) -> f64 {
    ((1.0 - u) / 4.0 + 2.0 * u / 15.0) / limb_darkening_mean(u)
}

/// A disc that sends its own light, darkened towards its limb: the sun, as
/// the shader's `Body` holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Emitter {
    /// Towards its centre, unit.
    pub towards: DVec3,
    /// Its drawn angular radius (its own times the look's scale), radians.
    pub rho: f64,
    /// Its own angular radius, radians.
    pub true_rho: f64,
    /// The solid angle of its own disc, steradians.
    pub solid: f64,
    /// Its light outside the air, against the sun's.
    pub weight: f64,
    /// Its linear limb darkening's coefficient.
    pub limb: f64,
    /// An axis across the sky, unit and square to `towards`, along which
    /// its light's centre and spread are read.
    pub axis: DVec3,
    /// Its light's centre along `axis`, in units of `rho`.
    pub centre: f64,
    /// Its light's variance along `axis` and across it, in units of `rho`
    /// squared.
    pub variance: [f64; 2],
}

impl Emitter {
    /// The sun along `towards`, drawn `scale` times its size
    /// (`SkyLook::sun_scale`): what `AtmosphereUniform::new` hands the
    /// shader and `body_of(0u)` makes of it.
    pub fn sun(towards: DVec3, scale: f64) -> Self {
        let v = limb_darkening_variance(SUN_LIMB_DARKENING);
        Self {
            towards,
            rho: SUN_ANGULAR_RADIUS * scale.max(0.0),
            true_rho: SUN_ANGULAR_RADIUS,
            solid: disc_solid_angle(SUN_ANGULAR_RADIUS),
            weight: 1.0,
            limb: SUN_LIMB_DARKENING,
            axis: across_of(towards),
            centre: 0.0,
            variance: [v, v],
        }
    }
}

/// A unit vector square to the unit `t`: `across_of` in `seen.wgsl`.
fn across_of(t: DVec3) -> DVec3 {
    let other = if t.z.abs() > 0.9 { DVec3::X } else { DVec3::Z };
    t.cross(other).normalize()
}

/// A disc along a line of sight: the radiance it sends the eye, before the
/// air, and how much of the pixel it covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiscSeen {
    pub radiance: f64,
    pub cover: f64,
}

/// An emitter's law at a point of its disc and its sum over the disc:
/// `disc_law` in `seen.wgsl` for an emitter.
struct DiscLaw {
    /// The limb darkening at the point, over its mean.
    law: f64,
    /// The law's sum over the disc, per unit of its light: 1.
    sum: f64,
}

/// `disc_law` for an emitter, at the point of its disc whose surface's
/// slope to the eye has the cosine `mu`.
fn emitter_law(body: &Emitter, mu: f64) -> DiscLaw {
    let u = body.limb;
    DiscLaw {
        law: (1.0 - u * (1.0 - mu)) / limb_darkening_mean(u),
        sum: 1.0,
    }
}

/// The share per steradian, at (`a`, `c`) radians from its centre, of the
/// light of an image whose variances along two square axes are `va` and
/// `vc`, cut at [`SOFT_CUT`] (it holds all of the light): `soft_image` in
/// `seen.wgsl`.
pub fn soft_image(a: f64, c: f64, va: f64, vc: f64) -> f64 {
    let m2 = a * a / va + c * c / vc;
    let cut = SOFT_CUT * SOFT_CUT;
    if m2 >= cut {
        return 0.0;
    }
    let edge = (-0.5 * cut).exp();
    let whole = 2.0 * std::f64::consts::PI * (va * vc).sqrt() * (1.0 - edge * (1.0 + 0.5 * cut));
    ((-0.5 * m2).exp() - edge) / whole
}

/// `disc_seen` for an emitter: the disc `body` along the unit `n`, drawn for
/// a pixel `pixel` radians wide — before the transmittance the shader
/// multiplies it by.
pub fn disc_seen(n: DVec3, pixel: f64, body: &Emitter) -> DiscSeen {
    let none = DiscSeen {
        radiance: 0.0,
        cover: 0.0,
    };
    if body.weight <= 0.0 || body.rho <= 0.0 {
        return none;
    }
    let c = n.dot(body.towards);
    if c <= 0.0 {
        return none;
    }
    let off = n - body.towards * c;
    let apart = off.length();
    let rho = body.rho;
    let sigma = 0.8 * pixel;
    let va = sigma * sigma + body.variance[0] * rho * rho;
    let vc = sigma * sigma + body.variance[1] * rho * rho;
    if apart > rho + pixel + SOFT_CUT * va.max(vc).sqrt() {
        return none;
    }
    // The point of the disc the pixel stands for; past the edge, the point
    // as far inside it.
    let x = (apart.min(2.0 * rho - apart) / rho).clamp(0.0, 1.0);
    let mu = (1.0 - x * x).max(0.0).sqrt();
    let law = emitter_law(body, mu);
    let cover = ((rho - apart) / pixel + 0.5).clamp(0.0, 1.0);
    let sharp =
        body.weight * law.law / body.solid * cover / (1.0 + pixel * pixel / (12.0 * rho * rho));
    // Its light as its image, about the centre of its light and as spread
    // as it.
    let scale = rho / body.true_rho;
    let flux = body.weight * law.sum * scale * scale;
    let across = body.towards.cross(body.axis);
    let along = off.dot(body.axis) - body.centre * rho;
    let soft = flux * soft_image(along, off.dot(across), va, vc);
    // The blend is on how far its light spreads against the pixel: twice
    // its widest deviation.
    let spread = 2.0 * body.variance[0].max(body.variance[1]).sqrt() * rho;
    let k = ((spread / pixel - 2.5) / 2.5).clamp(0.0, 1.0);
    DiscSeen {
        radiance: soft + (sharp - soft) * k,
        cover,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disc many pixels across carries its light: summed over a grid of
    /// pixels, its radiance is its irradiance, one.
    #[test]
    fn a_wide_disc_sends_its_light() {
        let sun = Emitter::sun(DVec3::Z, 1.0);
        for pixel in [SUN_ANGULAR_RADIUS / 20.0, SUN_ANGULAR_RADIUS / 2.0] {
            let n = (4.0 * SUN_ANGULAR_RADIUS / pixel) as i32;
            let mut sum = 0.0;
            for j in -n..=n {
                for i in -n..=n {
                    let d = DVec3::new(i as f64 * pixel, j as f64 * pixel, 1.0).normalize();
                    sum += disc_seen(d, pixel, &sun).radiance * pixel * pixel;
                }
            }
            assert!((sum - 1.0).abs() < 0.03, "pixel {pixel}: {sum}");
        }
    }

    /// A disc no wider than a pixel is drawn as its image: summed over a
    /// grid of pixels it carries its light, and past [`SOFT_CUT`] of its
    /// image's deviations it sends nothing, however near the disc's edge.
    #[test]
    fn a_small_discs_image_carries_its_light_and_stops_at_its_cut() {
        let sun = Emitter::sun(DVec3::Z, 1.0);
        let pixel = 2.0 * SUN_ANGULAR_RADIUS;
        let mut sum = 0.0;
        for j in -2..=2 {
            for i in -2..=2 {
                let d = DVec3::new(i as f64 * pixel, j as f64 * pixel, 1.0).normalize();
                sum += disc_seen(d, pixel, &sun).radiance * pixel * pixel;
            }
        }
        assert!((sum - 1.0).abs() < 0.01, "{sum}");
        // A pixel a quarter of the radius: the image reaches 2.5 × √0.265
        // radii, some 1.29, and the ramp ends at 1.125.
        let pixel = SUN_ANGULAR_RADIUS / 4.0;
        let d = DVec3::new((1.5 * SUN_ANGULAR_RADIUS).tan(), 0.0, 1.0).normalize();
        assert_eq!(disc_seen(d, pixel, &sun).radiance, 0.0);
    }

    /// At its centre, the disc is its light over its solid angle, raised by
    /// the limb darkening's mean: some eighteen thousand times the sun's
    /// irradiance per steradian.
    #[test]
    fn the_centre_is_the_light_over_the_solid_angle() {
        let sun = Emitter::sun(DVec3::Z, 1.0);
        let centre = disc_seen(DVec3::Z, SUN_ANGULAR_RADIUS / 50.0, &sun).radiance;
        let expected =
            1.0 / disc_solid_angle(SUN_ANGULAR_RADIUS) / (1.0 - SUN_LIMB_DARKENING / 3.0);
        assert!(
            (centre / expected - 1.0).abs() < 1e-3,
            "{centre} {expected}"
        );
        assert!(centre > 1.5e4, "{centre}");
    }
}
