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
use serde::Serialize;
use serde_json::Value;

use crate::brought::{Arg, Brought, Colour, Interface, Module, BROUGHT_LATER};
use crate::decode::{self, refuse, Result};
use crate::error::ErrorKind;
use crate::expr::{Degrees, Expr};
use crate::path::Path;

/// `on` or `off`. Written as the words: the profile reads `on` and `off`
/// as strings, never as booleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Switch {
    On,
    Off,
}

impl Switch {
    pub(crate) fn decode(value: &Value, path: &Path) -> Result<Self> {
        decode::word(
            value,
            path,
            &[("on", Switch::On), ("off", Switch::Off)],
            &["on", "off"],
        )
    }
}

/// `real` or `off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Ephemeris {
    /// Where the body stands at the scene's date, by the engine's
    /// ephemerides.
    Real,
    /// No such body in the sky.
    Off,
}

impl Ephemeris {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        decode::word(
            value,
            path,
            &[("real", Ephemeris::Real), ("off", Ephemeris::Off)],
            &["real", "off"],
        )
    }
}

/// A true direction in the sky, each angle an expression of scene time.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Direction {
    /// Degrees clockwise from true north.
    pub azimuth_deg: Expr<Degrees>,
    /// Degrees above the true horizon, -90 to 90.
    pub elevation_deg: Expr<f64>,
}

const DIRECTION_FIELDS: &[&str] = &["azimuth_deg", "elevation_deg"];

impl Direction {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        let entries = decode::map(value, path, DIRECTION_FIELDS, &[])?;
        let azimuth_deg = decode::required(entries, path, "azimuth_deg", Expr::decode)?;
        let elevation_deg: Expr<f64> =
            decode::required(entries, path, "elevation_deg", Expr::decode)?;
        elevation_deg.within(
            &path.key("elevation_deg"),
            -90.0,
            90.0,
            "an elevation, from the nadir to the zenith",
        )?;
        Ok(Self {
            azimuth_deg,
            elevation_deg,
        })
    }
}

/// The Sun: real, off, or set by hand.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Sun {
    Ephemeris(Ephemeris),
    /// Set by hand: a direction that does not follow the date.
    Fixed(Direction),
}

impl Sun {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        match value {
            Value::Object(_) => Direction::decode(value, path).map(Sun::Fixed),
            _ => Ephemeris::decode(value, path).map(Sun::Ephemeris),
        }
    }
}

/// A body of the author's that answers where it is, how large and how
/// bright, and never moves with the date unless its expressions do.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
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
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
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

const CONSTANT_BODY_FIELDS: &[&str] = &["name", "direction", "radiance", "colour", "size_deg"];
const BROUGHT_BODY_FIELDS: &[&str] = &["name", "module", "with"];

impl Body {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        let entries = match value {
            Value::Object(entries) => entries,
            // `- sun` in a list of bodies (section 5b's example): the shipped
            // Sun and Moon are `sky.sun` and `sky.moon`.
            Value::String(word) if word == "sun" || word == "moon" => {
                return refuse(
                    path,
                    ErrorKind::Conflict {
                        other: format!("/sky/{word}"),
                    },
                )
            }
            _ => return decode::wrong(path, "a body: a map", value),
        };
        let brought = entries.contains_key("module");
        let fields = if brought {
            BROUGHT_BODY_FIELDS
        } else {
            CONSTANT_BODY_FIELDS
        };
        decode::map(value, path, fields, BROUGHT_LATER)?;
        let name = decode::required(entries, path, "name", |v, p| {
            decode::string(v, p).map(str::to_owned)
        })?;
        if brought {
            let Brought { module, with } = Brought::decode_fields(entries, path, Interface::Body)?;
            return Ok(Body::Brought(BroughtBody { name, module, with }));
        }
        let direction = decode::required(entries, path, "direction", Direction::decode)?;
        let radiance: Expr<f64> = decode::required(entries, path, "radiance", Expr::decode)?;
        radiance.within(
            &path.key("radiance"),
            0.0,
            f64::MAX,
            "a radiance, never negative",
        )?;
        let colour = decode::required(entries, path, "colour", Colour::decode)?;
        let size_deg: Expr<f64> = decode::required(entries, path, "size_deg", Expr::decode)?;
        size_deg.within(
            &path.key("size_deg"),
            f64::MIN_POSITIVE,
            180.0,
            "an apparent diameter, more than zero and at most half the sky",
        )?;
        Ok(Body::Constant(ConstantBody {
            name,
            direction,
            radiance,
            colour,
            size_deg,
        }))
    }
}

/// `sky`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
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

const SKY_FIELDS: &[&str] = &["sun", "moon", "stars", "bodies", "backdrop"];

impl Sky {
    pub(crate) fn decode(value: &Value, path: &Path) -> Result<Self> {
        let entries = decode::map(value, path, SKY_FIELDS, &[])?;
        let sun = decode::field(entries, path, "sun", Sun::decode)?;
        let moon = decode::field(entries, path, "moon", Ephemeris::decode)?;
        let stars = decode::field(entries, path, "stars", Switch::decode)?;
        let bodies = decode::field(entries, path, "bodies", |v, p| {
            let Value::Array(items) = v else {
                return decode::wrong(p, "a list of bodies", v);
            };
            let mut names = BTreeSet::new();
            let mut bodies = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let at = p.index(i);
                let body = Body::decode(item, &at)?;
                if !names.insert(body.name().to_owned()) {
                    return refuse(
                        &at.key("name"),
                        ErrorKind::DuplicateName {
                            name: body.name().to_owned(),
                        },
                    );
                }
                bodies.push(body);
            }
            Ok(bodies)
        })?
        .unwrap_or_default();
        let backdrop = decode::field(entries, path, "backdrop", |v, p| {
            Brought::decode(v, p, Interface::Backdrop)
        })?;
        if backdrop.is_some() && stars == Some(Switch::On) {
            return refuse(
                &path.key("stars"),
                ErrorKind::Conflict {
                    other: path.key("backdrop").pointer(),
                },
            );
        }
        Ok(Self {
            sun,
            moon,
            stars,
            bodies,
            backdrop,
        })
    }
}
