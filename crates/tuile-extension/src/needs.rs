// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a use of an extension reads of the scene beside its parameters: stated
//! before a film is baked, so that the bake keeps it with the film.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use serde::{Deserialize, Serialize};

use crate::canonical::Digest;
use crate::{Clock, Refusal};

/// The pictures a use is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Span {
    pub first: Clock,
    /// A film's last picture; `None` for a viewer, which has none.
    pub last: Option<Clock>,
}

/// A part of the ground: geodetic, radians.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub west: f64,
    pub south: f64,
    /// Below `west` for a part that crosses the antimeridian; `west` itself
    /// for a whole turn.
    pub east: f64,
    pub north: f64,
}

impl Bounds {
    /// How far it goes east of `west`.
    fn width(&self) -> f64 {
        match (self.east - self.west).rem_euclid(TAU) {
            0.0 => TAU,
            width => width,
        }
    }

    fn fault(&self) -> Option<String> {
        let turns = [self.west, self.east].iter().all(|x| x.abs() <= PI);
        let rises = -FRAC_PI_2 <= self.south && self.south < self.north && self.north <= FRAC_PI_2;
        (!turns || !rises).then(|| format!("{self:?} is no part of the ground, in radians"))
    }
}

/// The relief under `bounds`, as the terrain's level `level` has it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeightsAsked {
    pub bounds: Bounds,
    pub level: u32,
}

/// What a use reads. The default reads nothing.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Needs {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub heights: Vec<HeightsAsked>,
    /// The sources whose rows it reads, by the names its layer gives them.
    /// Whole: which of a row's columns is a place, only the extension knows.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<String>,
}

impl Needs {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn digest(&self) -> Digest {
        Digest::of(self)
    }

    pub(crate) fn check(&self) -> Result<(), Refusal> {
        let fault = self.heights.iter().find_map(|h| h.bounds.fault());
        fault.map_or(Ok(()), |why| Err(Refusal(why)))
    }
}

/// The relief a use asked for: heights at posts, the outer ones on the edges
/// of its bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct Heights {
    pub asked: HeightsAsked,
    /// Posts along a parallel, and along a meridian: two at the least.
    pub posts: [u32; 2],
    /// Metres above the ellipsoid, eastwards, from the northern row down.
    pub metres: Vec<f32>,
}

impl Heights {
    /// The height at a place, radians, between the four posts round it;
    /// `None` outside the bounds.
    pub fn at(&self, longitude: f64, latitude: f64) -> Option<f64> {
        let bounds = self.asked.bounds;
        let (width, height) = (bounds.width(), bounds.north - bounds.south);
        // From the middle, the shorter way round.
        let off = (longitude - bounds.west - width / 2.0 + PI).rem_euclid(TAU) - PI;
        let x = cell(off + width / 2.0, width, self.posts[0])?;
        let y = cell(bounds.north - latitude, height, self.posts[1])?;
        let post = |column: u32, row: u32| {
            let at = row as usize * self.posts[0] as usize + column as usize;
            self.metres.get(at).map(|h| f64::from(*h))
        };
        let row = |row: u32| Some(mix(post(x.0, row)?, post(x.0 + 1, row)?, x.1));
        Some(mix(row(y.0)?, row(y.0 + 1)?, y.1))
    }

    fn check(&self) -> Result<(), Refusal> {
        let count = self.posts.iter().map(|n| *n as usize).product::<usize>();
        if self.posts.iter().any(|n| *n < 2) || self.metres.len() != count {
            return Err(Refusal(format!(
                "{} heights are not {:?} posts",
                self.metres.len(),
                self.posts
            )));
        }
        if self.metres.iter().any(|h| !h.is_finite()) {
            return Err(Refusal("a height of its relief is no number".to_owned()));
        }
        Ok(())
    }

    /// Whether `given` is what `needs` asked for, in its order.
    pub(crate) fn answer(given: &[Self], needs: &Needs) -> Result<(), Refusal> {
        if !given.iter().map(|h| &h.asked).eq(needs.heights.iter()) {
            return Err(Refusal(
                "it is given other heights than it asked".to_owned(),
            ));
        }
        given.iter().try_for_each(Self::check)
    }
}

/// How far past an edge, radians, a place on that edge may come out of its
/// own arithmetic: a hundredth of a millimetre on the ground.
const ON_THE_EDGE: f64 = 1e-12;

/// The post before `way` of the `whole` that `posts` of them span, and how
/// far on to the next, as a share.
fn cell(way: f64, whole: f64, posts: u32) -> Option<(u32, f64)> {
    let last = posts.checked_sub(2)?;
    if !(-ON_THE_EDGE..=whole + ON_THE_EDGE).contains(&way) {
        return None;
    }
    let along = (way / whole).clamp(0.0, 1.0) * f64::from(posts - 1);
    let post = (along as u32).min(last);
    Some((post, along - f64::from(post)))
}

fn mix(a: f64, b: f64, share: f64) -> f64 {
    a + (b - a) * share
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heights(bounds: Bounds) -> Heights {
        Heights {
            asked: HeightsAsked { bounds, level: 12 },
            posts: [3, 2],
            metres: vec![0.0, 10.0, 20.0, 100.0, 110.0, 120.0],
        }
    }

    const ACROSS: Bounds = Bounds {
        west: PI - 0.01,
        south: 0.5,
        east: -PI + 0.01,
        north: 0.6,
    };

    /// Read between its posts, on its edges, across the antimeridian, and
    /// nowhere outside.
    #[test]
    fn heights_are_read_between_their_posts() {
        let relief = heights(ACROSS);
        for (longitude, latitude, metres) in [
            (PI - 0.01, 0.6, 0.0),
            (-PI + 0.01, 0.5, 120.0),
            (PI, 0.55, 60.0),
            (-PI + 0.005, 0.6, 15.0),
        ] {
            let read = relief.at(longitude, latitude).expect("inside");
            assert!((read - metres).abs() < 1e-6, "{read} for {metres}");
        }
        for (longitude, latitude) in [(0.0, 0.55), (PI - 0.02, 0.55), (PI, 0.61), (PI, 0.49)] {
            assert_eq!(relief.at(longitude, latitude), None);
        }
    }

    #[test]
    fn other_heights_than_were_asked_are_refused() {
        let relief = heights(ACROSS);
        let needs = Needs {
            heights: vec![relief.asked],
            ..Needs::default()
        };
        let good = [relief.clone()];
        assert_eq!(Heights::answer(&good, &needs), Ok(()));
        let mut coarser = relief.clone();
        coarser.asked.level = 11;
        let mut short = relief.clone();
        short.metres.pop();
        let mut hole = relief;
        hole.metres[2] = f32::NAN;
        assert!(Heights::answer(&[], &needs).is_err());
        for wrong in [coarser, short, hole] {
            assert!(
                Heights::answer(std::slice::from_ref(&wrong), &needs).is_err(),
                "{wrong:?}"
            );
        }
    }

    #[test]
    fn bounds_are_a_part_of_the_ground() {
        let of = |bounds| Needs {
            heights: vec![HeightsAsked { bounds, level: 0 }],
            ..Needs::default()
        };
        assert_eq!(of(ACROSS).check(), Ok(()));
        let (south, north) = (ACROSS.north, ACROSS.south);
        let turned = Bounds {
            south,
            north,
            ..ACROSS
        };
        let degrees = Bounds {
            east: 6.9,
            ..ACROSS
        };
        let unknown = Bounds {
            west: f64::NAN,
            ..ACROSS
        };
        for wrong in [turned, degrees, unknown] {
            assert!(of(wrong).check().is_err(), "{wrong:?}");
        }
    }
}
