// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A time-lapse of the sky: a camera held at one place while days go by,
//! and the clock that says which instant each frame shows.
//!
//! One trajectory for every such film — on a summit turning on itself to
//! show the sky all round, or at the edge of space looking at the limb —
//! parameterised by what differs between them: where, how high, when and
//! for how long, how long the film and at what rate, which frame the camera
//! is held in, and how it moves in it.
//!
//! - **Held to the Earth** ([`CameraFrame::Earth`]): the camera stays over
//!   its place; the sun and the Moon cross its sky, rise and set over its
//!   horizon, and the terminator sweeps its ground twice a day.
//! - **Held to the stars** ([`CameraFrame::Inertial`]): the camera keeps its
//!   place and its aim in a frame that does not turn with the Earth, which
//!   turns beneath it once a sidereal day. Sunlight comes from the same
//!   side all along, so the terminator stays where it is in the picture
//!   while the ground flows through it, and the sun neither rises nor sets
//!   — only the Moon, a dozen degrees a day, moves across the stars.
//!
//! The camera's aim is a heading and a pitch over the place's horizon at
//! the first frame; it can turn on itself ([`Motion::Spin`]) and nod
//! ([`TimeLapse::pitch_swing_deg`]). Its heading, its pitch and its field
//! can also move over the shot from one value to another ([`Ends`]): a pan,
//! a tilt, a zoom, at rest at the first frame and at the last.
//!
//! Time is not on the tape — a tape is cameras — but in [`TimeLapse::clock`]:
//! the first frame's instant and the seconds of sky between two frames,
//! which a renderer lights each frame by.

use crate::Frame;
use glam::{DMat3, DVec3};
use tuile_core::geo::Geodetic;

/// Where a body stands over a place: degrees from north through east, and
/// over the horizon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    pub azimuth_deg: f64,
    pub elevation_deg: f64,
}

/// Where the sun and the Moon stand over a place at an instant (Unix
/// seconds UTC): what a tracking camera ([`Motion::Track`]) turns to. Given
/// by whoever computes ephemerides — the tape knows no astronomy.
pub trait Sky {
    fn sun(&self, utc: f64, at: Geodetic) -> Option<Seen>;
    fn moon(&self, utc: f64, at: Geodetic) -> Option<Seen>;
}

/// The Earth's rotation rate against the stars, radians a second (IERS).
pub const EARTH_ROTATION: f64 = 7.292_115_0e-5;

/// Which frame the camera is held still in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraFrame {
    Earth,
    Inertial,
}

/// How the camera moves in its frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Motion {
    /// Its aim held.
    Held,
    /// Turning on itself about the vertical, this many whole turns over the
    /// film, clockwise seen from above.
    Spin { turns: f64 },
    /// Turned to the sun while it is up and through twilight, to the Moon
    /// when the sun is down and the Moon up, and raised to keep the one it
    /// follows in the picture with the ground under it: every day's
    /// sunrise and sunset, every night's moonrise and moonset, in frame.
    /// Its heading and pitch are eased over [`TRACK_EASE_S`] seconds of
    /// film, so that the turn from the set sun to the risen Moon is a pan.
    Track,
}

/// How long, in seconds of film, a tracking camera takes to settle on a
/// new aim.
pub const TRACK_EASE_S: f64 = 0.15;

/// Where the heading, the pitch and the field end when they move over the
/// shot (`heading=a..b`, `pitch=a..b`, `fov=a..b`, each with an optional
/// window `@t0..t1`): `None`, the value held.
///
/// Each moves from the [`TimeLapse`]'s value to its [`Ramp::end`] along one
/// law, [`TimeLapse::ramp`]: the smooth step `3u² − 2u³` of the progress
/// `u` through the ramp's window, which starts and ends at rest (its speed
/// `6u(1 − u)` is zero at both ends) and is fastest halfway. Before the
/// window the value is exactly `a`, after it exactly `b`; with no window
/// the window is the whole shot, from the first frame to the last.
///
/// The window belongs to its ramp (`fov=24..5.9@4..20.5`), not to the tape:
/// one ramp reads whole without a second key, and the moves of one shot
/// need not share their seconds — a pan can end before a zoom starts.
///
/// - The heading and the pitch move by that step in degrees. The heading
///   moves as written: `350..370` turns twenty degrees clockwise,
///   `350..10` three hundred and forty anticlockwise.
/// - The field moves by that step in focal length, geometrically: the
///   magnification `1 / tan(fov / 2)` is multiplied by the same factor for
///   each equal step of the law. What the eye reads of a zoom is how much
///   bigger the subject grows, a ratio; a field moved linearly in degrees
///   would magnify slowly at the wide end and race at the long end, the
///   last few degrees of a close-up quadrupling the subject.
///
/// A range does not share its axis with another motion: `heading=a..b`
/// with `spin`, `pitch=a..b` with `swing`, and any range with
/// `track=sun-moon` (which aims the camera and sizes its pitch by the
/// field) are refused by [`TimeLapse::parse`], rather than one of the two
/// silently winning or the two being summed.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ends {
    pub heading_deg: Option<Ramp>,
    pub pitch_deg: Option<Ramp>,
    pub fovy_deg: Option<Ramp>,
}

