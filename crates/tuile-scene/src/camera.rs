// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `camera`: where the eye is (section 9). This version reads one planned
//! span, written as the camera's operator — `pose` or `follow` — and the
//! field of view beside it:
//!
//! ```yaml
//! camera:
//!   pose:                                   # an eye that stays and turns
//!     eye: { lon: 6.8872, lat: 45.8790, height_m: 4050 }
//!     heading_deg: { turn: { from_deg: 120, turns: 1, over_s: 20 } }
//!     pitch_deg: { keys: [[0, 6, pass], [10, 9, pass], [20, 11]] }
//!   field_deg: { keys: [[0, 50], [14, 45, smooth], [24, 55]] }
//! ```
//!
//! ```yaml
//! camera:
//!   follow:                                 # an eye behind a subject
//!     subject: { timed: { of: { line: [[6.208, 45.837, 494], [6.265, 45.845, 1685]] },
//!                         stops: [[0, "2026-06-21T06:30:00+02:00"],
//!                                 [1, "2026-06-21T11:00:00+02:00"]] } }
//!     heading_deg: 250
//!     pitch_deg: 21
//!     distance_m: 1030
//!     look_at: { offset: { of: subject, up_m: 210 } }   # the subject when left out
//! ```
//!
//! Every number of a pose and of `follow` is an expression on the shown
//! clock (section 4): a constant, `keys`, and for a heading `turn`. A place
//! — the eye, the subject, the point an offset starts from — is a constant
//! place, `keys` of places, or a line `timed` by stops on the scene's
//! clock. `pose` and `follow` are operator objects like any other (one key,
//! its arguments), so the camera's later forms — `look_at`, `then` with
//! spans left to a hand — take their place beside them without a second
//! encoding.
//!
//! Units and frames: a place is WGS 84, longitude and latitude in degrees
//! (east and north positive), its height in metres above the ellipsoid;
//! every number is `f64`. The heading is degrees clockwise from true north.
//! The pitch is the angle of the line of sight **below** the horizon: 0
//! looks level, 90 straight down, a negative pitch looks up into the sky.
//! The field of view is the picture's vertical angle, in degrees.

use schemars::JsonSchema;
use serde::de::VariantAccess;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::decode::{self, refuse, Result, Shape, Shaped};
use crate::document::When;
use crate::error::ErrorKind;
use crate::expr::{self, short_way, Degrees, Expr, ExprValue};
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

/// The keys a place is written with: a map holding one of them is a place,
/// not an operator.
const PLACE_KEYS: &[&str] = &["lon", "lat", "height_m", "above_ground_m"];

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

/// A longitude brought back within [-180, 180).
fn wrap_lon(lon: f64) -> f64 {
    (lon + 180.0).rem_euclid(360.0) - 180.0
}

/// Keys of places move in longitude (the short way round), latitude and
/// height, each number on its own: a line of constant bearing between two
/// keys, not the great circle. Over keys a few kilometres apart the two
/// differ by far less than a metre.
impl ExprValue for Place {
    const EXPR_FORM: &'static str = "ExprPlace";

    fn lerp(a: &Self, b: &Self, s: f64) -> Self {
        let delta = Self::delta(a, b);
        Self::shifted(a, &delta.iter().map(|d| d * s).collect::<Vec<_>>())
    }

    fn components(&self) -> Vec<(Option<usize>, f64)> {
        vec![(None, self.lon), (None, self.lat), (None, self.height_m)]
    }

    fn map_numbers(&self, f: &dyn Fn(f64) -> f64) -> Self {
        Place {
            lon: f(self.lon),
            lat: f(self.lat),
            height_m: f(self.height_m),
        }
    }

    fn delta(a: &Self, b: &Self) -> Vec<f64> {
        vec![
            short_way(a.lon, b.lon),
            b.lat - a.lat,
            b.height_m - a.height_m,
        ]
    }

    fn shifted(a: &Self, by: &[f64]) -> Self {
        let d = |i: usize| by.get(i).copied().unwrap_or(0.0);
        Place {
            lon: wrap_lon(a.lon + d(0)),
            lat: a.lat + d(1),
            height_m: a.height_m + d(2),
        }
    }
}

