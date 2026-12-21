// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `camera`: where the eye is (section 9). This version reads one fixed
//! pose, written as the `pose` leaf of the camera's expression:
//!
//! ```yaml
//! camera:
//!   pose:
//!     eye: { lon: 0.1418, lat: 42.9365, height_m: 3100 }
//!     heading_deg: 290
//!     pitch_deg: 0
//! ```
//!
//! `pose` is an operator object like any other (one key, its arguments), so
//! the camera's later forms — `follow`, `look_at`, `keys` of poses, `then`
//! with spans left to a hand — take their place beside it without a
//! second encoding.
//!
//! Units and frames: a place is WGS 84, longitude and latitude in degrees
//! (east and north positive), its height in metres above the ellipsoid;
//! every number is `f64`. The heading is degrees clockwise from true north.
//! The pitch is the angle of the line of sight **below** the horizon: 0
//! looks level, 90 straight down, a negative pitch looks up into the sky.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::decode::{self, Result};
use crate::path::Path;

/// A place: WGS 84 longitude and latitude in degrees, and a height in
/// metres above the ellipsoid.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Place {
    /// Degrees, east positive, -180 to 180.
    pub lon: f64,
    /// Degrees, north positive, -90 to 90.
    pub lat: f64,
    /// Metres above the WGS 84 ellipsoid. Not above the ground: the relief
    /// is a source, not known when the document is read.
    pub height_m: f64,
}

pub(crate) const PLACE_LATER: &[(&str, &str)] = &[(
    "above_ground_m",
    "a height above the ground, `above_ground_m`,",
)];

/// A place's longitude and latitude in their ranges, checked as the place
/// is read, before the rest of its pose.
pub(crate) fn check_place(value: &Value, path: &Path) -> Result<()> {
    for (key, bound, limit) in [("lon", "a longitude", 180.0), ("lat", "a latitude", 90.0)] {
        if let Some(x) = value.get(key).filter(|x| x.is_number()) {
            let at = path.key(key);
            decode::within(decode::number(x, &at)?, &at, -limit, limit, bound)?;
        }
    }
    Ok(())
}

/// An eye and where it looks.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Pose {
    /// Where the eye is.
    pub eye: Place,
    /// Degrees clockwise from true north, a full turn either way.
    pub heading_deg: f64,
    /// Degrees of the line of sight below the horizon: 0 level, 90 straight
    /// down, negative up.
    pub pitch_deg: f64,
}

pub(crate) const POSE_LATER: &[(&str, &str)] = &[
    ("roll_deg", "a pose's roll, `roll_deg`,"),
    ("field_deg", "the camera's field of view, `field_deg`,"),
    ("looks_at", "a pose that looks at a place, `looks_at`,"),
];

impl Pose {
    fn check(&self, path: &Path) -> Result<()> {
        decode::within(
            self.heading_deg,
            &path.key("heading_deg"),
            -360.0,
            360.0,
            "a heading, a full turn either way",
        )?;
        decode::within(
            self.pitch_deg,
            &path.key("pitch_deg"),
            -90.0,
            90.0,
            "a pitch, from the zenith to the nadir",
        )
    }
}

/// `camera`: in this version, one fixed pose.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Camera {
    /// The eye held at one pose for the whole scene.
    Pose(Pose),
}

pub(crate) const CAMERA_LATER: &[(&str, &str)] = &[
    ("follow", "a camera that follows a subject, `follow`,"),
    ("look_at", "a camera that looks at a place, `look_at`,"),
    ("keys", "a camera keyed over time, `keys`,"),
    ("then", "a camera in spans, `then`,"),
    ("hand", "a camera left to a hand, `hand`,"),
    ("clear", "a camera's clearance above the ground, `clear`,"),
    ("blend_s", "the blend between spans, `blend_s`,"),
];

impl Camera {
    pub(crate) fn check(&self, path: &Path) -> Result<()> {
        match self {
            Camera::Pose(pose) => pose.check(&path.key("pose")),
        }
    }

    /// The pose at the start of the scene.
    pub fn first_pose(&self) -> Pose {
        match self {
            Camera::Pose(pose) => *pose,
        }
    }
}
