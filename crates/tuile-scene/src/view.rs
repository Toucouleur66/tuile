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
//! `then`, their blend and the clearance over the ground
//! ([`crate::clearance`]) are all in it.

use glam::DVec3;
// libm's trigonometry, not the platform's: a film's pack holds these poses,
// and must be the same to the bit wherever it is baked.
use libm::{asin, atan2, cos, hypot, sin};

use crate::camera::{
    self, Camera, CameraSpan, Clocks, Follow, Gaze, OffsetArgs, OffsetOf, Place, Placed, Span,
};
use crate::clearance::GroundNotGiven;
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
    /// The frame itself, when the view was given as one (an author's
    /// module, [`crate::signal`]): what the picture is taken with, the
    /// heading and pitch above only read from it.
    pub exact: Option<Exact>,
}

/// A view's frame as given: Earth-centred, metres, the line of sight and
/// the up unit vectors square to each other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Exact {
    pub eye_ecef: DVec3,
    pub forward: DVec3,
    pub up: DVec3,
}

/// A view asked of a scene before it was given what its camera needs.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum NotGiven {
    /// The ground its clearance holds the eye over.
    #[error(transparent)]
    Ground(#[from] GroundNotGiven),
    /// The camera is an author's module, which was not made ready.
    #[error("/camera/use: the camera is the module {digest}, and it was not made ready: call `with_signals` with the host's implementation")]
    Module { digest: String },
    /// The camera's module failed to give the picture.
    #[error("/camera/use: the camera's module {digest} gave no picture at {shown_s} s: {why}")]
    ModuleFailed {
        digest: String,
        shown_s: f64,
        why: String,
    },
}