/// An expression of places: a map holding a place's keys is a place, an
/// object of one other key is an operator, read as every expression's.
pub(crate) fn check_place_expr(value: &Value, path: &Path) -> Result<()> {
    match value {
        Value::Object(entries)
            if entries.len() == 1 && !entries.keys().any(|k| PLACE_KEYS.contains(&k.as_str())) =>
        {
            expr::check_form(value, path)
        }
        _ => Ok(()),
    }
}

/// An operator object read where its operator is the one key: `{ timed: …
/// }` where a place is, `{ turn: … }` where a heading is. A map holding
/// the key and others is refused as no expression.
fn check_operator(value: &Value, path: &Path, operator: &str) -> Result<()> {
    match value {
        Value::Object(entries) if entries.contains_key(operator) => {
            expr::only_key(entries, path).map(|_| ())
        }
        _ => Ok(()),
    }
}

// ── A place over time ───────────────────────────────────────────────────

/// A place over time: a constant place, keys of places on the shown clock,
/// or a line timed by stops on the scene's clock.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Track {
    /// A place, or `{ keys: [[shown_s, place], …] }`.
    Expr(Expr<Place>),
    /// `{ timed: { of: { line: … }, stops: … } }`.
    Timed(Timed),
}

impl From<Place> for Track {
    fn from(place: Place) -> Self {
        Track::Expr(Expr::constant(place))
    }
}

pub(crate) fn check_track(value: &Value, path: &Path) -> Result<()> {
    check_operator(value, path, "timed")
}

impl<'de> Shaped<'de> for Track {
    const NAME: &'static str = "Track";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::MapWithKey => node.newtype_variant().map(Track::Timed),
            _ => node.newtype_variant().map(Track::Expr),
        }
    }
}

impl<'de> Deserialize<'de> for Track {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

/// The `timed` operator: a line given times by the author's stops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Timed {
    pub timed: TimedArgs,
}

/// `timed`'s arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct TimedArgs {
    /// The line travelled.
    pub of: Line,
    /// `[where, when]`: where along the line the subject is at an instant
    /// of the scene. The places never go back and the instants strictly
    /// increase; two stops at one place are a dwell, the subject standing
    /// there while the world's clock goes on. Between two stops the
    /// subject moves at a constant speed along the line; before the first
    /// and after the last it stands at their place.
    #[schemars(length(min = 1))]
    pub stops: Vec<Stop>,
}

pub(crate) const TIMED_LATER: &[(&str, &str)] = &[
    ("law", "a line timed by a law of progress, `timed.law`,"),
    ("start", "a timed line's `start`"),
    ("arrive", "a timed line's `arrive`"),
    ("between", "a law between two stops, `timed.between`,"),
    ("scale", "a timed line's `scale`"),
];

/// A line written in place: its points, each with its height.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Line {
    /// `[lon, lat, height_m]`: WGS 84 degrees and metres above the
    /// ellipsoid, at least two points.
    #[schemars(length(min = 2))]
    pub line: Vec<[f64; 3]>,
}

pub(crate) const LINE_LATER: &[(&str, &str)] =
    &[("heights", "what a line's heights are, `heights`,")];

/// A line's points: at least two, each three numbers in their ranges. A
/// point of two numbers is one draped on the ground, which this version
/// cannot do: the ground is a source, not known when the document is read.
pub(crate) fn check_line(value: &Value, path: &Path) -> Result<()> {
    let Some(points) = value.get("line") else {
        return Ok(());
    };
    let at = path.key("line");
    let Value::Array(points) = points else {
        return decode::wrong(&at, "a line: a list of [lon, lat, height_m]", points);
    };
    if points.len() < 2 {
        return decode::wrong(&at, "a line: at least two points", value);
    }
    for (i, point) in points.iter().enumerate() {
        let at = at.index(i);
        match point.as_array().map(Vec::as_slice) {
            Some([lon, lat, height]) => {
                let lon = decode::number(lon, &at.index(0))?;
                decode::within(lon, &at.index(0), -180.0, 180.0, "a longitude")?;
                let lat = decode::number(lat, &at.index(1))?;
                decode::within(lat, &at.index(1), -90.0, 90.0, "a latitude")?;
                decode::number(height, &at.index(2))?;
            }
            Some([_, _]) => {
                return refuse(
                    &at,
                    ErrorKind::NotInThisVersion {
                        what: "a point of a line without its height, draped on the ground,"
                            .to_owned(),
                    },
                )
            }
            _ => return decode::wrong(&at, "a point: [lon, lat, height_m]", point),
        }
    }
    Ok(())
}

