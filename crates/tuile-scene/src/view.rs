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
//!
//! This is the one evaluation of a document's camera: a window, a page and
//! a film ask it for the same instant and draw the same view. The spans of
//! `then`, their blend and the clearance over the ground are all in it; the
//! ground alone is the host's, asked for by [`ResolvedScene::view_over`].

use glam::DVec3;

use crate::camera::{
    self, Camera, CameraSpan, Clocks, Follow, Gaze, OffsetArgs, OffsetOf, Place, Span,
};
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

/// The ground under the eye is not known, so its clearance is not either.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundUnknown {
    /// The view as it is before any clearance: what a host that draws
    /// ground as it arrives shows until then, and a film never does.
    pub view: View,
}

/// A view, and the point it looks at when it looks at one: an eye that is
/// raised keeps its gaze.
struct Sight {
    view: View,
    target: Option<DVec3>,
}

/// What a span gives at an instant, before it is a view: two of them blend
/// here, about their subjects.
enum Shot {
    Free(View),
    Behind(Rig),
}

/// An eye behind a subject.
struct Rig {
    subject: Place,
    heading: f64,
    pitch: f64,
    distance: f64,
    /// The point looked at, in the Earth-centred frame.
    target: DVec3,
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

    /// The film's length in shown seconds: the end of the camera's last
    /// span, when the document states it.
    pub fn length_s(&self) -> Option<f64> {
        self.camera.as_ref()?.length_s()
    }

    /// The view at `shown_s` seconds of picture; `None` when the document
    /// leaves the eye to the host.
    ///
    /// Before the clearance over the ground, which the document cannot know:
    /// a host draws from [`ResolvedScene::view_over`], which is this view
    /// when the camera states no `clear`.
    pub fn view_at(&self, shown_s: f64) -> Option<View> {
        self.sight(shown_s).map(|sight| sight.view)
    }

    /// The view at `shown_s` seconds of picture over the ground the host
    /// draws: `ground` is its height in metres above the ellipsoid at a
    /// longitude and a latitude in degrees, `None` where it is not known.
    ///
    /// The eye is raised to its clearance (`camera.clear`), never lowered;
    /// a view that looks at a point is turned to look at it from there.
    /// Where the ground under the eye is not known the clearance is refused
    /// with the view as it was, for the host to say what that is worth.
    pub fn view_over(
        &self,
        shown_s: f64,
        ground: &dyn Fn(f64, f64) -> Option<f64>,
    ) -> Option<Result<View, GroundUnknown>> {
        let sight = self.sight(shown_s)?;
        let Some(clear) = self.camera.as_ref()?.clear else {
            return Some(Ok(sight.view));
        };
        let eye = sight.view.eye;
        Some(match ground(eye.lon, eye.lat) {
            Some(height_m) => Ok(sight.raised(height_m + clear.clearance_m)),
            None => Err(GroundUnknown { view: sight.view }),
        })
    }

    fn sight(&self, shown_s: f64) -> Option<Sight> {
        let camera = self.camera.as_ref()?;
        let field_deg = camera.field_deg.as_ref().map(|f| f.at(shown_s));
        // Past the last span's end the view holds.
        let shown_s = camera.length_s().map_or(shown_s, |end| shown_s.min(end));
        let clocks = self.clocks(shown_s);
        let spans = camera.spans();
        let i = spans
            .iter()
            .rposition(|placed| placed.start_s <= shown_s)
            .unwrap_or(0);
        let span = spans.get(i)?;
        let previous = i.checked_sub(1).and_then(|before| spans.get(before));
        let shot = match (previous, camera.blend_s) {
            (Some(before), Some(blend_s)) if shown_s < span.start_s + blend_s => {
                let handed_over = self.clocks(span.start_s);
                // The way from one heading to the other, chosen where the
                // blend starts and kept: two headings that come to face
                // each other midway do not send the view the other way.
                let way = short_way(
                    shot(&before.span, &handed_over).heading(),
                    shot(&span.span, &handed_over).heading(),
                );
                let share = (shown_s - span.start_s) / blend_s;
                blend(
                    shot(&before.span, &clocks),
                    shot(&span.span, &clocks),
                    share * share * (3.0 - 2.0 * share),
                    way,
                )
            }
            _ => shot(&span.span, &clocks),
        };
        Some(shot.sight(field_deg))
    }

    /// The camera with each turn of `then` begun: at its span's start, from
    /// the heading the span before ends with. Read once, here.
    pub(crate) fn with_turns_begun(&self, camera: &Camera) -> Camera {
        let mut camera = camera.clone();
        let count = camera.then.as_ref().map_or(0, Vec::len);
        for i in 1..count {
            // The spans before `i` are begun: their headings can be read.
            let spans = camera.spans();
            let (Some(before), Some(span)) = (spans.get(i - 1), spans.get(i)) else {
                break;
            };
            let start_s = span.start_s;
            let left = shot(&before.span, &self.clocks(start_s))
                .left(matches!(span.span, Span::Follow(_)));
            let heading = camera
                .then
                .as_mut()
                .and_then(|then| then.get_mut(i))
                .and_then(CameraSpan::heading_mut);
            if let Some(heading) = heading {
                heading.begun(start_s, || left);
            }
        }
        camera
    }
}

fn shot(span: &Span<'_>, clocks: &Clocks) -> Shot {
    match span {
        Span::Pose(pose) => Shot::Free(View {
            eye: pose.eye.place_at(clocks),
            heading_deg: pose.heading_deg.at(clocks),
            pitch_deg: pose.pitch_deg.at(clocks.shown_s),
            field_deg: None,
        }),
        Span::Follow(follow) => Shot::Behind(rig(follow, clocks)),
    }
}

