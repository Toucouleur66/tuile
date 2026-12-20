// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A document compiled: every default filled, every choice made, ready for
//! an engine to read.
//!
//! Every default is the engine's current value, read from the engine where
//! it is a public constant (`tuile_atmosphere::params`, `SkyLook::default`)
//! and otherwise written once here with a test that ties it to the engine
//! (the presets' turbidities, the look's contrast and saturation). Where
//! the engine has no value — the haze, the towns' glow, the refraction's
//! numbers on this commit — the compiled value says so ([`None`]) rather
//! than inventing one.
//!
//! Order of overrides, last wins (the calibration's §6.4): the defaults,
//! then the preset (`use`), then `physical`, then the plain numbers
//! (`clarity`).

use tuile_atmosphere::params;
use tuile_atmosphere::SkyLook;

use crate::atmosphere::{Air, Atmosphere, Haze, Preset, Towns};
use crate::brought::Brought;
use crate::decode::{refuse, Result};
use crate::document::{At, Document};
use crate::error::ErrorKind;
use crate::expr::{self, Expr};
use crate::look::{Exposure, GroundLight, WhiteBalance};
use crate::path::Path;
use crate::sky::{Body, Direction, Ephemeris, Sun, Switch};

/// The turbidity of `AtmosphereParams::clear` (`tuile-atmosphere`,
/// `params.rs`): after rain. The engine has no constant for it; a test holds
/// the two equal.
pub const CLEAR_PRESET_TURBIDITY: f64 = 1.3;
/// The turbidity of `AtmosphereParams::hazy` (`params.rs`): a hazy summer's
/// day. A test holds it equal to the engine's.
pub const HAZY_PRESET_TURBIDITY: f64 = 4.0;
/// The look's contrast and saturation by default: the engine's tuning
/// defaults (`tuning.rs`, `LOOK_CONTRAST` and `LOOK_SATURATION`, "1.0").
pub const DEFAULT_CONTRAST: f64 = 1.0;
pub const DEFAULT_SATURATION: f64 = 1.0;

/// A compiled scene.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedScene {
    /// The scene's date at the first picture.
    pub at: At,
    pub sky: ResolvedSky,
    pub atmosphere: ResolvedAtmosphere,
    pub look: ResolvedLook,
}

/// The Sun as compiled.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedSun {
    Real,
    Off,
    Fixed(Direction),
}

/// The sky, every choice made.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSky {
    pub sun: ResolvedSun,
    pub moon: Ephemeris,
    pub stars: Switch,
    pub bodies: Vec<Body>,
    pub backdrop: Option<Brought>,
}

/// The aerosols' amount, as the document or its preset states it: the two
/// units of the engine (`AtmosphereParams::with_turbidity`,
/// `with_aerosol_depth`).
#[derive(Debug, Clone, PartialEq)]
pub enum AerosolAmount {
    Turbidity(Expr<f64>),
    Aod550(Expr<f64>),
}

/// The shipped medium, every number filled: `[medium.*]` of the calibrated
/// defaults' schema.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedMedium {
    pub rayleigh_scattering_per_m: Expr<[f64; 3]>,
    pub rayleigh_scale_height_m: Expr<f64>,
    pub aerosol_amount: AerosolAmount,
    pub aerosol_scale_height_m: Expr<f64>,
    pub aerosol_single_scattering_albedo: Expr<f64>,
    pub aerosol_anisotropy: Expr<f64>,
    pub ozone_absorption_per_m: Expr<[f64; 3]>,
    pub ozone_centre_m: Expr<f64>,
    pub ozone_half_width_m: Expr<f64>,
    /// `[medium.refraction]` as written; the engine on this commit has no
    /// refraction, so no default.
    pub refractivity: Option<Expr<f64>>,
    pub refraction_scale_height_m: Option<Expr<f64>>,
}