impl Line {
    /// The points in the Earth-centred frame, metres.
    fn ecef(&self) -> Vec<glam::DVec3> {
        self.line
            .iter()
            .map(|[lon, lat, height_m]| {
                ecef(Place {
                    lon: *lon,
                    lat: *lat,
                    height_m: *height_m,
                })
            })
            .collect()
    }

    /// The distance from the first point to each, along the line: the sum
    /// of the straight segments between the points, in metres. The same
    /// segments the subject travels, so a share of the length is a share of
    /// the way.
    pub fn distances(&self) -> Vec<f64> {
        let points = self.ecef();
        let mut along = Vec::with_capacity(points.len());
        let mut total = 0.0;
        for (i, p) in points.iter().enumerate() {
            if let Some(previous) = i.checked_sub(1).and_then(|j| points.get(j)) {
                total += p.distance(*previous);
            }
            along.push(total);
        }
        along
    }

    /// The line's length, metres.
    pub fn length_m(&self) -> f64 {
        self.distances().last().copied().unwrap_or(0.0)
    }

    /// The place `metres` along the line, held at its ends.
    pub fn place_along(&self, metres: f64) -> Place {
        let points = self.ecef();
        let along = self.distances();
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return Place {
                lon: 0.0,
                lat: 0.0,
                height_m: 0.0,
            };
        };
        if points.len() < 2 {
            return place(*first);
        }
        let i = along
            .iter()
            .rposition(|d| *d <= metres)
            .unwrap_or(0)
            .min(points.len() - 2);
        let (a, b) = (points[i], points[i + 1]);
        let length = along[i + 1] - along[i];
        if metres >= along[along.len() - 1] {
            return place(*last);
        }
        let s = if length > 0.0 {
            ((metres - along[i]) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        place(a + (b - a) * s)
    }
}

/// A stop: `[where, when]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
pub struct Stop(pub Along, pub When);

/// Where along a line: a share of its length, or metres from its start.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Along {
    /// From 0, the line's start, to 1, its end.
    Share(f64),
    /// `{ along_m: … }`: metres from the start, along the line.
    Metres(AlongMetres),
}

/// `{ along_m: … }`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct AlongMetres {
    /// Metres from the line's start, along it.
    pub along_m: f64,
}

impl<'de> Shaped<'de> for Along {
    const NAME: &'static str = "Along";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::Map | Shape::MapWithKey => node.newtype_variant().map(Along::Metres),
            _ => node.newtype_variant().map(Along::Share),
        }
    }
}

impl<'de> Deserialize<'de> for Along {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

impl Along {
    fn metres(&self, length: f64) -> f64 {
        match self {
            Along::Share(share) => share * length,
            Along::Metres(AlongMetres { along_m }) => *along_m,
        }
    }
}

impl TimedArgs {
    fn check(&self, path: &Path, at_unix: Option<f64>) -> Result<()> {
        let length = self.of.length_m();
        let stops = path.key("stops");
        if self.stops.is_empty() {
            return refuse(&stops, ErrorKind::EmptyKeys);
        }
        let mut previous: Option<(f64, f64)> = None;
        for (i, Stop(along, when)) in self.stops.iter().enumerate() {
            let at = stops.index(i);
            match along {
                Along::Share(share) => decode::within(
                    *share,
                    &at.index(0),
                    0.0,
                    1.0,
                    "a share of the line's length",
                )?,
                Along::Metres(AlongMetres { along_m }) => decode::within(
                    *along_m,
                    &at.index(0).key("along_m"),
                    0.0,
                    length,
                    "metres along the line, within its length",
                )?,
            }
            let metres = along.metres(length);
            let Some(seconds) = when.seconds_after(at_unix) else {
                return refuse(&at.index(1), ErrorKind::NeedsInstant);
            };
            if let Some((previous_metres, previous_seconds)) = previous {
                if seconds <= previous_seconds {
                    return refuse(
                        &at.index(1),
                        ErrorKind::KeysOutOfOrder {
                            previous: previous_seconds,
                            time: seconds,
                        },
                    );
                }
                if metres < previous_metres {
                    return refuse(
                        &at.index(0),
                        ErrorKind::GoesBack {
                            what: "the place along a timed line",
                            previous: previous_metres,
                            value: metres,
                        },
                    );
                }
            }
            previous = Some((metres, seconds));
        }
        Ok(())
    }

