// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `atmosphere`: the air, at two of the three depths of section 5b.
//!
//! 1. **Plain numbers** an author tunes: `clarity`, `haze`, `refraction`,
//!    `aerial_perspective`, `towns`, and a shipped preset by name (`use`).
//! 2. **The model's own numbers**, `physical`, are not in this version: a
//!    document that writes them is refused by capability. They come back
//!    with the atmosphere crate's own types for them.
//! 3. **The author's own air**, brought as a module: its composition
//!    (`medium`) or the whole of it (`air`). Declared only.
//!
//! ```yaml
//! atmosphere:
//!   use: clear
//!   clarity: 0.8
//!   refraction: on
//! ```
//!
//! `atmosphere: off` is a globe in space light: no sky colour, no fading.

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::brought::{Brought, Interface};
use crate::decode::{self, refuse, Result};
use crate::error::ErrorKind;
use crate::expr::Expr;
use crate::path::Path;
use crate::sky::Switch;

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
    (
        "physical",
        "`physical`, the calibrated defaults' own numbers,",
    ),
];
const HAZE_FIELDS: &[&str] = &["density", "top_m"];
const TOWNS_FIELDS: &[&str] = &["glow"];

/// The bound of an amount that only has a floor.
const NOT_NEGATIVE: &str = "never negative";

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
            medium,
            air,
        };
        air.check_conflicts(path)?;
        Ok(air)
    }

    /// Two keys that say the same thing are refused, naming both.
    fn check_conflicts(&self, path: &Path) -> Result<()> {
        let conflict = |at: Path, other: Path| {
            refuse(
                &at,
                ErrorKind::Conflict {
                    other: other.pointer(),
                },
            )
        };
        // The whole air brought: nothing else may say what the air is made of.
        if self.air.is_some() {
            for (key, present) in [
                ("use", self.preset.is_some()),
                ("clarity", self.clarity.is_some()),
                ("haze", self.haze.is_some()),
                ("medium", self.medium.is_some()),
            ] {
                if present {
                    return conflict(path.key(key), path.key("air"));
                }
            }
        }
        // The composition brought: nor may the shipped composition's numbers.
        if self.medium.is_some() {
            for (at, present) in [
                (path.key("use"), self.preset.is_some()),
                (path.key("clarity"), self.clarity.is_some()),
                (path.key("haze"), self.haze.is_some()),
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