/// What the air is made of.
#[derive(Debug, Clone, PartialEq)]
pub enum Composition {
    /// The engine's model, with these numbers.
    Shipped(Box<ResolvedMedium>),
    /// The author's composition (`atmosphere.medium`).
    BroughtMedium(Brought),
    /// The author's whole air (`atmosphere.air`).
    BroughtAir(Brought),
}

/// An air, every choice made.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedAir {
    /// The preset the numbers started from, if one was named.
    pub preset: Option<Preset>,
    pub composition: Composition,
    /// `[planet]`.
    pub thickness_m: Expr<f64>,
    pub ground_albedo: Expr<f64>,
    /// `off` by default: the engine on this commit does not refract
    /// (`tuile-atmosphere`, `sun.rs`: "Not modelled: refraction").
    pub refraction: Switch,
    /// `on` by default: the engine fades and tints distant ground
    /// (`aerial.rs`).
    pub aerial_perspective: Switch,
    /// As written; the engine has no layer of haze with a top.
    pub haze: Option<Haze>,
    /// As written; `None` is the engine's own night lights.
    pub towns: Option<Towns>,
}

/// The atmosphere, compiled.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedAtmosphere {
    Off,
    Air(Box<ResolvedAir>),
}

/// The exposure, compiled.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedExposure {
    /// The engine's own.
    Auto,
    /// Stops of the look's, on the shown clock.
    Stops(Expr<f64>),
}

/// The look, every default filled. Its expressions read the shown clock.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLook {
    pub exposure: ResolvedExposure,
    pub contrast: Expr<f64>,
    pub saturation: Expr<f64>,
    /// Linear gains; daylight is the engine's default
    /// (`SkyLook::default().white_balance`).
    pub white_balance: [f64; 3],
    pub ground: GroundLight,
}

/// Compile a document. The document is taken as valid: one read by
/// [`crate::from_json`], [`crate::from_yaml`] or [`Document::from_value`],
/// or built in code and passed through [`Document::validate`].
pub fn compile(document: &Document) -> ResolvedScene {
    let at = document
        .time
        .as_ref()
        .and_then(|t| t.at.clone())
        .unwrap_or(At::Now);
    ResolvedScene {
        at,
        sky: resolve_sky(document),
        atmosphere: match &document.atmosphere {
            Some(Atmosphere::Off(_)) => ResolvedAtmosphere::Off,
            Some(Atmosphere::Air(air)) => ResolvedAtmosphere::Air(Box::new(resolve_air(air))),
            None => ResolvedAtmosphere::Air(Box::new(resolve_air(&Air::default()))),
        },
        look: resolve_look(document),
    }
}

fn resolve_sky(document: &Document) -> ResolvedSky {
    let sky = document.sky.clone().unwrap_or_default();
    let sun = match &sky.sun {
        None | Some(Sun::Ephemeris(Ephemeris::Real)) => ResolvedSun::Real,
        Some(Sun::Ephemeris(Ephemeris::Off)) => ResolvedSun::Off,
        Some(Sun::Fixed(direction)) => ResolvedSun::Fixed(direction.clone()),
    };
    // A document that sets the Sun by hand keeps a Moon only if it sets
    // that too (section 7).
    let moon = sky.moon.unwrap_or(match sun {
        ResolvedSun::Real => Ephemeris::Real,
        ResolvedSun::Off | ResolvedSun::Fixed(_) => Ephemeris::Off,
    });
    // A backdrop replaces the stars.
    let stars = sky.stars.unwrap_or(if sky.backdrop.is_some() {
        Switch::Off
    } else {
        Switch::On
    });
    ResolvedSky {
        sun,
        moon,
        stars,
        bodies: sky.bodies,
        backdrop: sky.backdrop,
    }
}

fn or<V: expr::ExprValue>(written: Option<&Expr<V>>, default: Expr<V>) -> Expr<V> {
    written.cloned().unwrap_or(default)
}