    /// The metres along the line at `scene_s` seconds after `time.at`.
    pub fn metres_at(&self, scene_s: f64, at_unix: Option<f64>) -> f64 {
        let length = self.of.length_m();
        let stops: Vec<(f64, f64)> = self
            .stops
            .iter()
            .map(|Stop(along, when)| {
                (
                    when.seconds_after(at_unix).unwrap_or(0.0),
                    along.metres(length),
                )
            })
            .collect();
        match stops.as_slice() {
            [] => 0.0,
            [(t0, m0), ..] if scene_s <= *t0 => *m0,
            [.., (t1, m1)] if scene_s >= *t1 => *m1,
            _ => {
                let i = stops.iter().rposition(|(t, _)| *t <= scene_s).unwrap_or(0);
                let ((t0, m0), (t1, m1)) = (stops[i], stops[i + 1]);
                m0 + (m1 - m0) * (scene_s - t0) / (t1 - t0)
            }
        }
    }

    /// The place at `scene_s` seconds after `time.at`.
    pub fn place_at(&self, scene_s: f64, at_unix: Option<f64>) -> Place {
        self.of.place_along(self.metres_at(scene_s, at_unix))
    }
}

impl Track {
    pub(crate) fn check(&self, path: &Path, at_unix: Option<f64>) -> Result<()> {
        match self {
            Track::Expr(_) => Ok(()),
            Track::Timed(Timed { timed }) => timed.check(&path.key("timed"), at_unix),
        }
    }

    /// The place at an instant: keys on the shown clock, a timed line on
    /// the scene's.
    pub fn place_at(&self, clocks: &Clocks) -> Place {
        match self {
            Track::Expr(e) => e.at(clocks.shown_s),
            Track::Timed(Timed { timed }) => timed.place_at(clocks.scene_s, clocks.at_unix),
        }
    }
}

/// The two clocks at one instant, and the date the scene's counts from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clocks {
    /// Seconds of picture since the first one.
    pub shown_s: f64,
    /// Scene seconds after `time.at`.
    pub scene_s: f64,
    /// `time.at` as Unix seconds; `None` when it is `now`.
    pub at_unix: Option<f64>,
}

// ── Headings ────────────────────────────────────────────────────────────

/// A heading: an angle expression, or a turn.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Heading {
    /// An angle, or `{ keys: … }` of angles, each read the short way.
    Expr(Expr<Degrees>),
    /// `{ turn: … }`: a turn, which may go round more than once.
    Turn(Turn),
}

impl From<f64> for Heading {
    fn from(degrees: f64) -> Self {
        Heading::Expr(Expr::constant(Degrees(degrees)))
    }
}

pub(crate) fn check_heading(value: &Value, path: &Path) -> Result<()> {
    check_operator(value, path, "turn")
}

impl<'de> Shaped<'de> for Heading {
    const NAME: &'static str = "Heading";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::MapWithKey => node.newtype_variant().map(Heading::Turn),
            _ => node.newtype_variant().map(Heading::Expr),
        }
    }
}

impl<'de> Deserialize<'de> for Heading {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

/// The `turn` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub turn: TurnArgs,
}

/// `turn`'s arguments: where it starts from, when, and how much it turns —
/// a rate, or a number of turns over a time. A turn is a plain number of
/// degrees, never read the short way: one turn and a half is 540°.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct TurnArgs {
    /// The heading the turn starts from. An angle, or an expression the
    /// heading follows until the turn starts and turns from where it then
    /// is: one movement, never a swing back to a stated bearing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_deg: Option<Expr<Degrees>>,
    /// Shown seconds at which the turn starts; 0 when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Degrees a second, clockwise positive, for as long as the camera
    /// lasts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_deg_s: Option<f64>,
    /// Whole turns or parts of one, clockwise positive, made at a constant
    /// rate over `over_s`; the heading then holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turns: Option<f64>,
    /// The seconds `turns` take, more than zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over_s: Option<f64>,
}

/// One full turn, in degrees: the unit of `turns`, not a tuning.
const FULL_TURN_DEG: f64 = 360.0;

