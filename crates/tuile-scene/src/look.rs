// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `look`: how the camera records the picture (section 7). The camera's,
//! not the world's: two looks of the same scene show the same air, and a
//! look's keys are read on the shown clock.
//!
//! ```yaml
//! look:
//!   exposure_ev: auto                  # or a number, or { keys: … }
//!   compensation_ev: 0.3               # or { keys: … }
//!   contrast: 1.05
//!   saturation: 0.95
//!   white_balance: daylight            # or three linear gains
//!   photo_shade: { own_facing: 0.5 }  # photographs shaded, not lit again; {} for the values given
//!   ground: lit                        # lit by the sky, or flat as the pictures are
//! ```

use schemars::JsonSchema;
use serde::de::VariantAccess;
use serde::{Deserialize, Deserializer, Serialize};
use tuile_atmosphere::tuning::{self, Knob};

use crate::decode::{self, Result, Shape, Shaped};
use crate::expr::Expr;
use crate::path::Path;

/// The word `auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum Auto {
    Auto,
}

/// The exposure: the engine's own, or stops of the look's.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum Daylight {
    Daylight,
}

/// The white balance, under the camera's own adaptation to the light.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum WhiteBalance {
    /// No correction of the look's: the engine's default, gains of one.
    Daylight(Daylight),
    /// Linear gains, red, green, blue, each more than zero.
    Gains([f64; 3]),
}

/// How the ground is lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum GroundLight {
    /// Lit by the sun and the sky.
    Lit,
    /// Flat, as the pictures are.
    Flat,
}

/// How a photograph draped over the ground is shaded: its own picture under
/// a reference light, darkened where the light there is less, in place of
/// being lit a second time as a reflectance. `{}` shades it by the values
/// given here, which are the engine's (`tuile_atmosphere::PhotoShade`),
/// chosen by eye and not calibrated. A layer whose `pictures` are a
/// reflectance is lit all the same.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct PhotoShade {
    /// How much of its own facing the ground takes: 0 shades a slope as
    /// level ground, 1 as its facet alone; 0.5 when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_facing: Option<f64>,
    /// The most the light on a slope facing the sun may gain over the
    /// reference's, a ratio of 1 or more; 1.5 when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub most_gain: Option<f64>,
    /// How much of the shade's colour shaded ground takes, from 0, grey, to
    /// 1; 0.8 when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shade_tint: Option<f64>,
    /// The same for ground the sun lights more than the reference; 0.25
    /// when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sunlit_tint: Option<f64>,
    /// How much of the light's own colour the picture takes, from 0, grey,
    /// to 1; 0.5 when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_colour: Option<f64>,
    /// The sine of the least height of the sun the reference ground is lit
    /// by, 0 to 1; 0.5, a sun 30 degrees up, when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_facing: Option<f64>,
    /// The cosine of the sun on a facet over which its direct light fades
    /// in, more than 0 and at most 1; 0.25 when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminator: Option<f64>,
    /// The two gains between which the tint goes from the shade's to the
    /// sunlit ground's, the first below the second; 0.7 and 1.1 when left
    /// out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<[f64; 2]>,
}

impl PhotoShade {
    fn check(&self, path: &Path) -> Result<()> {
        let least = f64::MIN_POSITIVE;
        for (key, stated, from, to, what) in [
            ("own_facing", self.own_facing, 0.0, 1.0, "a share"),
            (
                "most_gain",
                self.most_gain,
                1.0,
                f64::MAX,
                "a gain, 1 or more",
            ),
            ("shade_tint", self.shade_tint, 0.0, 1.0, "a share"),
            ("sunlit_tint", self.sunlit_tint, 0.0, 1.0, "a share"),
            ("light_colour", self.light_colour, 0.0, 1.0, "a share"),
            (
                "reference_facing",
                self.reference_facing,
                0.0,
                1.0,
                "a sine",
            ),
            (
                "terminator",
                self.terminator,
                least,
                1.0,
                "a cosine, more than zero",
            ),
        ] {
            if let Some(value) = stated {
                decode::within(value, &path.key(key), from, to, what)?;
            }
        }
        if let Some([from, to]) = self.highlight {
            let at = path.key("highlight");
            decode::within(from, &at.index(0), 0.0, f64::MAX, "a gain")?;
            let above = from + f64::from(f32::EPSILON) * from.max(1.0);
            decode::within(to, &at.index(1), above, f64::MAX, "a gain above the first")?;
        }
        Ok(())
    }