/// Where one value ends, and the seconds of film it moves in ([`Ends`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ramp {
    /// The value at the window's end and after it.
    pub end: f64,
    /// From and to, seconds of film from the first frame; `None`: the whole
    /// shot.
    pub window_s: Option<(f64, f64)>,
}

/// A time-lapse of the sky. See the module.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeLapse {
    /// The place, degrees, and the camera's height over the ellipsoid,
    /// metres.
    pub lon_deg: f64,
    pub lat_deg: f64,
    pub height_m: f64,
    /// The first frame's instant, Unix seconds UTC.
    pub start_utc: f64,
    /// Seconds of sky the film spans, from its first frame to past its
    /// last.
    pub duration_s: f64,
    /// Seconds of film, and frames a second.
    pub length_s: f64,
    pub fps: u32,
    pub frame: CameraFrame,
    pub motion: Motion,
    /// The aim at the first frame: degrees clockwise from north, and over
    /// the horizon (negative: down).
    pub heading_deg: f64,
    pub pitch_deg: f64,
    /// A slow nod about that pitch, degrees either way, and its period in
    /// seconds of film. Zero: none.
    pub pitch_swing_deg: f64,
    pub pitch_period_s: f64,
    /// The vertical field of view, degrees (at the first frame, when it
    /// moves).
    pub fovy_deg: f64,
    /// Where the heading, the pitch and the field end, when they move.
    pub ends: Ends,
}

pub use crate::Clock;

impl TimeLapse {
    /// How many frames the film has.
    pub fn frames(&self) -> u32 {
        (self.length_s * f64::from(self.fps)).round().max(1.0) as u32
    }

    pub fn clock(&self) -> Clock {
        Clock {
            start_utc: self.start_utc,
            seconds_per_frame: self.duration_s / f64::from(self.frames()),
        }
    }

