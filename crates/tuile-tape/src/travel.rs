// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A travelling: the camera carried in a straight line from one point to
//! another, at rest at both ends.
//!
//! The line is straight in plan — the chord between the two points' feet on
//! the ellipsoid, each of its points brought back onto the ellipsoid — and
//! the height goes from the first point's to the second's in proportion to
//! the ground covered. Heights are over the WGS84 ellipsoid, as every tape
//! of this crate states them: a tape knows no terrain.
//!
//! The camera starts at rest, gathers speed over [`Travel::ease_s`],
//! travels at a constant speed, and slows to rest over the same time at
//! the end: its speed follows half a cosine up and down, so that neither
//! the speed nor the position jumps anywhere along the way.
//!
//! Where it looks ([`Look`]) is held in the local frame of where it is: a
//! heading and a pitch over the horizon, ahead along the travel, or a
//! point it keeps in the middle of the picture.
//!
//! Everything is f64: the positions are ECEF metres, and a picture taken a
//! few hundred metres from a façade cannot afford a single-precision
//! centimetre.

use glam::DVec3;
use tuile_core::geo::{ecef_to_geodetic, geodetic_to_ecef, Geodetic};

use crate::{Clock, Frame};

/// A place: degrees of longitude and latitude, metres over the ellipsoid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub lon_deg: f64,
    pub lat_deg: f64,
    pub height_m: f64,
}

impl Place {
    /// As a command line writes it: `<lon>,<lat>,<height>`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let numbers = numbers(text, 3)?;
        Ok(Self {
            lon_deg: numbers[0],
            lat_deg: numbers[1],
            height_m: numbers[2],
        })
    }

    /// Its ECEF position, metres.
    pub fn ecef(&self) -> DVec3 {
        geodetic_to_ecef(Geodetic {
            lon: self.lon_deg.to_radians(),
            lat: self.lat_deg.to_radians(),
            height: self.height_m,
        })
    }
}

/// Where the camera looks, held in the local frame of where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Look {
    /// Along the travel, `pitch_deg` over the horizon (below it, negative).
    Ahead { pitch_deg: f64 },
    /// `heading_deg` from north through east, `pitch_deg` over the horizon.
    Heading { heading_deg: f64, pitch_deg: f64 },
    /// At a place, held in the middle of the picture.
    At(Place),
}

impl Look {
    /// As a command line writes it: `ahead:<pitch>`,
    /// `heading:<heading>,<pitch>` or `at:<lon>,<lat>,<height>`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (kind, rest) = text
            .split_once(':')
            .ok_or_else(|| format!("a look is ahead:, heading: or at:, not {text}"))?;
        match kind {
            "ahead" => Ok(Self::Ahead {
                pitch_deg: numbers(rest, 1)?[0],
            }),
            "heading" => {
                let n = numbers(rest, 2)?;
                Ok(Self::Heading {
                    heading_deg: n[0],
                    pitch_deg: n[1],
                })
            }
            "at" => Ok(Self::At(Place::parse(rest)?)),
            other => Err(format!("a look is ahead:, heading: or at:, not {other}:")),
        }
    }
}

/// `count` numbers separated by commas.
fn numbers(text: &str, count: usize) -> Result<Vec<f64>, String> {
    let numbers: Vec<f64> = text
        .split(',')
        .map(|n| {
            n.trim()
                .parse::<f64>()
                .map_err(|_| format!("not a number: {n}"))
        })
        .collect::<Result<_, _>>()?;
    if numbers.len() != count || numbers.iter().any(|n| !n.is_finite()) {
        return Err(format!("{count} numbers were expected: {text}"));
    }
    Ok(numbers)
}

/// A travelling, as its maker states it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Travel {
    pub from: Place,
    pub to: Place,
    pub look: Look,
    /// How long it lasts, seconds of film.
    pub seconds: f64,
    /// Frames a second of film.
    pub fps: f64,
    /// Seconds to gather speed at the start, and to come to rest at the
    /// end; at most half of [`Self::seconds`].
    pub ease_s: f64,
    /// The vertical field of view, degrees.
    pub fovy_deg: f64,
    /// The first frame's instant, Unix seconds UTC, if the film is to be
    /// lit by its hour: the frames that follow it are a second of film
    /// apart for each second, the travelling filmed as it happens.
    pub start_utc: Option<f64>,
}

