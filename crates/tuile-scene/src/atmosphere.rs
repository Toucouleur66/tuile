// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `atmosphere`: the air, at the three depths of section 5b.
//!
//! 1. **Plain numbers** an author tunes: `clarity`, `haze`, `refraction`,
//!    `aerial_perspective`, `towns`, and a shipped preset by name (`use`).
//! 2. **The model's own numbers**, `physical`: the keys of the calibrated
//!    defaults' schema (`tuile-air-defaults/1`, sections `[medium.*]` and
//!    `[planet]`), with the same names and units, each an expression of
//!    scene time.
//! 3. **The author's own air**, brought as a module: its composition
//!    (`medium`) or the whole of it (`air`). Declared only.
//!
//! ```yaml
//! atmosphere:
//!   use: clear
//!   clarity: 0.8
//!   refraction: on
//!   physical:
//!     schema: tuile-air-defaults/1
//!     medium: { aerosol: { scale_height_m: 1500 } }
//! ```
//!
//! `atmosphere: off` is a globe in space light: no sky colour, no fading.

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;
use tuile_atmosphere::tuning::{self, Knob};

use crate::brought::{Brought, Interface};
use crate::decode::{self, refuse, Result};
use crate::error::ErrorKind;
use crate::expr::Expr;
use crate::path::Path;
use crate::sky::Switch;

/// The schema of the calibrated defaults this model reads, as the
/// calibration file names it.
pub const AIR_SCHEMA: &str = "tuile-air-defaults/1";

/// The word `off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Off {
    Off,
}

/// `atmosphere`: `off`, or an air.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Atmosphere {
    /// No air: a globe in space light.
    Off(Off),
    Air(Box<Air>),
}

/// A shipped atmosphere, by name: a partial overlay of the defaults, as
/// the calibration file's `[[preset]]` entries are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    /// After rain, all but free of aerosols: the engine's
    /// `AtmosphereParams::clear`.
    Clear,
    /// A hazy summer's day: the engine's `AtmosphereParams::hazy`.
    Hazy,
}

impl Preset {
    /// Every shipped preset's name.
    pub const NAMES: &'static [&'static str] = &["clear", "hazy"];
    const WORDS: &'static [(&'static str, Preset)] =
        &[("clear", Preset::Clear), ("hazy", Preset::Hazy)];
}

/// A layer of haze and where it ends.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Haze {
    /// How thick, at least zero. The design gives it no unit yet.
    pub density: Expr<f64>,
    /// The height its top stands at, in metres.
    pub top_m: Expr<f64>,
}

/// The lights of towns at night.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Towns {
    /// How bright, at least zero.
    pub glow: Expr<f64>,
}

/// The air's molecules: `[medium.rayleigh]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rayleigh {
    /// Scattering at sea level, per metre, red, green, blue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scattering_per_m: Option<Expr<[f64; 3]>>,
    /// The height over which they thin by a factor of e, in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_height_m: Option<Expr<f64>>,
}

/// The aerosols: `[medium.aerosol]`. Their amount is a turbidity or an
/// aerosol optical depth at 550 nm, not both.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Aerosol {
    /// The air's optical depth in the green over its molecules' alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turbidity: Option<Expr<f64>>,
    /// The aerosols' optical depth straight up from sea level at 550 nm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aod_550: Option<Expr<f64>>,
    /// The height over which they thin by a factor of e, in metres; under
    /// the molecules'.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_height_m: Option<Expr<f64>>,
    /// The share of the light they take that they scatter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub single_scattering_albedo: Option<Expr<f64>>,
    /// How far forward they scatter (Cornette-Shanks g).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anisotropy: Option<Expr<f64>>,
}

/// Ozone: `[medium.ozone]`, a tent of absorption.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ozone {
    /// Absorption at its densest, per metre, red, green, blue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absorption_per_m: Option<Expr<[f64; 3]>>,
    /// The height it is densest at, in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub centre_m: Option<Expr<f64>>,
    /// How far either side of its centre it reaches, in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub half_width_m: Option<Expr<f64>>,
}

/// The bending of light by the air: `[medium.refraction]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Refraction {
    /// The air's refractivity at sea level, n − 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refractivity: Option<Expr<f64>>,
    /// The height over which it thins by a factor of e, in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_height_m: Option<Expr<f64>>,
}