/// The turbidity for a clarity: 1 is the clear preset's, 0 the hazy one's,
/// linear between — so keys of clarity are keys of turbidity, exactly.
fn turbidity_of_clarity(clarity: f64) -> f64 {
    clarity * CLEAR_PRESET_TURBIDITY + (1.0 - clarity) * HAZY_PRESET_TURBIDITY
}

fn resolve_medium(air: &Air) -> ResolvedMedium {
    let medium = air.physical.as_ref().and_then(|p| p.medium.as_ref());
    let rayleigh = medium.and_then(|m| m.rayleigh.as_ref());
    let aerosol = medium.and_then(|m| m.aerosol.as_ref());
    let ozone = medium.and_then(|m| m.ozone.as_ref());
    let refraction = medium.and_then(|m| m.refraction.as_ref());

    let preset_turbidity = match air.preset {
        None => params::CLEAR_TURBIDITY,
        Some(Preset::Clear) => CLEAR_PRESET_TURBIDITY,
        Some(Preset::Hazy) => HAZY_PRESET_TURBIDITY,
    };
    let mut aerosol_amount = AerosolAmount::Turbidity(Expr::constant(preset_turbidity));
    if let Some(t) = aerosol.and_then(|a| a.turbidity.as_ref()) {
        aerosol_amount = AerosolAmount::Turbidity(t.clone());
    }
    if let Some(d) = aerosol.and_then(|a| a.aod_550.as_ref()) {
        aerosol_amount = AerosolAmount::Aod550(d.clone());
    }
    if let Some(clarity) = &air.clarity {
        aerosol_amount = AerosolAmount::Turbidity(clarity.map_numbers(&turbidity_of_clarity));
    }

    ResolvedMedium {
        rayleigh_scattering_per_m: or(
            rayleigh.and_then(|r| r.scattering_per_m.as_ref()),
            Expr::constant(params::RAYLEIGH_SCATTERING),
        ),
        rayleigh_scale_height_m: or(
            rayleigh.and_then(|r| r.scale_height_m.as_ref()),
            Expr::constant(params::RAYLEIGH_SCALE_HEIGHT),
        ),
        aerosol_amount,
        aerosol_scale_height_m: or(
            aerosol.and_then(|a| a.scale_height_m.as_ref()),
            Expr::constant(params::MIE_SCALE_HEIGHT),
        ),
        aerosol_single_scattering_albedo: or(
            aerosol.and_then(|a| a.single_scattering_albedo.as_ref()),
            Expr::constant(params::MIE_SINGLE_SCATTERING_ALBEDO),
        ),
        aerosol_anisotropy: or(
            aerosol.and_then(|a| a.anisotropy.as_ref()),
            Expr::constant(params::MIE_ANISOTROPY),
        ),
        ozone_absorption_per_m: or(
            ozone.and_then(|o| o.absorption_per_m.as_ref()),
            Expr::constant(params::OZONE_ABSORPTION),
        ),
        ozone_centre_m: or(
            ozone.and_then(|o| o.centre_m.as_ref()),
            Expr::constant(params::OZONE_CENTRE),
        ),
        ozone_half_width_m: or(
            ozone.and_then(|o| o.half_width_m.as_ref()),
            Expr::constant(params::OZONE_HALF_WIDTH),
        ),
        refractivity: refraction.and_then(|r| r.refractivity.clone()),
        refraction_scale_height_m: refraction.and_then(|r| r.scale_height_m.clone()),
    }
}

/// Compile an air.
pub(crate) fn resolve_air(air: &Air) -> ResolvedAir {
    let planet = air.physical.as_ref().and_then(|p| p.planet.as_ref());
    let composition = match (&air.air, &air.medium) {
        (Some(whole), _) => Composition::BroughtAir(whole.clone()),
        (None, Some(medium)) => Composition::BroughtMedium(medium.clone()),
        (None, None) => Composition::Shipped(Box::new(resolve_medium(air))),
    };
    ResolvedAir {
        preset: air.preset,
        composition,
        thickness_m: or(
            planet.and_then(|p| p.thickness_m.as_ref()),
            Expr::constant(params::ATMOSPHERE_THICKNESS),
        ),
        ground_albedo: or(
            planet.and_then(|p| p.ground_albedo.as_ref()),
            Expr::constant(params::GROUND_ALBEDO),
        ),
        refraction: air.refraction.unwrap_or(Switch::Off),
        aerial_perspective: air.aerial_perspective.unwrap_or(Switch::On),
        haze: air.haze.clone(),
        towns: air.towns.clone(),
    }
}