impl Travel {
    /// How many frames: one on each end, and the seconds between.
    pub fn frames(&self) -> u32 {
        (self.seconds * self.fps).round() as u32 + 1
    }

    /// The instants of the frames, if it is lit by its hour.
    pub fn clock(&self) -> Option<Clock> {
        self.start_utc.map(|start_utc| Clock {
            start_utc,
            seconds_per_frame: 1.0 / self.fps,
        })
    }

    /// What is wrong with it, if anything.
    pub fn check(&self) -> Result<(), String> {
        if !(self.seconds.is_finite() && self.seconds > 0.0) {
            return Err(format!(
                "a travelling lasts some seconds, not {}",
                self.seconds
            ));
        }
        if !(self.fps.is_finite() && self.fps > 0.0) {
            return Err(format!(
                "a travelling has frames a second, not {}",
                self.fps
            ));
        }
        if !(self.ease_s.is_finite() && (0.0..=self.seconds / 2.0).contains(&self.ease_s)) {
            return Err(format!(
                "a travelling eases over at most half its {} s, not {}",
                self.seconds, self.ease_s
            ));
        }
        if !(self.fovy_deg > 0.0 && self.fovy_deg < 180.0) {
            return Err(format!("not a field of view: {}°", self.fovy_deg));
        }
        Ok(())
    }

    /// Every frame's camera, the first at [`Self::from`], the last at
    /// [`Self::to`].
    pub fn cameras(&self) -> Vec<Frame> {
        let frames = self.frames();
        (0..frames)
            .map(|n| self.camera(f64::from(n) / self.fps))
            .collect()
    }

    /// The camera `t` seconds into the film.
    pub fn camera(&self, t: f64) -> Frame {
        let along = eased(t.clamp(0.0, self.seconds), self.seconds, self.ease_s);
        let eye = self.at(along);
        let zenith = up_at(eye);
        let ahead = horizontal(self.to.ecef() - self.from.ecef(), zenith);
        let direction = match self.look {
            Look::Ahead { pitch_deg } => pitched(ahead, zenith, pitch_deg),
            Look::Heading {
                heading_deg,
                pitch_deg,
            } => pitched(heading(eye, heading_deg), zenith, pitch_deg),
            Look::At(place) => (place.ecef() - eye).normalize(),
        };
        let up = upright(direction, zenith, ahead);
        Frame {
            position: eye.to_array(),
            direction: direction.to_array(),
            up: up.to_array(),
            fovy: self.fovy_deg.to_radians(),
        }
    }

    /// The point a fraction `along` of the way, 0 to 1.
    fn at(&self, along: f64) -> DVec3 {
        let foot = |p: Place| Place { height_m: 0.0, ..p }.ecef();
        let chord = foot(self.from).lerp(foot(self.to), along);
        let ground = ecef_to_geodetic(chord);
        geodetic_to_ecef(Geodetic {
            height: self.from.height_m + (self.to.height_m - self.from.height_m) * along,
            ..ground
        })
    }
}

/// The fraction of the way covered `t` seconds into a travel of `total`
/// seconds that gathers speed and comes to rest over `ease` seconds each:
/// the speed rises as half a cosine, holds, and falls as half a cosine.
pub fn eased(t: f64, total: f64, ease: f64) -> f64 {
    if ease <= 0.0 {
        return t / total;
    }
    // At unit cruising speed: half the ease is lost at each end.
    let covered = |t: f64| {
        if t < ease {
            t / 2.0 - ease / (2.0 * std::f64::consts::PI) * (std::f64::consts::PI * t / ease).sin()
        } else {
            ease / 2.0 + (t - ease)
        }
    };
    let length = total - ease;
    if t <= total / 2.0 {
        covered(t) / length
    } else {
        1.0 - covered(total - t) / length
    }
}

/// The local vertical at `p`: the ellipsoid's normal.
fn up_at(p: DVec3) -> DVec3 {
    let g = ecef_to_geodetic(p);
    DVec3::new(
        g.lat.cos() * g.lon.cos(),
        g.lat.cos() * g.lon.sin(),
        g.lat.sin(),
    )
}