impl TurnArgs {
    fn check(&self, path: &Path) -> Result<()> {
        let Some(from) = &self.from_deg else {
            return refuse(
                path,
                ErrorKind::NotInThisVersion {
                    what:
                        "a turn from the heading the previous span left, `turn` without `from_deg`,"
                            .to_owned(),
                },
            );
        };
        from.within(
            &path.key("from_deg"),
            -360.0,
            360.0,
            "a heading, a full turn either way",
        )?;
        let conflict = |key: &str| {
            refuse(
                &path.key(key),
                ErrorKind::Conflict {
                    other: "rate_deg_s".to_owned(),
                },
            )
        };
        match (self.rate_deg_s, self.turns, self.over_s) {
            (Some(_), Some(_), _) => conflict("turns"),
            (Some(_), None, Some(_)) => conflict("over_s"),
            (Some(_), None, None) => Ok(()),
            (None, Some(_), Some(over)) => decode::within(
                over,
                &path.key("over_s"),
                f64::MIN_POSITIVE,
                f64::MAX,
                "a duration, more than zero",
            ),
            (None, Some(_), None) => refuse(path, ErrorKind::Missing { field: "over_s" }),
            (None, None, Some(_)) => refuse(path, ErrorKind::Missing { field: "turns" }),
            (None, None, None) => refuse(
                path,
                ErrorKind::Missing {
                    field: "rate_deg_s` or `turns",
                },
            ),
        }
    }

    fn start(&self) -> f64 {
        self.start_s.unwrap_or(0.0)
    }

    /// The heading at `t` shown seconds, unwrapped: a turn of 540° reads
    /// 540° more at its end than at its start.
    fn at(&self, t: f64) -> f64 {
        let start = self.start();
        let from = self
            .from_deg
            .as_ref()
            .map_or(0.0, |from| from.at(t.min(start)).0);
        if t < start {
            return from;
        }
        let turned = match (self.rate_deg_s, self.turns, self.over_s) {
            (Some(rate), _, _) => rate * (t - start),
            (None, Some(turns), Some(over)) => {
                FULL_TURN_DEG * turns * ((t - start) / over).min(1.0)
            }
            _ => 0.0,
        };
        from + turned
    }
}

impl Heading {
    fn check(&self, path: &Path) -> Result<()> {
        match self {
            Heading::Expr(e) => e.within(path, -360.0, 360.0, "a heading, a full turn either way"),
            Heading::Turn(Turn { turn }) => turn.check(&path.key("turn")),
        }
    }

    /// Degrees clockwise from north at `t` shown seconds. Keys are read the
    /// short way; a turn is not wrapped.
    pub fn at(&self, t: f64) -> f64 {
        match self {
            Heading::Expr(e) => e.at(t).0,
            Heading::Turn(Turn { turn }) => turn.at(t),
        }
    }
}

// ── Pose ────────────────────────────────────────────────────────────────

/// An eye and where it looks, each an expression of the shown clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Pose {
    /// Where the eye is.
    pub eye: Track,
    /// Degrees clockwise from true north, a full turn either way, or a
    /// `turn`.
    pub heading_deg: Heading,
    /// Degrees of the line of sight below the horizon: 0 level, 90 straight
    /// down, negative up.
    pub pitch_deg: Expr<f64>,
}

pub(crate) const POSE_LATER: &[(&str, &str)] = &[
    ("roll_deg", "a pose's roll, `roll_deg`,"),
    ("looks_at", "a pose that looks at a place, `looks_at`,"),
];

fn check_pitch(pitch: &Expr<f64>, path: &Path) -> Result<()> {
    pitch.within(path, -90.0, 90.0, "a pitch, from the zenith to the nadir")
}

impl Pose {
    /// A pose held still: the form of every version-0 document.
    pub fn fixed(eye: Place, heading_deg: f64, pitch_deg: f64) -> Self {
        Pose {
            eye: eye.into(),
            heading_deg: heading_deg.into(),
            pitch_deg: Expr::constant(pitch_deg),
        }
    }

    fn check(&self, path: &Path, at_unix: Option<f64>) -> Result<()> {
        self.eye.check(&path.key("eye"), at_unix)?;
        self.heading_deg.check(&path.key("heading_deg"))?;
        check_pitch(&self.pitch_deg, &path.key("pitch_deg"))
    }
}

// ── Follow ──────────────────────────────────────────────────────────────

