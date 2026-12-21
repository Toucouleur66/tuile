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
use serde::de::VariantAccess;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::brought::{Brought, Interface};
use crate::decode::{self, refuse, Result, Shape, Shaped};
use crate::error::ErrorKind;
use crate::expr::Expr;
use crate::path::Path;
use crate::sky::Switch;

/// The word `off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum Off {
    Off,
}

/// `atmosphere`: `off`, or an air.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Atmosphere {
    /// No air: a globe in space light.
    Off(Off),
    Air(Box<Air>),
}

/// A shipped atmosphere, by name: a partial overlay of the defaults, as
/// the calibration file's `[[preset]]` entries are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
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
}

/// A layer of haze and where it ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Haze {
    /// How thick, at least zero. The design gives it no unit yet.
    pub density: Expr<f64>,
    /// The height its top stands at, in metres.
    pub top_m: Expr<f64>,
}

/// The lights of towns at night.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Towns {
    /// How bright, at least zero.
    pub glow: Expr<f64>,
}

/// An air.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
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

/// What the design names in the air that is not built (section 7: "a
/// document that names one today is refused by capability, not misread").
pub(crate) const AIR_LATER: &[(&str, &str)] = &[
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
/// The bound of an amount that only has a floor.
const NOT_NEGATIVE: &str = "never negative";

impl<'de> Shaped<'de> for Atmosphere {
    const NAME: &'static str = "Atmosphere";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::Map | Shape::MapWithKey => node.newtype_variant().map(Atmosphere::Air),
            _ => node.newtype_variant().map(Atmosphere::Off),
        }
    }
}

impl<'de> Deserialize<'de> for Atmosphere {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

/// `use`: a shipped preset. Any other name is one from `define` or an
/// import, which this version does not read.
pub(crate) fn check_preset(value: &Value, path: &Path) -> Result<()> {
    let name = decode::string(value, path)?;
    if Preset::NAMES.contains(&name) {
        Ok(())
    } else if is_name(name) {
        refuse(
            path,
            ErrorKind::NotInThisVersion {
                what: format!(
                    "`{name}`, an atmosphere named in `define` or an import (the shipped ones are {}),",
                    Preset::NAMES.join(", ")
                ),
            },
        )
    } else {
        refuse(
            path,
            ErrorKind::UnknownPreset {
                name: name.to_owned(),
                known: Preset::NAMES,
            },
        )
    }
}

impl Atmosphere {
    pub(crate) fn check(&mut self, path: &Path) -> Result<()> {
        match self {
            Atmosphere::Off(_) => Ok(()),
            Atmosphere::Air(air) => air.check(path),
        }
    }
}

impl Air {
    /// The numbers in their ranges, the brought parts at their places, and
    /// no two keys that say the same thing.
    fn check(&mut self, path: &Path) -> Result<()> {
        if let Some(clarity) = &self.clarity {
            clarity.within(
                &path.key("clarity"),
                0.0,
                1.0,
                "clarity, from a hazy afternoon to after rain",
            )?;
        }
        if let Some(haze) = &self.haze {
            haze.density.within(
                &path.key("haze").key("density"),
                0.0,
                f64::MAX,
                NOT_NEGATIVE,
            )?;
        }
        if let Some(towns) = &self.towns {
            towns
                .glow
                .within(&path.key("towns").key("glow"), 0.0, f64::MAX, NOT_NEGATIVE)?;
        }
        if let Some(medium) = &mut self.medium {
            medium.check(&path.key("medium"), Interface::Medium)?;
        }
        if let Some(air) = &mut self.air {
            air.check(&path.key("air"), Interface::Air)?;
        }
        self.check_conflicts(path)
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