/// `v` laid on the horizon of `zenith`, unit; north when it has no
/// horizontal part.
fn horizontal(v: DVec3, zenith: DVec3) -> DVec3 {
    let flat = v - zenith * v.dot(zenith);
    flat.try_normalize().unwrap_or_else(|| north(zenith))
}

/// North on the horizon of `zenith`.
fn north(zenith: DVec3) -> DVec3 {
    let east = DVec3::Z.cross(zenith).try_normalize().unwrap_or(DVec3::Y);
    zenith.cross(east)
}

/// The horizontal direction `heading_deg` from north through east at `p`.
fn heading(p: DVec3, heading_deg: f64) -> DVec3 {
    let zenith = up_at(p);
    let north = north(zenith);
    let east = north.cross(zenith);
    let (sin, cos) = heading_deg.to_radians().sin_cos();
    north * cos + east * sin
}

/// `forward`, horizontal, raised `pitch_deg` over the horizon.
fn pitched(forward: DVec3, zenith: DVec3, pitch_deg: f64) -> DVec3 {
    let (sin, cos) = pitch_deg.to_radians().sin_cos();
    (forward * cos + zenith * sin).normalize()
}

/// How far from the vertical a look must be for the vertical to say which
/// way is up in the picture: the sine of the angle, a few billionths of a
/// radian — below it, the rounding of the look decides.
const LEVEL: f64 = 1e-9;