/// `[medium.*]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Medium {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rayleigh: Option<Rayleigh>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aerosol: Option<Aerosol>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ozone: Option<Ozone>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refraction: Option<Refraction>,
}

/// `[planet]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Planet {
    /// Where the air is taken to end, over the ground, in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thickness_m: Option<Expr<f64>>,
    /// The ground's mean albedo in the model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground_albedo: Option<Expr<f64>>,
}

/// `atmosphere.physical`: overrides of the calibrated defaults, key by key,
/// in their own schema.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Physical {
    /// The schema the keys were written against: `tuile-air-defaults/1`.
    pub schema: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub medium: Option<Medium>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planet: Option<Planet>,
}

/// An air.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Air {
    /// A shipped atmosphere the rest overrides.
    #[serde(rename = "use", skip_serializing_if = "Option::is_none")]
    pub preset: Option<Preset>,
    /// 1: after rain; 0: a hazy summer afternoon. The aerosols' amount, in
    /// words an author tunes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clarity: Option<Expr<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub haze: Option<Haze>,
    /// Whether the air lifts what is near the horizon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refraction: Option<Switch>,
    /// Whether distance fades and tints the ground.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aerial_perspective: Option<Switch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub towns: Option<Towns>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physical: Option<Physical>,
    /// The author's own composition of the air, given by a module
    /// implementing `medium`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub medium: Option<Brought>,
    /// The author's own air, whole, given by a module implementing `air`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air: Option<Brought>,
}

const AIR_FIELDS: &[&str] = &[
    "use",
    "clarity",
    "haze",
    "refraction",
    "aerial_perspective",
    "towns",
    "physical",
    "medium",
    "air",
];
/// What the design names in the air that is not built (section 7: "a
/// document that names one today is refused by capability, not misread").
const AIR_LATER: &[(&str, &str)] = &[
    ("clouds", "`clouds`"),
    ("rain", "`rain`"),
    ("fog", "`fog`"),
    (
        "with",
        "`with`, the arguments of an atmosphere named in `define`,",
    ),
    ("preset", "`preset` (this model names a preset with `use`)"),
];
const HAZE_FIELDS: &[&str] = &["density", "top_m"];
const TOWNS_FIELDS: &[&str] = &["glow"];
const PHYSICAL_FIELDS: &[&str] = &["schema", "medium", "planet"];
const MEDIUM_FIELDS: &[&str] = &["rayleigh", "aerosol", "ozone", "refraction"];
const RAYLEIGH_FIELDS: &[&str] = &["scattering_per_m", "scale_height_m"];
const AEROSOL_FIELDS: &[&str] = &[
    "turbidity",
    "aod_550",
    "scale_height_m",
    "single_scattering_albedo",
    "anisotropy",
];
const OZONE_FIELDS: &[&str] = &["absorption_per_m", "centre_m", "half_width_m"];
const REFRACTION_FIELDS: &[&str] = &["refractivity", "scale_height_m"];
const PLANET_FIELDS: &[&str] = &["thickness_m", "ground_albedo"];

/// The bound of a number with no range in the engine's tuning: what makes
/// it a physical quantity at all.
const POSITIVE: &str = "a length, more than zero";
const NOT_NEGATIVE: &str = "never negative";

/// An expression of scene time, each of its numbers in the range the
/// engine's tuning refuses values outside of (`tuile_atmosphere::tuning`).
fn tuned<V: crate::expr::ExprValue>(knob: Knob) -> impl Fn(&Value, &Path) -> Result<Expr<V>> {
    move |value, path| {
        let expr = Expr::<V>::decode(value, path)?;
        expr.within(path, knob.range.0, knob.range.1, knob.name)?;
        Ok(expr)
    }
}

/// An expression of scene time, each of its numbers in `[min, max]`.
fn bounded(min: f64, max: f64, bound: &'static str) -> impl Fn(&Value, &Path) -> Result<Expr<f64>> {
    move |value, path| {
        let expr = Expr::<f64>::decode(value, path)?;
        expr.within(path, min, max, bound)?;
        Ok(expr)
    }
}

impl Atmosphere {
    pub(crate) fn decode(value: &Value, path: &Path) -> Result<Self> {
        match value {
            Value::Object(_) => Air::decode(value, path).map(|air| Atmosphere::Air(Box::new(air))),
            _ => decode::word(value, path, &[("off", Off::Off)], &["off", "a map"])
                .map(Atmosphere::Off),
        }
    }
}