/// The eye behind a subject, at a distance, looking down at a pitch; the
/// gaze on the subject, or on a place of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Follow {
    /// What the camera follows.
    pub subject: Track,
    /// The direction the eye looks along, degrees clockwise from north: the
    /// eye stands back from the subject against it.
    pub heading_deg: Heading,
    /// How far above the subject the eye stands, as the angle below the
    /// horizon at which it sees the subject.
    pub pitch_deg: Expr<f64>,
    /// Metres from the eye to the subject, more than zero.
    pub distance_m: Expr<f64>,
    /// Where the eye looks; the subject when left out. The eye stays where
    /// the subject, heading, pitch and distance put it: only the line of
    /// sight changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look_at: Option<Gaze>,
}

impl Follow {
    fn check(&self, path: &Path, at_unix: Option<f64>) -> Result<()> {
        self.subject.check(&path.key("subject"), at_unix)?;
        self.heading_deg.check(&path.key("heading_deg"))?;
        check_pitch(&self.pitch_deg, &path.key("pitch_deg"))?;
        self.distance_m.within(
            &path.key("distance_m"),
            f64::MIN_POSITIVE,
            f64::MAX,
            "a distance, more than zero",
        )?;
        if let Some(gaze) = &self.look_at {
            gaze.check(&path.key("look_at"), at_unix)?;
        }
        Ok(())
    }
}

/// A gaze: a place to look at, or an offset from one.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Gaze {
    /// `{ offset: … }`.
    Offset(Offset),
    /// A place over time.
    At(Track),
}

pub(crate) fn check_gaze(value: &Value, path: &Path) -> Result<()> {
    check_operator(value, path, "offset")
}

impl<'de> Shaped<'de> for Gaze {
    const NAME: &'static str = "Gaze";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::MapWithKey => node.newtype_variant().map(Gaze::Offset),
            _ => node.newtype_variant().map(Gaze::At),
        }
    }
}

impl<'de> Deserialize<'de> for Gaze {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

/// The `offset` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Offset {
    pub offset: OffsetArgs,
}

/// `offset`'s arguments: a point, and metres from it in one of two frames.
/// `east_m` and `north_m` are along the local level at the point (east and
/// true north); `ahead_m` and `right_m` are along the level too, turned to
/// the camera's heading (`ahead_m` where the eye looks, `right_m` to its
/// right). The two pairs are never mixed. `up_m` is along the vertical of
/// the ellipsoid at the point, in both. Each number left out is 0; each is
/// an expression of the shown clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct OffsetArgs {
    /// The point the offset starts from: `subject`, the subject of the
    /// `follow` it is in, or a place.
    pub of: OffsetOf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub up_m: Option<Expr<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub east_m: Option<Expr<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub north_m: Option<Expr<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead_m: Option<Expr<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_m: Option<Expr<f64>>,
}

/// The word `subject`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum Subject {
    Subject,
}

/// Where an offset starts.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum OffsetOf {
    /// The subject of the `follow` the offset is in.
    Subject(Subject),
    /// A place over time.
    At(Track),
}

impl<'de> Shaped<'de> for OffsetOf {
    const NAME: &'static str = "OffsetOf";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::String => node.newtype_variant().map(OffsetOf::Subject),
            _ => node.newtype_variant().map(OffsetOf::At),
        }
    }
}