    /// The engine's, its own values where this one says nothing.
    pub(crate) fn resolved(&self) -> tuile_atmosphere::PhotoShade {
        let own = tuile_atmosphere::PhotoShade::default();
        let or = |stated: Option<f64>, own: f32| stated.map_or(own, |v| v as f32);
        tuile_atmosphere::PhotoShade {
            own_facing: or(self.own_facing, own.own_facing),
            most_gain: or(self.most_gain, own.most_gain),
            shade_tint: or(self.shade_tint, own.shade_tint),
            sunlit_tint: or(self.sunlit_tint, own.sunlit_tint),
            light_colour: or(self.light_colour, own.light_colour),
            reference_facing: or(self.reference_facing, own.reference_facing),
            terminator: or(self.terminator, own.terminator),
            highlight: self
                .highlight
                .map_or(own.highlight, |h| h.map(|v| v as f32)),
        }
    }
}

/// `look`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Look {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_ev: Option<Exposure>,
    /// Stops the shot is opened by over what the camera meters; none when
    /// left out. The whole picture takes it, where `exposure_ev` leaves a
    /// ground that states the light it was photographed in as bright as it
    /// was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compensation_ev: Option<Expr<f64>>,
    /// A power on the picture's luminance about middle grey.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contrast: Option<Expr<f64>>,
    /// The picture's saturation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturation: Option<Expr<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub white_balance: Option<WhiteBalance>,
    /// Photographs shaded rather than lit a second time; lit when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_shade: Option<PhotoShade>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground: Option<GroundLight>,
}

impl<'de> Shaped<'de> for Exposure {
    const NAME: &'static str = "Exposure";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::String => node.newtype_variant().map(Exposure::Auto),
            _ => node.newtype_variant().map(Exposure::Stops),
        }
    }
}

impl<'de> Deserialize<'de> for Exposure {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

impl<'de> Shaped<'de> for WhiteBalance {
    const NAME: &'static str = "WhiteBalance";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::List => node.newtype_variant().map(WhiteBalance::Gains),
            _ => node.newtype_variant().map(WhiteBalance::Daylight),
        }
    }
}

impl<'de> Deserialize<'de> for WhiteBalance {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

fn tuned(expr: &Expr<f64>, path: &Path, knob: Knob) -> Result<()> {
    expr.within(path, knob.range.0, knob.range.1, knob.name)
}

impl Look {
    /// Every number in the range the engine's tuning takes; each gain more
    /// than zero.
    pub(crate) fn check(&self, path: &Path) -> Result<()> {
        if let Some(Exposure::Stops(stops)) = &self.exposure_ev {
            tuned(stops, &path.key("exposure_ev"), tuning::LOOK_EXPOSURE_EV)?;
        }
        if let Some(stops) = &self.compensation_ev {
            let knob = tuning::LOOK_COMPENSATION_EV;
            tuned(stops, &path.key("compensation_ev"), knob)?;
        }
        if let Some(contrast) = &self.contrast {
            tuned(contrast, &path.key("contrast"), tuning::LOOK_CONTRAST)?;
        }
        if let Some(saturation) = &self.saturation {
            tuned(saturation, &path.key("saturation"), tuning::LOOK_SATURATION)?;
        }
        if let Some(WhiteBalance::Gains(gains)) = &self.white_balance {
            let at = path.key("white_balance");
            for (i, gain) in gains.iter().enumerate() {
                decode::within(
                    *gain,
                    &at.index(i),
                    f64::MIN_POSITIVE,
                    f64::MAX,
                    "a gain, more than zero",
                )?;
            }
        }
        if let Some(shade) = &self.photo_shade {
            shade.check(&path.key("photo_shade"))?;
        }
        Ok(())
    }
}
