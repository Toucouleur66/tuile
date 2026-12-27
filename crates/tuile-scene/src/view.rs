// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A compiled scene's camera, read at an instant of picture: what a camera
//! takes — where the eye is, where it looks, its field.
//!
//! A pose is read as written: its eye, its heading and its pitch at the
//! instant, with no conversion, so a version-0 document's pose comes out
//! bit for bit. A `follow` is placed as the camera crate's own follow
//! camera places it: in the subject's local level, the eye `distance_m`
//! from the subject, back along the heading and up at the pitch; the
//! line of sight then runs from the eye to the subject or to the gaze, and
//! its heading and pitch are measured in the eye's own level. Every number
//! is `f64`, WGS 84 throughout.

use glam::DVec3;

use crate::camera::{self, Clocks, Follow, Gaze, OffsetArgs, OffsetOf, Place, Span};
use crate::compile::ResolvedScene;
use crate::expr::{short_way, Expr};

/// Where the eye is and where it looks, at one instant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The eye, WGS 84.
    pub eye: Place,
    /// Degrees clockwise from true north of the line of sight, at the eye.
    /// Not wrapped: a turn reads on.
    pub heading_deg: f64,
    /// Degrees of the line of sight below the horizon, at the eye.
    pub pitch_deg: f64,
    /// The picture's vertical field of view in degrees; `None` is the
    /// host's own.
    pub field_deg: Option<f64>,
}

impl View {
    /// The unit vector of the line of sight in the Earth-centred frame.
    pub fn forward(&self) -> DVec3 {
        direction(camera::level(self.eye), self.heading_deg, self.pitch_deg)
    }
}

impl ResolvedScene {
    /// The two clocks at `shown_s` seconds of picture.
    pub fn clocks(&self, shown_s: f64) -> Clocks {
        Clocks {
            shown_s,
            scene_s: self.scene_s(shown_s),
            at_unix: self.at_unix(),
        }
    }

    /// The view at `shown_s` seconds of picture; `None` when the document
    /// leaves the eye to the host.
    pub fn view_at(&self, shown_s: f64) -> Option<View> {
        let camera = self.camera.as_ref()?;
        let clocks = self.clocks(shown_s);
        let field_deg = camera.field_deg.as_ref().map(|f| f.at(shown_s));
        let view = match camera.span()? {
            Span::Pose(pose) => View {
                eye: pose.eye.place_at(&clocks),
                heading_deg: pose.heading_deg.at(shown_s),
                pitch_deg: pose.pitch_deg.at(shown_s),
                field_deg,
            },
            Span::Follow(follow) => following(follow, &clocks, field_deg),
        };
        Some(view)
    }
}

/// The direction `heading` degrees from north, `pitch` degrees below the
/// level, in a level given by its east, north and up.
fn direction(level: (DVec3, DVec3, DVec3), heading: f64, pitch: f64) -> DVec3 {
    let (east, north, up) = level;
    let (h, p) = (heading.to_radians(), pitch.to_radians());
    (north * h.cos() + east * h.sin()) * p.cos() - up * p.sin()
}

fn following(follow: &Follow, clocks: &Clocks, field_deg: Option<f64>) -> View {
    let t = clocks.shown_s;
    let subject = follow.subject.place_at(clocks);
    let heading = follow.heading_deg.at(t);
    let pitch = follow.pitch_deg.at(t);
    let distance = follow.distance_m.at(t);
    let subject_ecef = camera::ecef(subject);
    let sight = direction(camera::level(subject), heading, pitch);
    let eye_ecef = subject_ecef - sight * distance;
    let target = match &follow.look_at {
        None => subject_ecef,
        Some(Gaze::At(track)) => camera::ecef(track.place_at(clocks)),
        Some(Gaze::Offset(offset)) => offset_point(&offset.offset, subject, heading, clocks),
    };
    let eye = camera::place(eye_ecef);
    let (sight_heading, sight_pitch) = aim(eye, eye_ecef, target).unwrap_or((heading, pitch));
    View {
        eye,
        // Carried on from the stated heading, so that a turn reads on past
        // a full circle instead of folding back at north.
        heading_deg: heading + short_way(heading, sight_heading),
        pitch_deg: sight_pitch,
        field_deg,
    }
}

/// The heading and the pitch, at the eye, of the line from the eye to
/// `target`; `None` when they coincide.
fn aim(eye: Place, eye_ecef: DVec3, target: DVec3) -> Option<(f64, f64)> {
    let line = target - eye_ecef;
    if line.length_squared() == 0.0 {
        return None;
    }
    let (east, north, up) = camera::level(eye);
    let (e, n, u) = (line.dot(east), line.dot(north), line.dot(up));
    Some((e.atan2(n).to_degrees(), (-u).atan2(e.hypot(n)).to_degrees()))
}

/// The point an offset names, in the Earth-centred frame.
fn offset_point(offset: &OffsetArgs, subject: Place, heading: f64, clocks: &Clocks) -> DVec3 {
    let t = clocks.shown_s;
    let from = match &offset.of {
        OffsetOf::Subject(_) => subject,
        OffsetOf::At(track) => track.place_at(clocks),
    };
    let metres = |e: &Option<Expr<f64>>| e.as_ref().map_or(0.0, |e| e.at(t));
    let (east, north, up) = camera::level(from);
    let h = heading.to_radians();
    let ahead = north * h.cos() + east * h.sin();
    let right = east * h.cos() - north * h.sin();
    camera::ecef(from)
        + up * metres(&offset.up_m)
        + east * metres(&offset.east_m)
        + north * metres(&offset.north_m)
        + ahead * metres(&offset.ahead_m)
        + right * metres(&offset.right_m)
}