impl View {
    /// The unit vector of the line of sight in the Earth-centred frame.
    pub fn forward(&self) -> DVec3 {
        match &self.exact {
            Some(exact) => exact.forward,
            None => direction(camera::level(self.eye), self.heading_deg, self.pitch_deg),
        }
    }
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
        self.clocks_authored(self.authored_s(shown_s))
    }

    /// The two clocks at `authored_s` authored seconds.
    pub(crate) fn clocks_authored(&self, authored_s: f64) -> Clocks {
        Clocks {
            shown_s: authored_s,
            scene_s: self.pace_at(authored_s),
            at_unix: self.at_unix(),
        }
    }

    /// The film's length in shown seconds: the end of the camera's last
    /// span, when the document states it, and half the ending that comes
    /// to rest.
    pub fn length_s(&self) -> Option<f64> {
        let rest_s = self.settle.map_or(0.0, |settle| settle.for_s / 2.0);
        self.authored_length_s().map(|length_s| length_s + rest_s)
    }

    /// The film's length in authored seconds: the end of the camera's last
    /// span.
    pub(crate) fn authored_length_s(&self) -> Option<f64> {
        self.camera.as_ref()?.length_s()
    }

    /// The view at `shown_s` seconds of picture; `None` when the document
    /// leaves the eye to the host.
    ///
    /// A camera that states a clearance has no view until the scene was
    /// given its ground ([`ResolvedScene::ground_wanted`], then
    /// [`ResolvedScene::over_ground`]): refused, never given without it.
    pub fn view_at(&self, shown_s: f64) -> Result<Option<View>, NotGiven> {
        let shown_s = self.authored_s(shown_s);
        if let Some(signal) = &self.signal {
            // A module's film holds past its end, as a planned one does.
            let held = shown_s.clamp(0.0, signal.init.length_s);
            return signal
                .frame(held)
                .map(|frame| Some(crate::signal::view_of(&frame.pose)));
        }
        let clear = self.camera.as_ref().and_then(|camera| camera.clear);
        if clear.is_some() && self.lift.is_none() {
            return Err(GroundNotGiven.into());
        }
        Ok(self.sight(shown_s).map(|sight| match &self.lift {
            None => sight.view,
            Some(lift) => sight.raised(lift.at(self.held(shown_s))),
        }))
    }

    /// Past the last span's end the view holds. Authored seconds.
    fn held(&self, shown_s: f64) -> f64 {
        self.authored_length_s()
            .map_or(shown_s, |end| shown_s.min(end))
    }

    fn sight(&self, shown_s: f64) -> Option<Sight> {
        let camera = self.camera.as_ref()?;
        let field_deg = camera.field_deg.as_ref().map(|f| f.at(shown_s));
        let shown_s = self.held(shown_s);
        let spans = camera.spans();
        let i = spans
            .iter()
            .rposition(|placed| placed.start_s <= shown_s && placed.lasts())
            .unwrap_or(0);
        Some(self.shot_of(&spans, i, shown_s)?.sight(field_deg))
    }

    /// Where the eye is at `shown_s`, at the latest in span `last`: at the
    /// instant the next span takes over, where this one leaves it. Before
    /// any clearance.
    pub(crate) fn eye_before(&self, last: usize, shown_s: f64) -> Option<Place> {
        let spans = self.camera.as_ref()?.spans();
        let i = spans
            .iter()
            .rposition(|placed| placed.start_s <= shown_s && placed.lasts())
            .unwrap_or(0)
            .min(last);
        Some(self.shot_of(&spans, i, shown_s)?.sight(None).view.eye)
    }

    /// What span `i` gives at an instant, blended with the one before it
    /// while it takes over.
    fn shot_of(&self, spans: &[Placed<'_>], i: usize, shown_s: f64) -> Option<Shot> {
        let clocks = self.clocks_authored(shown_s);
        let span = spans.get(i)?;
        let camera = self.camera.as_ref()?;
        // A span that lasts no time is never on the picture: the one this
        // span takes over from is the last one that is.
        let previous = camera.shown_before(i).and_then(|before| spans.get(before));
        let blend_s = camera.blend_into(i);
        Some(match (previous, blend_s) {
            (Some(before), Some(blend_s)) if shown_s < span.start_s + blend_s => {
                let handed_over = self.clocks_authored(span.start_s);
                // The way from one heading to the other, chosen where the
                // blend starts and kept: two headings that come to face
                // each other midway do not send the view the other way.
                let way = short_way(
                    shot(self, &before.span, &handed_over).heading(),
                    shot(self, &span.span, &handed_over).heading(),
                );
                let share = (shown_s - span.start_s) / blend_s;
                blend(
                    shot(self, &before.span, &clocks),
                    shot(self, &span.span, &clocks),
                    share * share * (3.0 - 2.0 * share),
                    way,
                )
            }
            _ => shot(self, &span.span, &clocks),
        })
    }

    /// The camera with each turn of `then` begun: at its span's start, from
    /// the heading the span before ends with. Read once, here.
    pub(crate) fn with_turns_begun(&self, camera: &Camera) -> Camera {
        let mut camera = camera.clone();
        let count = camera.then.as_ref().map_or(0, Vec::len);
        for i in 1..count {
            // The spans before `i` are begun: their headings can be read.
            let spans = camera.spans();
            let before = camera.shown_before(i).and_then(|before| spans.get(before));
            let (Some(before), Some(span)) = (before, spans.get(i)) else {
                break;
            };
            let start_s = span.start_s;
            let left = shot(self, &before.span, &self.clocks_authored(start_s))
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

fn shot(scene: &ResolvedScene, span: &Span<'_>, clocks: &Clocks) -> Shot {
    match span {
        Span::Pose(pose) => Shot::Free(View {
            eye: pose.eye.place_at(clocks),
            heading_deg: pose.heading_deg.at(clocks),
            pitch_deg: pose.pitch_deg.at(clocks.shown_s),
            field_deg: None,
            exact: None,
        }),
        Span::Follow(follow) => Shot::Behind(rig(scene, follow, clocks)),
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
                exact: None,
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
    let angle = atan2(across.length(), from.dot(to));
    let up = if angle > 0.0 {
        // Two opposite verticals have no one great circle: any does.
        let axis = across
            .try_normalize()
            .unwrap_or_else(|| from.any_orthonormal_vector());
        from * cos(angle * s) + axis.cross(from) * sin(angle * s)
    } else {
        from
    };
    Place {
        lon: atan2(up.y, up.x).to_degrees(),
        lat: asin(up.z.clamp(-1.0, 1.0)).to_degrees(),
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
    /// The view with its eye `metres` higher, still on what it looks at.
    fn raised(self, metres: f64) -> View {
        let view = self.view;
        if metres <= 0.0 {
            return view;
        }
        let eye = Place {
            height_m: view.eye.height_m + metres,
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
    (north * cos(h) + east * sin(h)) * cos(p) - up * sin(p)
}

fn rig(scene: &ResolvedScene, follow: &Follow, clocks: &Clocks) -> Rig {
    let t = clocks.shown_s;
    let subject = subject_at(scene, follow, clocks);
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

/// How many places a subject smoothed over `smooth_s` is averaged from:
/// enough that the window's weights, a raised cosine, are smooth at any
/// rate a film is drawn at.
const SMOOTHING_SAMPLES: u32 = 48;

/// The place the camera follows at an instant: the subject's own, or with
/// `smooth_s` its places over a window of so many authored seconds centred
/// on the instant, averaged under a raised cosine (Hann) — a continuous
/// function of the instant, as the subject's own place is. Before the
/// first picture and after the last, the subject is where its track says
/// there: a timed line holds its ends.
fn subject_at(scene: &ResolvedScene, follow: &Follow, clocks: &Clocks) -> Place {
    let Some(width) = follow.smooth_s.filter(|w| *w > 0.0) else {
        return follow.subject.place_at(clocks);
    };
    let mut sum = DVec3::ZERO;
    let mut weights = 0.0;
    for i in 1..SMOOTHING_SAMPLES {
        let u = f64::from(i) / f64::from(SMOOTHING_SAMPLES);
        let weight = 0.5 - 0.5 * cos(2.0 * std::f64::consts::PI * u);
        let at = scene.clocks_authored(clocks.shown_s + (u - 0.5) * width);
        sum += camera::ecef(follow.subject.place_at(&at)) * weight;
        weights += weight;
    }
    camera::place(sum / weights)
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
            exact: None,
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
    Some((
        atan2(e, n).to_degrees(),
        atan2(-u, hypot(e, n)).to_degrees(),
    ))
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
    let ahead = north * cos(h) + east * sin(h);
    let right = east * cos(h) - north * sin(h);
    camera::ecef(from)
        + up * metres(&offset.up_m)
        + east * metres(&offset.east_m)
        + north * metres(&offset.north_m)
        + ahead * metres(&offset.ahead_m)
        + right * metres(&offset.right_m)
}
