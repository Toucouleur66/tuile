// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A compiled scene, read as the engine's atmosphere takes its values today.
//!
//! [`air_at`] gives, for one instant, the engine's own types: the medium as
//! [`AtmosphereParams`] (what `tuile_atmosphere`'s tables and shaders are
//! built from) and the look as [`LookTuning`] (the overrides a host hands
//! the engine's look). What the engine on this commit cannot take is never
//! dropped in silence: it is listed in [`EngineAir::not_taken`], with the
//! node and the reason, and a host refuses the scene by capability or plays
//! it knowing what is missing.
//!
//! The sky is not mapped here: the engine places the Sun and the Moon from
//! the date inside its renderers, and has no input for a Sun set by hand, a
//! body of the author's or a backdrop. The crate's README says what that
//! mapping takes.

use tuile_atmosphere::{AtmosphereParams, LookTuning};

use crate::compile::{
    AerosolAmount, Composition, ResolvedAtmosphere, ResolvedExposure, ResolvedMedium, ResolvedScene,
};
use crate::look::GroundLight;
use crate::path::Path;
use crate::sky::Switch;

/// A node of the scene the engine on this commit does not take, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct NotTaken {
    pub path: Path,
    pub why: &'static str,
}

/// The engine's atmosphere and look for one instant of a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineAir {
    /// The medium; `None` when there is no air the engine draws: the
    /// atmosphere is off, or brought by the author.
    pub params: Option<AtmosphereParams>,
    /// The look's overrides. Unset values are the engine's own.
    pub look: LookTuning,
    /// The look's white balance, under the camera's own
    /// (`SkyLook::white_balance`).
    pub white_balance: [f32; 3],
    /// What the scene says that the engine does not take.
    pub not_taken: Vec<NotTaken>,
}

/// The engine's atmosphere and look at `scene_s` seconds of scene time
/// after `time.at` (the air's clock) and `shown_s` seconds of picture (the
/// look's clock).
pub fn air_at(scene: &ResolvedScene, scene_s: f64, shown_s: f64) -> EngineAir {
    let mut not_taken = Vec::new();
    let mut note = |path: Path, why: &'static str| not_taken.push(NotTaken { path, why });
    let root = Path::root();
    let at = root.key("atmosphere");

    let params = match &scene.atmosphere {
        ResolvedAtmosphere::Off => None,
        ResolvedAtmosphere::Air(air) => {
            let params = match &air.composition {
                Composition::Shipped(medium) => {
                    let mut params = params_at(medium, scene_s);
                    params.thickness = air.thickness_m.at(scene_s);
                    params.ground_albedo = air.ground_albedo.at(scene_s);
                    // Thickness and albedo do not enter the aerosols'
                    // amount: set after it, nothing is recomputed.
                    if medium.refractivity.is_some() || medium.refraction_scale_height_m.is_some() {
                        note(
                            at.key("physical").key("medium").key("refraction"),
                            "the engine on this commit has no refraction to set",
                        );
                    }
                    Some(params)
                }
                Composition::BroughtMedium(_) => {
                    note(at.key("medium"), "the engine does not run a brought medium");
                    None
                }
                Composition::BroughtAir(_) => {
                    note(at.key("air"), "the engine does not run a brought air");
                    None
                }
            };
            if air.refraction == Switch::On {
                note(
                    at.key("refraction"),
                    "the engine on this commit does not refract",
                );
            }
            if air.aerial_perspective == Switch::Off {
                note(
                    at.key("aerial_perspective"),
                    "the engine's atmosphere parameters have no switch for it",
                );
            }
            if air.haze.is_some() {
                note(at.key("haze"), "the engine has no layer of haze with a top");
            }
            if air.towns.is_some() {
                note(
                    at.key("towns"),
                    "the engine's night lights take no glow from a scene",
                );
            }
            params
        }
    };

    let look = &scene.look;
    if look.ground == GroundLight::Flat {
        note(
            root.key("look").key("ground"),
            "the engine's atmosphere has no flat ground",
        );
    }
    let tuning = LookTuning {
        exposure_ev: match &look.exposure {
            ResolvedExposure::Auto => None,
            ResolvedExposure::Stops(stops) => Some(stops.at(shown_s) as f32),
        },
        contrast: Some(look.contrast.at(shown_s) as f32),
        saturation: Some(look.saturation.at(shown_s) as f32),
        ..LookTuning::default()
    };
    EngineAir {
        params,
        look: tuning,
        white_balance: look.white_balance.map(|g| g as f32),
        not_taken,
    }
}

/// The shipped medium at one instant, in the engine's order: the profile
/// first, then the aerosols' amount, which is spread over their scale height
/// and split by their albedo (`AtmosphereParams::with_mie_extinction`).
fn params_at(medium: &ResolvedMedium, t: f64) -> AtmosphereParams {
    let mut p = AtmosphereParams::earth();
    p.rayleigh_scattering = medium.rayleigh_scattering_per_m.at(t);
    p.rayleigh_scale_height = medium.rayleigh_scale_height_m.at(t);
    p.mie_scale_height = medium.aerosol_scale_height_m.at(t);
    p.mie_albedo = medium.aerosol_single_scattering_albedo.at(t);
    p.mie_anisotropy = medium.aerosol_anisotropy.at(t);
    p.ozone_absorption = medium.ozone_absorption_per_m.at(t);
    p.ozone_centre = medium.ozone_centre_m.at(t);
    p.ozone_half_width = medium.ozone_half_width_m.at(t);
    match &medium.aerosol_amount {
        AerosolAmount::Turbidity(turbidity) => p.with_turbidity(turbidity.at(t)),
        AerosolAmount::Aod550(depth) => p.with_aerosol_depth(depth.at(t)),
    }
}