impl Air {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        let entries = decode::map(value, path, AIR_FIELDS, AIR_LATER)?;
        let preset = decode::field(entries, path, "use", |v, p| {
            let name = decode::string(v, p)?;
            match Preset::WORDS.iter().find(|(w, _)| *w == name) {
                Some((_, preset)) => Ok(*preset),
                // A dotted name or any other: an atmosphere from `define` or
                // an import, which this version does not read.
                None if is_name(name) => {
                    refuse(
                        p,
                        ErrorKind::NotInThisVersion {
                            what: format!(
                                "`{name}`, an atmosphere named in `define` or an import (the shipped ones are {}),",
                                Preset::NAMES.join(", ")
                            ),
                        },
                    )
                }
                None => refuse(
                    p,
                    ErrorKind::UnknownPreset {
                        name: name.to_owned(),
                        known: Preset::NAMES,
                    },
                ),
            }
        })?;
        let clarity = decode::field(
            entries,
            path,
            "clarity",
            bounded(0.0, 1.0, "clarity, from a hazy afternoon to after rain"),
        )?;
        let haze = decode::field(entries, path, "haze", |v, p| {
            let haze = decode::map(v, p, HAZE_FIELDS, &[])?;
            Ok(Haze {
                density: decode::required(
                    haze,
                    p,
                    "density",
                    bounded(0.0, f64::MAX, NOT_NEGATIVE),
                )?,
                top_m: decode::required(haze, p, "top_m", Expr::decode)?,
            })
        })?;
        let refraction = decode::field(entries, path, "refraction", Switch::decode)?;
        let aerial_perspective =
            decode::field(entries, path, "aerial_perspective", Switch::decode)?;
        let towns = decode::field(entries, path, "towns", |v, p| {
            let towns = decode::map(v, p, TOWNS_FIELDS, &[])?;
            Ok(Towns {
                glow: decode::required(towns, p, "glow", bounded(0.0, f64::MAX, NOT_NEGATIVE))?,
            })
        })?;
        let physical = decode::field(entries, path, "physical", Physical::decode)?;
        let medium = decode::field(entries, path, "medium", |v, p| {
            Brought::decode(v, p, Interface::Medium)
        })?;
        let air = decode::field(entries, path, "air", |v, p| {
            Brought::decode(v, p, Interface::Air)
        })?;
        let air = Air {
            preset,
            clarity,
            haze,
            refraction,
            aerial_perspective,
            towns,
            physical,
            medium,
            air,
        };
        air.check_conflicts(path)?;
        crate::compile::check_air(&air, path)?;
        Ok(air)
    }

    /// Two keys that say the same thing are refused, naming both.
    fn check_conflicts(&self, path: &Path) -> Result<()> {
        let aerosol = self
            .physical
            .as_ref()
            .and_then(|p| p.medium.as_ref())
            .and_then(|m| m.aerosol.as_ref());
        let physical_amount = aerosol.and_then(|a| {
            if a.turbidity.is_some() {
                Some("turbidity")
            } else if a.aod_550.is_some() {
                Some("aod_550")
            } else {
                None
            }
        });
        let at_aerosol = || path.key("physical").key("medium").key("aerosol");
        let conflict = |at: Path, other: Path| {
            refuse(
                &at,
                ErrorKind::Conflict {
                    other: other.pointer(),
                },
            )
        };
        if let (Some(_), Some(key)) = (&self.clarity, physical_amount) {
            return conflict(path.key("clarity"), at_aerosol().key(key));
        }
        // The whole air brought: nothing else may say what the air is made of.
        if self.air.is_some() {
            for (key, present) in [
                ("use", self.preset.is_some()),
                ("clarity", self.clarity.is_some()),
                ("haze", self.haze.is_some()),
                ("physical", self.physical.is_some()),
                ("medium", self.medium.is_some()),
            ] {
                if present {
                    return conflict(path.key(key), path.key("air"));
                }
            }
        }
        // The composition brought: nor may the shipped composition's numbers.
        if self.medium.is_some() {
            let physical_medium = self.physical.as_ref().is_some_and(|p| p.medium.is_some());
            for (at, present) in [
                (path.key("use"), self.preset.is_some()),
                (path.key("clarity"), self.clarity.is_some()),
                (path.key("haze"), self.haze.is_some()),
                (path.key("physical").key("medium"), physical_medium),
            ] {
                if present {
                    return conflict(at, path.key("medium"));
                }
            }
        }
        Ok(())
    }
}