    /// How far along a ramp moving in `window_s` (seconds of film; `None`:
    /// the whole shot) frame `frame` (from 1) is: 0 up to the window's
    /// start, 1 from its end, and between them the smooth step `3u² − 2u³`
    /// of the progress `u` through it — at rest at both ends ([`Ends`]).
    pub fn ramp(&self, frame: u32, window_s: Option<(f64, f64)>) -> f64 {
        let fps = f64::from(self.fps.max(1));
        let (from, to) =
            window_s.unwrap_or((0.0, f64::from(self.frames().saturating_sub(1)) / fps));
        if to <= from {
            return 0.0;
        }
        let seconds = f64::from(frame.saturating_sub(1)) / fps;
        let u = ((seconds - from) / (to - from)).clamp(0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    }

    /// Frame `frame`'s value of a quantity at `start` that moves along
    /// `ramp`, mixed by `mix(start, end, s)` for the law's `s` in (0, 1):
    /// exactly `start` before the window, exactly the end after it.
    fn ramped(
        &self,
        frame: u32,
        start: f64,
        ramp: Option<Ramp>,
        mix: fn(f64, f64, f64) -> f64,
    ) -> f64 {
        let Some(ramp) = ramp else {
            return start;
        };
        match self.ramp(frame, ramp.window_s) {
            s if s <= 0.0 => start,
            s if s >= 1.0 => ramp.end,
            s => mix(start, ramp.end, s),
        }
    }

    /// Frame `frame`'s heading before any spin, degrees.
    pub fn heading_at(&self, frame: u32) -> f64 {
        self.ramped(frame, self.heading_deg, self.ends.heading_deg, lerp)
    }

    /// Frame `frame`'s pitch before any swing, degrees.
    pub fn pitch_at(&self, frame: u32) -> f64 {
        self.ramped(frame, self.pitch_deg, self.ends.pitch_deg, lerp)
    }

    /// Frame `frame`'s vertical field of view, degrees: its magnification
    /// moved geometrically ([`Ends`]).
    pub fn fovy_at(&self, frame: u32) -> f64 {
        self.ramped(frame, self.fovy_deg, self.ends.fovy_deg, |a, b, s| {
            let half = |deg: f64| libm::tan(deg.to_radians() / 2.0);
            2.0 * libm::atan(libm::pow(half(a), 1.0 - s) * libm::pow(half(b), s)).to_degrees()
        })
    }

    /// The camera of frame `frame`, from 1, for a camera that is not
    /// tracking ([`Motion::Held`] or [`Motion::Spin`]); a tracking one is
    /// aimed by [`TimeLapse::cameras`].
    pub fn camera(&self, frame: u32) -> Frame {
        let (heading, pitch) = self.aim(frame, None);
        self.camera_aimed(frame, heading, pitch)
    }

    /// The cameras of every frame, in order — a tracking camera's aim
    /// taken from `sky` and eased from frame to frame ([`TRACK_EASE_S`]).
    /// A tracking camera with no sky is refused.
    pub fn cameras(&self, sky: Option<&dyn Sky>) -> Result<Vec<Frame>, String> {
        let frames = self.frames();
        if self.motion != Motion::Track {
            return Ok((1..=frames).map(|f| self.camera(f)).collect());
        }
        let sky = sky.ok_or("a camera tracking the sun and the Moon wants their ephemerides")?;
        let k = 1.0 - (-1.0 / (TRACK_EASE_S * f64::from(self.fps.max(1)))).exp();
        let mut eased: Option<(f64, f64)> = None;
        Ok((1..=frames)
            .map(|f| {
                let (h, p) = self.aim(f, Some(sky));
                let (eh, ep) = match eased {
                    None => (h, p),
                    Some((eh, ep)) => {
                        // The short way round.
                        let turn = (h - eh + std::f64::consts::PI)
                            .rem_euclid(std::f64::consts::TAU)
                            - std::f64::consts::PI;
                        (eh + turn * k, ep + (p - ep) * k)
                    }
                };
                eased = Some((eh, ep));
                self.camera_aimed(f, eh, ep)
            })
            .collect())
    }

    /// Frame `frame`'s heading and pitch, radians, before any easing.
    pub fn aim(&self, frame: u32, sky: Option<&dyn Sky>) -> (f64, f64) {
        let n = f64::from(frame.saturating_sub(1));
        let along = n / f64::from(self.frames());
        let seconds = n / f64::from(self.fps.max(1));
        let swing = if self.pitch_swing_deg != 0.0 && self.pitch_period_s > 0.0 {
            self.pitch_swing_deg * libm::sin(std::f64::consts::TAU * seconds / self.pitch_period_s)
        } else {
            0.0
        };
        let (heading, pitch) = (self.heading_at(frame), self.pitch_at(frame));
        match self.motion {
            Motion::Held => (heading.to_radians(), (pitch + swing).to_radians()),
            Motion::Spin { turns } => (
                heading.to_radians() + std::f64::consts::TAU * turns * along,
                (pitch + swing).to_radians(),
            ),
            Motion::Track => match sky {
                Some(sky) => self.tracked(frame, swing, sky),
                None => (heading.to_radians(), (pitch + swing).to_radians()),
            },
        }
    }

    /// Where a tracking camera turns at frame `frame`: see [`Motion::Track`].
    fn tracked(&self, frame: u32, swing: f64, sky: &dyn Sky) -> (f64, f64) {
        let place = Geodetic {
            lon: self.lon_deg.to_radians(),
            lat: self.lat_deg.to_radians(),
            height: self.height_m,
        };
        let t = self.clock().instant(frame);
        let step = |a: f64, b: f64, x: f64| {
            let u = ((x - a) / (b - a)).clamp(0.0, 1.0);
            u * u * (3.0 - 2.0 * u)
        };
        let sun = sky.sun(t, place);
        let moon = sky.moon(t, place);
        let (Some(sun), Some(moon)) = (sun, moon) else {
            return (self.heading_deg.to_radians(), self.pitch_deg.to_radians());
        };
        // The sun's weight: whole while it is up and through civil twilight.
        let w = step(-9.0, -3.0, sun.elevation_deg);
        let m = step(-4.0, 1.0, moon.elevation_deg) * (1.0 - w);
        let towards =
            |az: f64| glam::DVec2::new(libm::sin(az.to_radians()), libm::cos(az.to_radians()));
        let mut dir = towards(sun.azimuth_deg) * w + towards(moon.azimuth_deg) * m;
        let rest = 1.0 - w - m;
        dir += towards(sun.azimuth_deg) * rest;
        let heading = libm::atan2(dir.x, dir.y);
        let elevation = sun.elevation_deg * (w + rest) + moon.elevation_deg * m;
        // The body ten degrees under the picture's top edge, never under the
        // base pitch, and never so high that the horizon — the geometric
        // one, dipped by the camera's height — rises out of the picture's
        // lower tenth: the ground always in the picture, and a Moon high in
        // a winter night (60° over the Pyrenees) still in it with it.
        let half = self.fovy_deg / 2.0;
        let radius = 6_371_000.0;
        let dip = libm::acos(radius / (radius + self.height_m.max(0.0))).to_degrees();
        let highest = (half - dip - 0.1 * self.fovy_deg).max(self.pitch_deg);
        let pitch = (elevation - half + 10.0).clamp(self.pitch_deg, highest) + swing;
        (heading, pitch.to_radians())
    }

    /// The camera of frame `frame` aimed at `heading` and `pitch`, radians.
    fn camera_aimed(&self, frame: u32, heading: f64, pitch: f64) -> Frame {
        // Built as every globe camera is: over its place, its heading from
        // north, its pitch under the horizon.
        let camera = tuile_camera::GlobeCamera::from_geodetic(
            self.lat_deg.to_radians(),
            self.lon_deg.to_radians(),
            self.height_m,
            heading,
            -pitch,
            self.fovy_at(frame).to_radians(),
        );
        let n = f64::from(frame.saturating_sub(1));
        // Held to the stars: everything turned back by as much as the Earth
        // has turned since the first frame.
        let turn = match self.frame {
            CameraFrame::Earth => DMat3::IDENTITY,
            CameraFrame::Inertial => {
                rotation_z(-EARTH_ROTATION * n * self.clock().seconds_per_frame)
            }
        };
        Frame {
            position: (turn * camera.position).to_array(),
            direction: (turn * camera.direction).normalize().to_array(),
            up: (turn * camera.up).normalize().to_array(),
            fovy: camera.fovy,
        }
    }

    /// From `key=value` words: `place=<lon>,<lat>` (degrees), `height=<m>`,
    /// `start=<ISO 8601 UTC>`, `days=<d>` or `hours=<h>`, `length=<s>`,
    /// `fps=<n>`, `frame=earth|inertial`, `spin=<turns>` or `track=sun-moon`
    /// (none: held),
    /// `heading=<deg>`, `pitch=<deg>`, `swing=<deg>,<period s>`,
    /// `fov=<deg>` (vertical). `heading`, `pitch` and `fov` also take a
    /// range `<a>..<b>`: the value moves from `a` at the first frame to `b`
    /// at the last, or, with a window `<a>..<b>@<t0>..<t1>`, from `t0` to
    /// `t1` seconds of film, held before and after ([`Ends`]). What is not
    /// given is [`TimeLapse::default`]'s.
    pub fn parse(words: &[String]) -> Result<Self, String> {
        let mut t = Self::default();
        for word in words {
            let (key, value) = word
                .split_once('=')
                .ok_or_else(|| format!("{word}: a time-lapse takes key=value words"))?;
            let number = |v: &str| -> Result<f64, String> {
                v.parse::<f64>()
                    .ok()
                    .filter(|x| x.is_finite())
                    .ok_or_else(|| format!("{key}: not a number: {v}"))
            };
            let pair = |v: &str| -> Result<(f64, f64), String> {
                let (a, b) = v
                    .split_once(',')
                    .ok_or_else(|| format!("{key}: two numbers, a comma between"))?;
                Ok((number(a)?, number(b)?))
            };
            // A value, or a range `a..b[@t0..t1]`: its start and its ramp.
            let value_or_range = |v: &str| -> Result<(f64, Option<Ramp>), String> {
                let range = || format!("{key}: a value or a range a..b[@t0..t1], not {v}");
                let two = |text: &str| -> Result<(f64, f64), String> {
                    let (a, b) = text.split_once("..").ok_or_else(range)?;
                    Ok((
                        number(a).map_err(|_| range())?,
                        number(b).map_err(|_| range())?,
                    ))
                };
                let (values, window) = match v.split_once('@') {
                    None => (v, None),
                    Some((values, window)) => (values, Some(two(window)?)),
                };
                if !values.contains("..") {
                    return match window {
                        None => Ok((number(values)?, None)),
                        Some(_) => Err(range()),
                    };
                }
                let (a, end) = two(values)?;
                Ok((
                    a,
                    Some(Ramp {
                        end,
                        window_s: window,
                    }),
                ))
            };
            match key {
                "place" => (t.lon_deg, t.lat_deg) = pair(value)?,
                "height" => t.height_m = number(value)?,
                "start" => {
                    t.start_utc =
                        parse_utc(value).ok_or_else(|| format!("start: not an instant: {value}"))?
                }
                "days" => t.duration_s = number(value)? * 86_400.0,
                "hours" => t.duration_s = number(value)? * 3_600.0,
                "length" => t.length_s = number(value)?,
                "fps" => t.fps = number(value)? as u32,
                "frame" => {
                    t.frame = match value {
                        "earth" => CameraFrame::Earth,
                        "inertial" => CameraFrame::Inertial,
                        _ => return Err(format!("frame: earth or inertial, not {value}")),
                    }
                }
                "spin" => {
                    t.motion = Motion::Spin {
                        turns: number(value)?,
                    }
                }
                "track" => match value {
                    "sun-moon" => t.motion = Motion::Track,
                    _ => return Err(format!("track: sun-moon, not {value}")),
                },
                "heading" => (t.heading_deg, t.ends.heading_deg) = value_or_range(value)?,
                "pitch" => (t.pitch_deg, t.ends.pitch_deg) = value_or_range(value)?,
                "swing" => (t.pitch_swing_deg, t.pitch_period_s) = pair(value)?,
                "fov" => (t.fovy_deg, t.ends.fovy_deg) = value_or_range(value)?,
                _ => return Err(format!("{key}: not a time-lapse parameter")),
            }
        }
        if t.fps == 0 || t.length_s <= 0.0 || t.duration_s <= 0.0 {
            return Err("a time-lapse wants fps, length and a duration over zero".into());
        }
        for fov in std::iter::once(t.fovy_deg).chain(t.ends.fovy_deg.map(|r| r.end)) {
            if !(1.0..=170.0).contains(&fov) {
                return Err(format!("fov: {fov} is not a field of view"));
            }
        }
        t.refuse_shared_axes()?;
        t.refuse_windows_outside_the_shot()?;
        Ok(t)
    }
}

/// `a + (b − a)·s`, from `a` at 0 to `b` at 1.
fn lerp(a: f64, b: f64, s: f64) -> f64 {
    a + (b - a) * s
}

impl TimeLapse {
    /// A window reversed, empty, or reaching outside the shot's seconds is
    /// refused, its key named.
    fn refuse_windows_outside_the_shot(&self) -> Result<(), String> {
        let ramps = [
            ("heading", self.ends.heading_deg),
            ("pitch", self.ends.pitch_deg),
            ("fov", self.ends.fovy_deg),
        ];
        for (key, ramp) in ramps {
            let Some((from, to)) = ramp.and_then(|r| r.window_s) else {
                continue;
            };
            if from >= to {
                return Err(format!(
                    "{key}: the window {from}..{to} s is reversed or empty"
                ));
            }
            if from < 0.0 || to > self.length_s {
                return Err(format!(
                    "{key}: the window {from}..{to} s is outside the shot's 0..{} s",
                    self.length_s
                ));
            }
        }
        Ok(())
    }