/// The picture's up for a camera looking along `direction`: the vertical,
/// square to the look; when it looks straight up or down, `ahead`.
fn upright(direction: DVec3, zenith: DVec3, ahead: DVec3) -> DVec3 {
    let side = direction.cross(zenith);
    if side.length() < LEVEL {
        return (ahead - direction * ahead.dot(direction)).normalize();
    }
    side.normalize().cross(direction).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn travel(look: Look) -> Travel {
        Travel {
            from: Place {
                lon_deg: 1.0,
                lat_deg: 45.0,
                height_m: 300.0,
            },
            to: Place {
                lon_deg: 1.01,
                lat_deg: 45.005,
                height_m: 200.0,
            },
            look,
            seconds: 20.0,
            fps: 30.0,
            ease_s: 4.0,
            fovy_deg: 50.0,
            start_utc: None,
        }
    }

    fn place_of(position: [f64; 3]) -> Geodetic {
        ecef_to_geodetic(DVec3::from_array(position))
    }

    /// It starts where it was asked to and ends where it was asked to, at
    /// the heights asked for, one frame at each end and one every
    /// thirtieth of a second between.
    #[test]
    fn a_travelling_goes_from_one_place_to_the_other() {
        let t = travel(Look::Ahead { pitch_deg: -10.0 });
        let cameras = t.cameras();
        assert_eq!(cameras.len(), 601);
        for (camera, place) in [(cameras[0], t.from), (cameras[600], t.to)] {
            let g = place_of(camera.position);
            assert!((g.lon.to_degrees() - place.lon_deg).abs() < 1e-9, "{g:?}");
            assert!((g.lat.to_degrees() - place.lat_deg).abs() < 1e-9, "{g:?}");
            assert!((g.height - place.height_m).abs() < 1e-6, "{g:?}");
        }
        // Halfway through the film, halfway there and at the height
        // between.
        let middle = place_of(cameras[300].position);
        assert!((middle.height - 250.0).abs() < 1e-3, "{middle:?}");
        assert!((middle.lon.to_degrees() - 1.005).abs() < 1e-6, "{middle:?}");
    }

    /// At rest at both ends, at a constant speed between; never back.
    #[test]
    fn it_starts_and_ends_at_rest() {
        let (total, ease) = (20.0, 4.0);
        let speed = |t: f64| (eased(t + 1e-4, total, ease) - eased(t, total, ease)) / 1e-4;
        assert_eq!(eased(0.0, total, ease), 0.0);
        assert!((eased(total, total, ease) - 1.0).abs() < 1e-12);
        assert!(speed(0.0) < 1e-3 * speed(10.0), "starts at {}", speed(0.0));
        assert!(
            speed(total - 1e-4) < 1e-3 * speed(10.0),
            "ends at {}",
            speed(total - 1e-4)
        );
        assert!(
            (speed(6.0) - speed(12.0)).abs() < 1e-6,
            "the cruise is not even"
        );
        let mut last = 0.0;
        for n in 0..=2000 {
            let at = eased(f64::from(n) * total / 2000.0, total, ease);
            assert!(at >= last, "back at {n}");
            last = at;
        }
        // No ease: the speed is the same all along.
        assert!((eased(5.0, total, 0.0) - 0.25).abs() < 1e-12);
    }

    /// Looking ahead, the camera looks towards where it goes, pitched as
    /// asked, its picture upright.
    #[test]
    fn ahead_it_looks_where_it_goes() {
        let t = travel(Look::Ahead { pitch_deg: -20.0 });
        let camera = t.camera(10.0);
        let eye = DVec3::from_array(camera.position);
        let direction = DVec3::from_array(camera.direction);
        let up = DVec3::from_array(camera.up);
        let zenith = up_at(eye);
        let pitch = direction.dot(zenith).asin().to_degrees();
        assert!((pitch + 20.0).abs() < 1e-9, "pitch {pitch}");
        let to_end = horizontal(t.to.ecef() - eye, zenith);
        assert!(horizontal(direction, zenith).dot(to_end) > 0.9999);
        assert!((up.length() - 1.0).abs() < 1e-12);
        assert!(up.dot(direction).abs() < 1e-12);
        assert!(up.dot(zenith) > 0.0, "upside down");
    }

    /// A heading is from north through east: 90° looks east.
    #[test]
    fn a_heading_is_from_north_through_east() {
        let camera = travel(Look::Heading {
            heading_deg: 90.0,
            pitch_deg: 0.0,
        })
        .camera(0.0);
        let eye = DVec3::from_array(camera.position);
        let east = DVec3::Z.cross(up_at(eye)).normalize();
        assert!(DVec3::from_array(camera.direction).dot(east) > 0.9999);
    }

    /// Looking at a place keeps it in the middle of the picture, all along.
    #[test]
    fn looking_at_a_place_keeps_it_in_the_middle() {
        let target = Place {
            lon_deg: 1.005,
            lat_deg: 45.01,
            height_m: 150.0,
        };
        let t = travel(Look::At(target));
        for camera in [t.camera(0.0), t.camera(7.5), t.camera(20.0)] {
            let to = (target.ecef() - DVec3::from_array(camera.position)).normalize();
            assert!(DVec3::from_array(camera.direction).dot(to) > 1.0 - 1e-12);
        }
    }

    /// Straight down, the picture's up is the way it goes.
    #[test]
    fn straight_down_the_picture_s_up_is_ahead() {
        let camera = travel(Look::Ahead { pitch_deg: -90.0 }).camera(10.0);
        let up = DVec3::from_array(camera.up);
        assert!(up.is_finite() && (up.length() - 1.0).abs() < 1e-9, "{up}");
    }

    /// Lit by its hour, a frame is a thirtieth of a second after the one
    /// before; a travelling that eases longer than half of itself, or lasts
    /// nothing, is refused.
    #[test]
    fn its_clock_and_its_limits() {
        let mut t = travel(Look::Ahead { pitch_deg: 0.0 });
        assert_eq!(t.clock(), None);
        t.start_utc = Some(1_750_000_000.0);
        let clock = t.clock().expect("a clock");
        assert!((clock.instant(31) - 1_750_000_001.0).abs() < 1e-9);
        assert!(t.check().is_ok());
        for wrong in [
            Travel { ease_s: 11.0, ..t },
            Travel { seconds: 0.0, ..t },
            Travel { fps: -1.0, ..t },
            Travel {
                fovy_deg: 180.0,
                ..t
            },
        ] {
            assert!(wrong.check().is_err(), "{wrong:?}");
        }
    }

    /// The words a command line uses.
    #[test]
    fn looks_and_places_are_read_from_words() {
        assert_eq!(
            Look::parse("ahead:-15"),
            Ok(Look::Ahead { pitch_deg: -15.0 })
        );
        assert_eq!(
            Look::parse("heading:270,-5"),
            Ok(Look::Heading {
                heading_deg: 270.0,
                pitch_deg: -5.0
            })
        );
        assert!(matches!(Look::parse("at:1,45,100"), Ok(Look::At(_))));
        assert!(Look::parse("ahead").is_err());
        assert!(Look::parse("behind:3").is_err());
        assert!(Place::parse("1,45").is_err());
        assert!(Place::parse("1,45,x").is_err());
    }
}
