// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `look`: how the camera records the picture (section 7). The camera's,
//! not the world's: two looks of the same scene show the same air, and a
//! look's keys are read on the shown clock.
//!
//! ```yaml
//! look:
//!   exposure_ev: auto                  # or a number, or { keys: … }
//!   contrast: 1.05
//!   saturation: 0.95
//!   white_balance: daylight            # or three linear gains
//!   ground: lit                        # lit by the sky, or flat as the pictures are
//! ```

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;
use tuile_atmosphere::tuning::{self, Knob};

use crate::decode::{self, Result};
use crate::expr::Expr;
use crate::path::Path;

/// The word `auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Auto {
    Auto,
}

/// The exposure: the engine's own, or stops of the look's.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Exposure {
    /// The engine's own: its default stops and its camera's response to
    /// the light.
    Auto(Auto),
    /// The look's stops, before the camera's response to the light (see
    /// the crate's README: the design reads a number as a fixed exposure,
    /// the engine as stops added to its own).
    Stops(Expr<f64>),
}

/// The word `daylight`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Daylight {
    Daylight,
}

/// The white balance, under the camera's own adaptation to the light.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum WhiteBalance {
    /// No correction of the look's: the engine's default, gains of one.
    Daylight(Daylight),
    /// Linear gains, red, green, blue, each more than zero.
    Gains([f64; 3]),
}

/// How the ground is lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum GroundLight {
    /// Lit by the sun and the sky.
    Lit,
    /// Flat, as the pictures are.
    Flat,
}

/// `look`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Look {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_ev: Option<Exposure>,
    /// A power on the picture's luminance about middle grey.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contrast: Option<Expr<f64>>,
    /// The picture's saturation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturation: Option<Expr<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub white_balance: Option<WhiteBalance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground: Option<GroundLight>,
}

const LOOK_FIELDS: &[&str] = &[
    "exposure_ev",
    "contrast",
    "saturation",
    "white_balance",
    "ground",
];

fn tuned(value: &Value, path: &Path, knob: Knob) -> Result<Expr<f64>> {
    let expr = Expr::<f64>::decode(value, path)?;
    expr.within(path, knob.range.0, knob.range.1, knob.name)?;
    Ok(expr)
}

impl Look {
    pub(crate) fn decode(value: &Value, path: &Path) -> Result<Self> {
        let entries = decode::map(value, path, LOOK_FIELDS, &[])?;
        let exposure_ev = decode::field(entries, path, "exposure_ev", |v, p| match v {
            Value::String(_) => {
                decode::word(v, p, &[("auto", Auto::Auto)], &["auto", "a number", "keys"])
                    .map(Exposure::Auto)
            }
            _ => tuned(v, p, tuning::LOOK_EXPOSURE_EV).map(Exposure::Stops),
        })?;
        let contrast = decode::field(entries, path, "contrast", |v, p| {
            tuned(v, p, tuning::LOOK_CONTRAST)
        })?;
        let saturation = decode::field(entries, path, "saturation", |v, p| {
            tuned(v, p, tuning::LOOK_SATURATION)
        })?;
        let white_balance = decode::field(entries, path, "white_balance", |v, p| match v {
            Value::Array(_) => {
                let gains = decode::numbers::<3>(v, p)?;
                for (i, gain) in gains.iter().enumerate() {
                    decode::within(
                        *gain,
                        &p.index(i),
                        f64::MIN_POSITIVE,
                        f64::MAX,
                        "a gain, more than zero",
                    )?;
                }
                Ok(WhiteBalance::Gains(gains))
            }
            _ => decode::word(
                v,
                p,
                &[("daylight", Daylight::Daylight)],
                &["daylight", "three gains"],
            )
            .map(WhiteBalance::Daylight),
        })?;
        let ground = decode::field(entries, path, "ground", |v, p| {
            decode::word(
                v,
                p,
                &[("lit", GroundLight::Lit), ("flat", GroundLight::Flat)],
                &["lit", "flat"],
            )
        })?;
        Ok(Self {
            exposure_ev,
            contrast,
            saturation,
            white_balance,
            ground,
        })
    }
}