    /// A range that would share its axis with another motion is refused
    /// ([`Ends`]).
    fn refuse_shared_axes(&self) -> Result<(), String> {
        let ends = self.ends;
        if ends.heading_deg.is_some() && matches!(self.motion, Motion::Spin { .. }) {
            return Err(
                "heading: a range a..b turns the heading, and so does spin; give one".into(),
            );
        }
        if ends.pitch_deg.is_some() && self.pitch_swing_deg != 0.0 {
            return Err("pitch: a range a..b moves the pitch, and so does swing; give one".into());
        }
        if self.motion == Motion::Track {
            let ranged = [
                ("heading", ends.heading_deg),
                ("pitch", ends.pitch_deg),
                ("fov", ends.fovy_deg),
            ];
            if let Some((key, _)) = ranged.iter().find(|(_, end)| end.is_some()) {
                return Err(format!(
                    "{key}: track=sun-moon aims the camera by itself; a range a..b is refused with it"
                ));
            }
        }
        Ok(())
    }
}

impl Default for TimeLapse {
    /// Two minutes at sixty frames a second of a day, from a summit of the
    /// Pyrenees (the Pic du Midi de Bigorre, 2 877 m), a kilometre over it,
    /// held to the Earth, looking south a little over the horizon.
    fn default() -> Self {
        Self {
            lon_deg: 0.1423,
            lat_deg: 42.9364,
            height_m: 4_000.0,
            start_utc: 0.0,
            duration_s: 86_400.0,
            length_s: 120.0,
            fps: 60,
            frame: CameraFrame::Earth,
            motion: Motion::Held,
            heading_deg: 180.0,
            pitch_deg: 5.0,
            pitch_swing_deg: 0.0,
            pitch_period_s: 0.0,
            fovy_deg: 60.0,
            ends: Ends::default(),
        }
    }
}

/// Unix seconds of an ISO 8601 UTC instant — `YYYY-MM-DD`, then optionally
/// `THH:MM` and `:SS`, then optionally `Z` — or of a plain number of
/// seconds. `None` for anything else.
pub fn parse_utc(text: &str) -> Option<f64> {
    if let Ok(seconds) = text.parse::<f64>() {
        return seconds.is_finite().then_some(seconds);
    }
    let text = text.strip_suffix('Z').unwrap_or(text);
    let at = ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"]
        .iter()
        .find_map(|f| chrono::NaiveDateTime::parse_from_str(text, f).ok())
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
        })?;
    let utc = at.and_utc();
    Some(utc.timestamp() as f64 + f64::from(utc.timestamp_subsec_nanos()) * 1e-9)
}