impl<'de> Deserialize<'de> for OffsetOf {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

impl Gaze {
    fn check(&self, path: &Path, at_unix: Option<f64>) -> Result<()> {
        match self {
            Gaze::At(track) => track.check(path, at_unix),
            Gaze::Offset(Offset { offset }) => {
                let path = path.key("offset");
                if let OffsetOf::At(track) = &offset.of {
                    track.check(&path.key("of"), at_unix)?;
                }
                let written = |pair: [(&'static str, &Option<Expr<f64>>); 2]| {
                    pair.into_iter().find(|(_, e)| e.is_some()).map(|(k, _)| k)
                };
                let level = written([("east_m", &offset.east_m), ("north_m", &offset.north_m)]);
                let turned = written([("ahead_m", &offset.ahead_m), ("right_m", &offset.right_m)]);
                if let (Some(level), Some(turned)) = (level, turned) {
                    return refuse(
                        &path.key(turned),
                        ErrorKind::Conflict {
                            other: level.to_owned(),
                        },
                    );
                }
                Ok(())
            }
        }
    }
}

// ── Camera ──────────────────────────────────────────────────────────────

/// `camera`: in this version, one planned span — a pose or a follow — and
/// the field of view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Camera {
    /// The eye where the pose puts it, for the whole scene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pose: Option<Pose>,
    /// The eye behind a subject, for the whole scene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow: Option<Follow>,
    /// The picture's vertical field of view, degrees, more than 0 and less
    /// than 180, on the shown clock; the host's own when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_deg: Option<Expr<f64>>,
}

pub(crate) const CAMERA_LATER: &[(&str, &str)] = &[
    ("look_at", "a camera that looks at a place, `look_at`,"),
    ("keys", "a camera keyed over time, `keys`,"),
    ("then", "a camera in spans, `then`,"),
    ("hand", "a camera left to a hand, `hand`,"),
    ("clear", "a camera's clearance above the ground, `clear`,"),
    ("blend_s", "the blend between spans, `blend_s`,"),
];

/// The span a camera states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Span<'c> {
    Pose(&'c Pose),
    Follow(&'c Follow),
}

const FIELD_BOUND: &str = "a field of view, more than 0 and less than 180 degrees";

impl Camera {
    /// A camera held at one pose: the form of every version-0 document.
    pub fn fixed(pose: Pose) -> Self {
        Camera {
            pose: Some(pose),
            follow: None,
            field_deg: None,
        }
    }

    /// The span the camera states. A camera read or validated states one.
    pub fn span(&self) -> Option<Span<'_>> {
        match (&self.pose, &self.follow) {
            (Some(pose), _) => Some(Span::Pose(pose)),
            (None, Some(follow)) => Some(Span::Follow(follow)),
            (None, None) => None,
        }
    }

    pub(crate) fn check(&self, path: &Path, at_unix: Option<f64>) -> Result<()> {
        match (&self.pose, &self.follow) {
            (Some(_), Some(_)) => {
                return refuse(
                    &path.key("follow"),
                    ErrorKind::Conflict {
                        other: "pose".to_owned(),
                    },
                )
            }
            (None, None) => {
                return refuse(
                    path,
                    ErrorKind::Missing {
                        field: "pose` or `follow",
                    },
                )
            }
            (Some(pose), None) => pose.check(&path.key("pose"), at_unix)?,
            (None, Some(follow)) => follow.check(&path.key("follow"), at_unix)?,
        }
        if let Some(field) = &self.field_deg {
            // Open at both ends: no picture at 0°, none at 180°.
            for (x, at) in field_numbers(field, &path.key("field_deg")) {
                if x <= 0.0 || x >= 180.0 {
                    return refuse(
                        &at,
                        ErrorKind::OutOfRange {
                            value: x,
                            min: 0.0,
                            max: 180.0,
                            bound: FIELD_BOUND,
                        },
                    );
                }
            }
        }
        Ok(())
    }
}

/// Each number of a field of view, with its node.
fn field_numbers(field: &Expr<f64>, path: &Path) -> Vec<(f64, Path)> {
    match field {
        Expr::Keys(keys) => keys
            .keys()
            .iter()
            .enumerate()
            .map(|(i, k)| (*k.value(), path.key("keys").index(i).index(1)))
            .collect(),
        Expr::Constant(x) => vec![(*x, path.clone())],
    }
}

// ── The Earth's frames ──────────────────────────────────────────────────

fn geodetic(place: Place) -> tuile_core::geo::Geodetic {
    tuile_core::geo::Geodetic {
        lon: place.lon.to_radians(),
        lat: place.lat.to_radians(),
        height: place.height_m,
    }
}

/// A place in the Earth-centred frame, metres (WGS 84).
pub fn ecef(place: Place) -> glam::DVec3 {
    tuile_core::geo::geodetic_to_ecef(geodetic(place))
}

/// The place of a point of the Earth-centred frame.
pub fn place(point: glam::DVec3) -> Place {
    let g = tuile_core::geo::ecef_to_geodetic(point);
    Place {
        lon: g.lon.to_degrees(),
        lat: g.lat.to_degrees(),
        height_m: g.height,
    }
}

/// East, north and up at a place, as unit vectors of the Earth-centred
/// frame.
pub fn level(place: Place) -> (glam::DVec3, glam::DVec3, glam::DVec3) {
    let frame = tuile_core::geo::enu_frame(geodetic(place));
    (frame.x_axis, frame.y_axis, frame.z_axis)
}
