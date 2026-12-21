// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `sky`: what lies beyond the air — the Sun, the Moon, the stars, the
//! bodies an author adds and the backdrop behind them (sections 5b and 7).
//!
//! ```yaml
//! sky:
//!   sun:   real                        # or off, or { azimuth_deg: 250, elevation_deg: 8 }
//!   moon:  real                        # or off; its phase follows the date
//!   stars: on                          # or off
//! ```
//!
//! A direction in a document is always the true one, as an ephemeris gives
//! it: azimuth in degrees clockwise from true north, elevation in degrees
//! above the horizon. The lift by refraction is the atmosphere's
//! (`atmosphere.refraction`), never the sky's.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::de::VariantAccess;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::brought::{self, Arg, Brought, Colour, Interface, Module};
use crate::decode::{self, refuse, Result, Shape, Shaped};
use crate::error::ErrorKind;
use crate::expr::{Degrees, Expr};
use crate::path::Path;

/// `on` or `off`. Written as the words: the profile reads `on` and `off`
/// as strings, never as booleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum Switch {
    On,
    Off,
}

/// `real` or `off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum Ephemeris {
    /// Where the body stands at the scene's date, by the engine's
    /// ephemerides.
    Real,
    /// No such body in the sky.
    Off,
}

/// A true direction in the sky, each angle an expression of scene time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Direction {
    /// Degrees clockwise from true north.
    pub azimuth_deg: Expr<Degrees>,
    /// Degrees above the true horizon, -90 to 90.
    pub elevation_deg: Expr<f64>,
}

impl Direction {
    fn check(&self, path: &Path) -> Result<()> {
        self.elevation_deg.within(
            &path.key("elevation_deg"),
            -90.0,
            90.0,
            "an elevation, from the nadir to the zenith",
        )
    }
}

/// The Sun: real, off, or set by hand.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Sun {
    Ephemeris(Ephemeris),
    /// Set by hand: a direction that does not follow the date.
    Fixed(Direction),
}

impl<'de> Shaped<'de> for Sun {
    const NAME: &'static str = "Sun";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::Map | Shape::MapWithKey => node.newtype_variant().map(Sun::Fixed),
            _ => node.newtype_variant().map(Sun::Ephemeris),
        }
    }
}

impl<'de> Deserialize<'de> for Sun {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

/// A body of the author's that answers where it is, how large and how
/// bright, and never moves with the date unless its expressions do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct ConstantBody {
    pub name: String,
    pub direction: Direction,
    /// Its brightness, at least zero. The design gives it no unit yet.
    pub radiance: Expr<f64>,
    pub colour: Colour,
    /// Its apparent diameter, in degrees: more than zero, at most 180.
    pub size_deg: Expr<f64>,
}

/// A body of the author's given by a module implementing `body`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct BroughtBody {
    pub name: String,
    pub module: Module,
    /// Arguments, by parameter name; each names a declared parameter.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub with: BTreeMap<String, Arg>,
}

/// A body beyond the Sun, the Moon and the stars.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Body {
    Constant(ConstantBody),
    Brought(BroughtBody),
}

impl Body {
    /// Its name.
    pub fn name(&self) -> &str {
        match self {
            Body::Constant(body) => &body.name,
            Body::Brought(body) => &body.name,
        }
    }
}

impl<'de> Shaped<'de> for Body {
    const NAME: &'static str = "Body";

    /// A body that names a module is brought; any other is constant.
    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::MapWithKey => node.newtype_variant().map(Body::Brought),
            _ => node.newtype_variant().map(Body::Constant),
        }
    }
}

impl<'de> Deserialize<'de> for Body {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

/// A body is a map. `- sun` in a list of bodies (section 5b's example) is
/// refused for what it says: the shipped Sun and Moon are `sky.sun` and
/// `sky.moon`.
pub(crate) fn check_body(value: &Value, path: &Path) -> Result<()> {
    match value {
        Value::Object(_) => Ok(()),
        Value::String(word) if word == "sun" || word == "moon" => refuse(
            path,
            ErrorKind::Conflict {
                other: format!("/sky/{word}"),
            },
        ),
        _ => decode::wrong(path, "a body: a map", value),
    }
}

impl Body {
    fn check(&mut self, path: &Path) -> Result<()> {
        match self {
            Body::Brought(body) => {
                brought::check_declaration(&body.module, &mut body.with, path, Interface::Body)
            }
            Body::Constant(body) => {
                body.direction.check(&path.key("direction"))?;
                body.radiance.within(
                    &path.key("radiance"),
                    0.0,
                    f64::MAX,
                    "a radiance, never negative",
                )?;
                body.colour.check(&path.key("colour"))?;
                body.size_deg.within(
                    &path.key("size_deg"),
                    f64::MIN_POSITIVE,
                    180.0,
                    "an apparent diameter, more than zero and at most half the sky",
                )
            }
        }
    }
}

/// `sky`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Sky {
    /// The Sun: `real` by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sun: Option<Sun>,
    /// The Moon: `real` by default when the Sun is real; `off` by default
    /// when the Sun is set by hand or off — a document that sets the Sun by
    /// hand keeps a Moon only if it sets that too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moon: Option<Ephemeris>,
    /// The shipped star catalogue: `on` by default, `off` by default when a
    /// backdrop replaces it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stars: Option<Switch>,
    /// Bodies the author adds, each under its own name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bodies: Vec<Body>,
    /// What arrives from beyond the air where no body is, brought by the
    /// author in place of the stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<Brought>,
}

impl Sky {
    /// Each part's numbers and places; one name per body; no backdrop with
    /// the stars on.
    pub(crate) fn check(&mut self, path: &Path) -> Result<()> {
        if let Some(Sun::Fixed(direction)) = &self.sun {
            direction.check(&path.key("sun"))?;
        }
        let at = path.key("bodies");
        let mut names = BTreeSet::new();
        for (i, body) in self.bodies.iter_mut().enumerate() {
            let at = at.index(i);
            body.check(&at)?;
            if !names.insert(body.name().to_owned()) {
                return refuse(
                    &at.key("name"),
                    ErrorKind::DuplicateName {
                        name: body.name().to_owned(),
                    },
                );
            }
        }
        if let Some(backdrop) = &mut self.backdrop {
            backdrop.check(&path.key("backdrop"), Interface::Backdrop)?;
        }
        if self.backdrop.is_some() && self.stars == Some(Switch::On) {
            return refuse(
                &path.key("stars"),
                ErrorKind::Conflict {
                    other: path.key("backdrop").pointer(),
                },
            );
        }
        Ok(())
    }
}