/// The eye of `camera` as a vector.
pub fn eye(camera: &Frame) -> DVec3 {
    DVec3::from_array(camera.position)
}

/// A turn about the Earth's axis, by libm's sine and cosine: the same matrix,
/// to the bit, on every target. The system libraries differ in the last place
/// for some angles, and a tape is compared byte for byte.
fn rotation_z(angle: f64) -> DMat3 {
    let (sin, cos) = (libm::sin(angle), libm::cos(angle));
    DMat3::from_cols(
        glam::DVec3::new(cos, sin, 0.0),
        glam::DVec3::new(-sin, cos, 0.0),
        glam::DVec3::Z,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_core::geo::{ecef_to_geodetic, enu_frame};

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn an_instant_is_read_as_utc() {
        assert_eq!(parse_utc("1970-01-01"), Some(0.0));
        assert_eq!(parse_utc("2026-10-26T04:11Z"), Some(1_792_987_860.0));
        assert_eq!(parse_utc("2026-10-26T04:11:30"), Some(1_792_987_890.0));
        assert_eq!(parse_utc("12.5"), Some(12.5));
        assert_eq!(parse_utc("2026-13-01"), None);
        let clock = Clock::parse("2026-10-19T00:00Z,168").expect("a clock");
        assert_eq!(clock.instant(1), parse_utc("2026-10-19").unwrap());
        assert_eq!(clock.instant(2) - clock.instant(1), 168.0);
        assert_eq!(Clock::parse(&clock.to_arg()), Ok(clock));
    }

    #[test]
    fn fourteen_days_in_two_minutes_at_sixty_a_second() {
        let t = TimeLapse::parse(&words("start=2026-10-19 days=14 length=120 fps=60")).unwrap();
        assert_eq!(t.frames(), 7200);
        assert_eq!(t.clock().seconds_per_frame, 168.0);
        // The last frame shows the last 168 s of the fourteenth day.
        assert_eq!(
            t.clock().instant(7200) + 168.0 - t.start_utc,
            14.0 * 86_400.0
        );
    }

    #[test]
    fn held_to_the_earth_the_camera_stays_over_its_place_and_turns_on_itself() {
        let t = TimeLapse::parse(&words(
            "place=0.14,42.94 height=4000 days=14 spin=10 pitch=8 swing=10,30 fov=70",
        ))
        .unwrap();
        let first = t.camera(1);
        for frame in [1, 360, 361, 4000, 7200] {
            let c = t.camera(frame);
            let g = ecef_to_geodetic(eye(&c));
            assert!((g.height - 4000.0).abs() < 1e-3);
            assert!((g.lon.to_degrees() - 0.14).abs() < 1e-9);
            assert_eq!(c.position, first.position);
            // Upright: the camera's up in the vertical plane of its aim.
            let up = enu_frame(g).z_axis;
            let d = DVec3::from_array(c.direction);
            let u = DVec3::from_array(c.up);
            assert!(u.dot(d).abs() < 1e-12 && u.dot(up) > 0.0);
            assert!(d.cross(up).dot(u).abs() < 1e-12);
        }
        // Ten turns over 7 200 frames: one in 720, a half turn at 361.
        let heading = |frame: u32| {
            let g = ecef_to_geodetic(eye(&t.camera(frame)));
            let enu = enu_frame(g);
            let d = DVec3::from_array(t.camera(frame).direction);
            d.dot(enu.x_axis).atan2(d.dot(enu.y_axis)).to_degrees()
        };
        assert!((heading(1) - 180.0).abs() < 1e-9);
        assert!(heading(361).abs() < 1e-6, "{}", heading(361));
    }

    #[test]
    fn held_to_the_stars_the_earth_turns_beneath_once_a_sidereal_day() {
        let t = TimeLapse::parse(&words(
            "height=70000 days=7 length=120 fps=60 frame=inertial",
        ))
        .unwrap();
        let a = eye(&t.camera(1));
        let b = eye(&t.camera(2));
        // 84 s of sky a frame: the camera moves west over the ground by the
        // Earth's turn in that time.
        let dlon = ecef_to_geodetic(b).lon - ecef_to_geodetic(a).lon;
        assert!((dlon + EARTH_ROTATION * 84.0).abs() < 1e-12, "{dlon}");
        assert!((ecef_to_geodetic(b).height - 70_000.0).abs() < 1e-3);
        // A sidereal day later, the same place over the Earth.
        let sidereal = std::f64::consts::TAU / EARTH_ROTATION;
        let frames = (sidereal / t.clock().seconds_per_frame).round() as u32;
        let back = eye(&t.camera(1 + frames));
        assert!(back.distance(a) < 0.02 * sidereal / 84.0 * 7.0e3);
    }

    #[test]
    fn heading_pitch_and_field_take_a_range() {
        let t = TimeLapse::parse(&words("heading=200..230 pitch=-5..-12 fov=60..20")).unwrap();
        assert_eq!(
            (t.heading_deg, t.pitch_deg, t.fovy_deg),
            (200.0, -5.0, 60.0)
        );
        assert_eq!(
            t.ends,
            Ends {
                heading_deg: Some(Ramp {
                    end: 230.0,
                    window_s: None
                }),
                pitch_deg: Some(Ramp {
                    end: -12.0,
                    window_s: None
                }),
                fovy_deg: Some(Ramp {
                    end: 20.0,
                    window_s: None
                }),
            }
        );
        // One value means what it always meant: held.
        let held = TimeLapse::parse(&words("heading=200 pitch=-5 fov=60")).unwrap();
        assert_eq!(held.ends, Ends::default());
        // A bad range is refused, its key named.
        for (text, key) in [
            ("fov=60..x", "fov:"),
            ("pitch=1..2..3", "pitch:"),
            ("heading=..30", "heading:"),
            ("fov=60..200", "fov:"),
            ("fov=0.5..30", "fov:"),
            ("fov=24..5.9@4", "fov:"),
            ("fov=24@4..20", "fov:"),
            ("pitch=-5..-2@a..3", "pitch:"),
            ("length=10 fov=24..5.9@6..4", "fov:"),
            ("length=10 fov=24..5.9@4..4", "fov:"),
            ("length=10 pitch=-5..-2@4..10.5", "pitch:"),
            ("length=10 heading=1..2@-1..3", "heading:"),
        ] {
            let e = TimeLapse::parse(&words(text)).expect_err(text);
            assert!(e.starts_with(key), "{text}: {e}");
        }
    }

    #[test]
    fn a_range_never_shares_its_axis_with_another_motion() {
        for (text, key, other) in [
            ("heading=10..40 spin=0.1", "heading:", "spin"),
            ("pitch=-2..-9 swing=5,10", "pitch:", "swing"),
            ("track=sun-moon heading=10..40", "heading:", "track"),
            ("track=sun-moon pitch=-2..-9", "pitch:", "track"),
            ("fov=50..30 track=sun-moon", "fov:", "track"),
        ] {
            let e = TimeLapse::parse(&words(text)).expect_err(text);
            assert!(e.starts_with(key) && e.contains(other), "{text}: {e}");
        }
        // On other axes they go together.
        TimeLapse::parse(&words("pitch=-2..-9 spin=0.1 fov=50..30")).unwrap();
        TimeLapse::parse(&words("heading=10..40 swing=5,10")).unwrap();
    }

    /// Heading and pitch, degrees, of a camera over its place.
    fn aim_of(c: &Frame) -> (f64, f64) {
        let enu = enu_frame(ecef_to_geodetic(eye(c)));
        let d = DVec3::from_array(c.direction);
        (
            d.dot(enu.x_axis)
                .atan2(d.dot(enu.y_axis))
                .to_degrees()
                .rem_euclid(360.0),
            d.dot(enu.z_axis).asin().to_degrees(),
        )
    }

    #[test]
    fn a_range_moves_from_its_start_to_its_end_at_rest_at_both() {
        // 61 frames: the 31st is halfway.
        let t = TimeLapse::parse(&words(
            "hours=1 length=6.1 fps=10 heading=200..230 pitch=-5..-12 fov=60..20",
        ))
        .unwrap();
        assert_eq!(t.frames(), 61);
        let cameras = t.cameras(None).unwrap();
        let heading: Vec<f64> = cameras.iter().map(|c| aim_of(c).0).collect();
        let pitch: Vec<f64> = cameras.iter().map(|c| aim_of(c).1).collect();
        let fov: Vec<f64> = cameras.iter().map(|c| c.fovy.to_degrees()).collect();
        let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(close(heading[0], 200.0) && close(heading[30], 215.0) && close(heading[60], 230.0));
        assert!(close(pitch[0], -5.0) && close(pitch[30], -8.5) && close(pitch[60], -12.0));
        // The field halfway in magnification: the focal length's geometric
        // mean, not the mean of the degrees (40).
        let half = |deg: f64| (deg.to_radians() / 2.0).tan();
        let middle = 2.0 * (half(60.0) * half(20.0)).sqrt().atan().to_degrees();
        assert!(close(fov[0], 60.0) && close(fov[30], middle) && close(fov[60], 20.0));
        assert!((middle - 40.0).abs() > 4.0, "{middle}");
        // Magnification, steps of its logarithm; heading and pitch, steps
        // in degrees. Each one way, at rest at both ends, fastest halfway.
        let zoom: Vec<f64> = fov.iter().map(|&f| -half(f).ln()).collect();
        for (name, values) in [("heading", &heading), ("pitch", &pitch), ("fov", &zoom)] {
            let steps: Vec<f64> = values.windows(2).map(|w| w[1] - w[0]).collect();
            let sign = (values[60] - values[0]).signum();
            assert!(steps.iter().all(|s| s * sign > 0.0), "{name}: not one way");
            let mean = (values[60] - values[0]).abs() / 60.0;
            let (first, last) = (steps[0].abs(), steps[59].abs());
            assert!(
                first < 0.1 * mean && last < 0.1 * mean,
                "{name}: {first} {last} {mean}"
            );
            let fastest = steps.iter().map(|s| s.abs()).fold(0.0, f64::max);
            assert!(
                (fastest - 1.5 * mean).abs() < 0.01 * mean,
                "{name}: {fastest} {mean}"
            );
        }
        // The magnification at a steady rate: equal steps of the law, equal
        // ratios of focal length.
        for f in 1..=61 {
            let s = t.ramp(f, None);
            assert!((zoom[f as usize - 1] - (zoom[0] + (zoom[60] - zoom[0]) * s)).abs() < 1e-9);
        }
    }

    /// The Pilat shot's line: wide for 4 s, the move from 4 s to 20.5 s,
    /// the end framing held to the last frame.
    const PILAT: &str = "place=-1.2070,44.5975 height=143 start=2026-06-16T17:48Z hours=3.85 length=39.8 fps=30 heading=307 pitch=-5..-2.65@4..20.5 fov=24..5.9@4..20.5";

    #[test]
    fn a_window_holds_the_start_before_it_and_the_end_after_it() {
        let t = TimeLapse::parse(&words(PILAT)).unwrap();
        let window = Some((4.0, 20.5));
        assert_eq!(t.ends.pitch_deg.unwrap().window_s, window);
        assert_eq!(t.ends.fovy_deg.unwrap().window_s, window);
        assert_eq!(t.frames(), 1194);
        // Frame f is (f − 1) / 30 s in: 4 s is frame 121, 20.5 s frame 616.
        let (start, end) = (121, 616);
        for f in (1..=start).chain(end..=t.frames()) {
            let (pitch, fov) = (t.pitch_at(f), t.fovy_at(f));
            if f <= start {
                assert_eq!((pitch, fov), (-5.0, 24.0), "frame {f}");
            } else {
                assert_eq!((pitch, fov), (-2.65, 5.9), "frame {f}");
            }
        }
        // Within it: one way, at rest at both ends, fastest halfway.
        let zoom = |f: u32| -(t.fovy_at(f).to_radians() / 2.0).tan().ln();
        let pitch = |f: u32| t.pitch_at(f);
        let series: [(&str, &dyn Fn(u32) -> f64); 2] = [("pitch", &pitch), ("fov", &zoom)];
        for (name, value) in series {
            let steps: Vec<f64> = (start..end).map(|f| value(f + 1) - value(f)).collect();
            let sign = (value(end) - value(start)).signum();
            assert!(steps.iter().all(|s| s * sign > 0.0), "{name}: not one way");
            let mean = (value(end) - value(start)).abs() / steps.len() as f64;
            let (first, last) = (steps[0].abs(), steps[steps.len() - 1].abs());
            assert!(
                first < 0.01 * mean && last < 0.01 * mean,
                "{name}: {first} {last} {mean}"
            );
        }
        // The cameras carry it: the field of frame 1 and of the last.
        let cameras = t.cameras(None).unwrap();
        assert!((cameras[0].fovy.to_degrees() - 24.0).abs() < 1e-9);
        assert!((cameras[1193].fovy.to_degrees() - 5.9).abs() < 1e-9);
        let (heading, pitch) = aim_of(&cameras[1193]);
        assert!((heading - 307.0).abs() < 1e-6 && (pitch + 2.65).abs() < 1e-6);
    }

    /// The tapes of today's arguments, written as before ranges existed
    /// (by main's `tuile-film-timelapse`, at 13443525, whose tape crate and
    /// its dependencies are main's at 0a4a37a3): a tape written from them
    /// now carries the same messages, byte for byte — every topic, instant
    /// and payload. Compared as tapes are ([`crate::messages`]), not as
    /// files: the container writes its summary in a hash map's order, which
    /// changes from one run of the same program to the next.
    ///
    /// The same bytes on every target: a camera's sines and cosines are
    /// libm's, not the platform's, whose last place differs between systems
    /// for some angles. `spin` and `swing-inertial` were written again when
    /// that was made so — the ones recorded before carried one Linux
    /// library's last places in 14 and 4 of their messages, a unit in the
    /// last digit of a direction, which no other target gives; `held` did
    /// not move.
    #[test]
    fn a_tape_of_todays_arguments_is_byte_for_byte_the_same() {
        for (name, text) in GOLDEN_TAPES {
            let t = TimeLapse::parse(&words(text)).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("t.mcap");
            let mut tape = crate::Tape::recording(&path).unwrap();
            tape.set_clock(t.clock()).unwrap();
            for camera in t.cameras(None).unwrap() {
                tape.push(camera);
            }
            tape.finish().unwrap();
            let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/timelapse")
                .join(format!("{name}.mcap"));
            let written = crate::messages(&path).unwrap();
            let golden = crate::messages(&fixture).unwrap_or_else(|e| panic!("{fixture:?}: {e}"));
            assert!(!golden.is_empty(), "{name}: an empty fixture");
            assert!(written == golden, "{name}: the tape of `{text}` moved");
        }
    }

    const GOLDEN_TAPES: [(&str, &str); 3] = [
        (
            "held",
            "place=0.0478,42.8945 height=3200 start=2026-12-21T08:15Z hours=0.232 length=8.7 fps=30 heading=58.8 pitch=0 fov=30",
        ),
        (
            "spin",
            "place=1.00,42.80 height=9000 start=2026-06-21T17:30Z hours=0.972 length=24.3 fps=30 heading=191.5 pitch=-10 spin=0.01944 fov=60",
        ),
        (
            "swing-inertial",
            "height=70000 start=2026-10-19T00:00Z days=1 length=4 fps=30 pitch=8 swing=10,3 fov=70 frame=inertial",
        ),
    ];
}