/// The checks that need the defaults filled: the aerosols lie under the
/// molecules at every instant (the engine's tuning refuses otherwise,
/// `tuning.rs`).
pub(crate) fn check_air(air: &Air, path: &Path) -> Result<()> {
    let resolved = resolve_air(air);
    let Composition::Shipped(medium) = &resolved.composition else {
        return Ok(());
    };
    match expr::first_not_below(
        &medium.aerosol_scale_height_m,
        &medium.rayleigh_scale_height_m,
    ) {
        None => Ok(()),
        Some((at_s, aerosol_m, rayleigh_m)) => {
            // Name the aerosols' height when the document wrote it, else the
            // molecules'.
            let physical = path.key("physical").key("medium");
            let wrote_aerosol = air
                .physical
                .as_ref()
                .and_then(|p| p.medium.as_ref())
                .and_then(|m| m.aerosol.as_ref())
                .is_some_and(|a| a.scale_height_m.is_some());
            let at = if wrote_aerosol {
                physical.key("aerosol").key("scale_height_m")
            } else {
                physical.key("rayleigh").key("scale_height_m")
            };
            refuse(
                &at,
                ErrorKind::AerosolAboveMolecules {
                    aerosol_m,
                    rayleigh_m,
                    at_s,
                },
            )
        }
    }
}

fn resolve_look(document: &Document) -> ResolvedLook {
    let look = document.look.clone().unwrap_or_default();
    let daylight = SkyLook::default().white_balance.map(f64::from);
    ResolvedLook {
        exposure: match look.exposure_ev {
            None | Some(Exposure::Auto(_)) => ResolvedExposure::Auto,
            Some(Exposure::Stops(stops)) => ResolvedExposure::Stops(stops),
        },
        contrast: look
            .contrast
            .unwrap_or_else(|| Expr::constant(DEFAULT_CONTRAST)),
        saturation: look
            .saturation
            .unwrap_or_else(|| Expr::constant(DEFAULT_SATURATION)),
        white_balance: match look.white_balance {
            None | Some(WhiteBalance::Daylight(_)) => daylight,
            Some(WhiteBalance::Gains(gains)) => gains,
        },
        ground: look.ground.unwrap_or(GroundLight::Lit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_atmosphere::tuning;
    use tuile_atmosphere::AtmosphereParams;

    #[test]
    fn the_presets_are_the_engines() {
        // Bit for bit: what the engine's constructors make is what the
        // preset's turbidity makes from the defaults.
        assert_eq!(
            AtmosphereParams::default().with_turbidity(CLEAR_PRESET_TURBIDITY),
            AtmosphereParams::clear()
        );
        assert_eq!(
            AtmosphereParams::default().with_turbidity(HAZY_PRESET_TURBIDITY),
            AtmosphereParams::hazy()
        );
    }

    #[test]
    fn the_looks_defaults_are_the_engines_tuning_defaults() {
        assert_eq!(
            tuning::LOOK_CONTRAST.default.parse::<f64>(),
            Ok(DEFAULT_CONTRAST)
        );
        assert_eq!(
            tuning::LOOK_SATURATION.default.parse::<f64>(),
            Ok(DEFAULT_SATURATION)
        );
    }

    #[test]
    fn clarity_runs_from_the_hazy_preset_to_the_clear_one() {
        assert_eq!(turbidity_of_clarity(1.0), CLEAR_PRESET_TURBIDITY);
        assert_eq!(turbidity_of_clarity(0.0), HAZY_PRESET_TURBIDITY);
    }
}