/// A name as `define` or an import would hold one: letters, digits, `-`,
/// `_`, and `.` between a library and its part.
fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl Physical {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        let entries = decode::map(value, path, PHYSICAL_FIELDS, &[])?;
        let schema = decode::required(entries, path, "schema", |v, p| {
            let schema = decode::string(v, p)?;
            if schema == AIR_SCHEMA {
                Ok(schema.to_owned())
            } else {
                refuse(
                    p,
                    ErrorKind::UnknownSchema {
                        found: schema.to_owned(),
                        supported: AIR_SCHEMA,
                    },
                )
            }
        })?;
        let medium = decode::field(entries, path, "medium", Medium::decode)?;
        let planet = decode::field(entries, path, "planet", |v, p| {
            let planet = decode::map(v, p, PLANET_FIELDS, &[])?;
            Ok(Planet {
                thickness_m: decode::field(
                    planet,
                    p,
                    "thickness_m",
                    bounded(f64::MIN_POSITIVE, f64::MAX, POSITIVE),
                )?,
                ground_albedo: decode::field(
                    planet,
                    p,
                    "ground_albedo",
                    tuned(tuning::GROUND_ALBEDO),
                )?,
            })
        })?;
        Ok(Self {
            schema,
            medium,
            planet,
        })
    }
}

impl Medium {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        let entries = decode::map(value, path, MEDIUM_FIELDS, &[])?;
        let rayleigh = decode::field(entries, path, "rayleigh", |v, p| {
            let m = decode::map(v, p, RAYLEIGH_FIELDS, &[])?;
            Ok(Rayleigh {
                scattering_per_m: decode::field(
                    m,
                    p,
                    "scattering_per_m",
                    tuned(tuning::RAYLEIGH_SCATTERING),
                )?,
                scale_height_m: decode::field(
                    m,
                    p,
                    "scale_height_m",
                    tuned(tuning::RAYLEIGH_SCALE_HEIGHT),
                )?,
            })
        })?;
        let aerosol = decode::field(entries, path, "aerosol", |v, p| {
            let m = decode::map(v, p, AEROSOL_FIELDS, &[])?;
            let aerosol = Aerosol {
                turbidity: decode::field(m, p, "turbidity", tuned(tuning::TURBIDITY))?,
                aod_550: decode::field(m, p, "aod_550", tuned(tuning::AOD_550))?,
                scale_height_m: decode::field(
                    m,
                    p,
                    "scale_height_m",
                    tuned(tuning::MIE_SCALE_HEIGHT),
                )?,
                single_scattering_albedo: decode::field(
                    m,
                    p,
                    "single_scattering_albedo",
                    tuned(tuning::MIE_ALBEDO),
                )?,
                anisotropy: decode::field(m, p, "anisotropy", tuned(tuning::MIE_G))?,
            };
            if aerosol.turbidity.is_some() && aerosol.aod_550.is_some() {
                return refuse(
                    &p.key("aod_550"),
                    ErrorKind::Conflict {
                        other: p.key("turbidity").pointer(),
                    },
                );
            }
            Ok(aerosol)
        })?;
        let ozone = decode::field(entries, path, "ozone", |v, p| {
            let m = decode::map(v, p, OZONE_FIELDS, &[])?;
            Ok(Ozone {
                absorption_per_m: decode::field(
                    m,
                    p,
                    "absorption_per_m",
                    tuned(tuning::OZONE_ABSORPTION),
                )?,
                centre_m: decode::field(m, p, "centre_m", Expr::decode)?,
                half_width_m: decode::field(
                    m,
                    p,
                    "half_width_m",
                    bounded(f64::MIN_POSITIVE, f64::MAX, POSITIVE),
                )?,
            })
        })?;
        let refraction = decode::field(entries, path, "refraction", |v, p| {
            let m = decode::map(v, p, REFRACTION_FIELDS, &[])?;
            Ok(Refraction {
                refractivity: decode::field(
                    m,
                    p,
                    "refractivity",
                    bounded(0.0, f64::MAX, NOT_NEGATIVE),
                )?,
                scale_height_m: decode::field(
                    m,
                    p,
                    "scale_height_m",
                    bounded(f64::MIN_POSITIVE, f64::MAX, POSITIVE),
                )?,
            })
        })?;
        Ok(Self {
            rayleigh,
            aerosol,
            ozone,
            refraction,
        })
    }
}