/// What a share `s` of the way from `a` to `b` gives: exactly `a` at 0 and
/// `b` at 1. Two eyes behind subjects blend about them — the subject along
/// the great circle, then the heading, the pitch, the distance and what is
/// looked at — and any other two eyes along the great circle between them:
/// never along the chord, which goes through the ground. `way` is the
/// signed way from the first heading to the second.
fn blend(a: Shot, b: Shot, s: f64, way: f64) -> Shot {
    if s <= 0.0 {
        return a;
    }
    if s >= 1.0 {
        return b;
    }
    let between = |x: f64, y: f64| x + (y - x) * s;
    // The way as it is now, the same side round as where the blend started.
    let now = way + short_way(way, b.heading() - a.heading());
    let heading = b.heading() - now * (1.0 - s);
    match (a, b) {
        (Shot::Behind(a), Shot::Behind(b)) => {
            let subject = along_the_ground(a.subject, b.subject, s);
            let looks_past =
                (a.target - camera::ecef(a.subject)).lerp(b.target - camera::ecef(b.subject), s);
            Shot::Behind(Rig {
                subject,
                heading,
                pitch: between(a.pitch, b.pitch),
                distance: between(a.distance, b.distance),
                target: camera::ecef(subject) + looks_past,
            })
        }
        (a, b) => {
            let (a, b) = (a.sight(None).view, b.sight(None).view);
            Shot::Free(View {
                eye: along_the_ground(a.eye, b.eye, s),
                heading_deg: heading,
                pitch_deg: between(a.pitch_deg, b.pitch_deg),
                field_deg: None,
            })
        }
    }
}

/// The place a share `s` of the way from `a` to `b` along the great circle
/// of their verticals, its height a share of the way between theirs.
fn along_the_ground(a: Place, b: Place, s: f64) -> Place {
    if a == b {
        return a;
    }
    let (from, to) = (camera::level(a).2, camera::level(b).2);
    let across = from.cross(to);
    let angle = across.length().atan2(from.dot(to));
    let up = if angle > 0.0 {
        // Two opposite verticals have no one great circle: any does.
        let axis = across
            .try_normalize()
            .unwrap_or_else(|| from.any_orthonormal_vector());
        let (sin, cos) = (angle * s).sin_cos();
        from * cos + axis.cross(from) * sin
    } else {
        from
    };
    Place {
        lon: up.y.atan2(up.x).to_degrees(),
        lat: up.z.clamp(-1.0, 1.0).asin().to_degrees(),
        height_m: a.height_m + (b.height_m - a.height_m) * s,
    }
}

impl Shot {
    /// The heading it states: a follow's is the one it stands back along.
    fn heading(&self) -> f64 {
        match self {
            Shot::Free(view) => view.heading_deg,
            Shot::Behind(rig) => rig.heading,
        }
    }

    /// The heading it leaves to the span after it: to a follow the one it
    /// states, so that the eye stays where it was; to a pose the one the
    /// picture looks along.
    fn left(self, to_a_follow: bool) -> f64 {
        if to_a_follow {
            self.heading()
        } else {
            self.sight(None).view.heading_deg
        }
    }

    fn sight(self, field_deg: Option<f64>) -> Sight {
        match self {
            Shot::Free(view) => Sight {
                view: View { field_deg, ..view },
                target: None,
            },
            Shot::Behind(rig) => Sight {
                view: rig.view(field_deg),
                target: Some(rig.target),
            },
        }
    }
}

impl Sight {
    /// The view with its eye at `floor_m` when it is under it.
    fn raised(self, floor_m: f64) -> View {
        let view = self.view;
        if view.eye.height_m >= floor_m {
            return view;
        }
        let eye = Place {
            height_m: floor_m,
            ..view.eye
        };
        let raised = View { eye, ..view };
        match self
            .target
            .and_then(|target| aim(eye, camera::ecef(eye), target))
        {
            Some((heading, pitch_deg)) => View {
                heading_deg: view.heading_deg + short_way(view.heading_deg, heading),
                pitch_deg,
                ..raised
            },
            None => raised,
        }
    }
}

/// The direction `heading` degrees from north, `pitch` degrees below the
/// level, in a level given by its east, north and up.
fn direction(level: (DVec3, DVec3, DVec3), heading: f64, pitch: f64) -> DVec3 {
    let (east, north, up) = level;
    let (h, p) = (heading.to_radians(), pitch.to_radians());
    (north * h.cos() + east * h.sin()) * p.cos() - up * p.sin()
}

fn rig(follow: &Follow, clocks: &Clocks) -> Rig {
    let t = clocks.shown_s;
    let subject = follow.subject.place_at(clocks);
    let heading = follow.heading_deg.at(clocks);
    Rig {
        subject,
        heading,
        pitch: follow.pitch_deg.at(t),
        distance: follow.distance_m.at(t),
        target: match &follow.look_at {
            None => camera::ecef(subject),
            Some(Gaze::At(track)) => camera::ecef(track.place_at(clocks)),
            Some(Gaze::Offset(offset)) => offset_point(&offset.offset, subject, heading, clocks),
        },
    }
}

impl Rig {
    fn view(&self, field_deg: Option<f64>) -> View {
        let (heading, pitch) = (self.heading, self.pitch);
        let sight = direction(camera::level(self.subject), heading, pitch);
        let eye_ecef = camera::ecef(self.subject) - sight * self.distance;
        let eye = camera::place(eye_ecef);
        let (sight_heading, sight_pitch) =
            aim(eye, eye_ecef, self.target).unwrap_or((heading, pitch));
        View {
            eye,
            // Carried on from the stated heading, so that a turn reads on past
            // a full circle instead of folding back at north.
            heading_deg: heading + short_way(heading, sight_heading),
            pitch_deg: sight_pitch,
            field_deg,
        }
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
