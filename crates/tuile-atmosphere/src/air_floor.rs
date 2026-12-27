// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How low the air reaches: the ground the air is read at is never deeper
//! than the lowest dry ground on Earth. `hillaire.wgsl`'s `air_ground` is
//! its twin, in f32.
//!
//! A surface may draw the sea as its floor: a tileset whose ocean is the
//! sea floor, or a terrain with bathymetry, puts the vertices of a coarse
//! ocean tile kilometres under the sea, each at its own depth. The air
//! between the eye and the ground was read at those depths, as if air
//! filled the sea down to its floor: under the eye a few kilometres more
//! sea-level air, towards the horizon tens of kilometres more, and from one
//! vertex to the next, across triangles hundreds of kilometres wide, a veil
//! that changed with the depth. Seen from orbit the sea was a patchwork of
//! fans, one per coarse triangle, stepping at the tiles' edges.
//!
//! There is no air under the sea. The ground the air is read at is the
//! ground drawn, its height over the ellipsoid held above a floor
//! ([`AIR_FLOOR_M`]) under the lowest dry ground there is
//! ([`LOWEST_DRY_GROUND_M`], the Dead Sea's shore), softly: the height is
//! `floor + s·ln(1 + e^((h − floor)/s))`, the softness `s`
//! ([`AIR_FLOOR_SOFTNESS_M`]). One smooth law, its slope between 0 and 1:
//! no step where a height crosses the floor, so a coast whose vertices run
//! from a beach down to the sea floor is read without a line. Above the
//! floor by more than a few softnesses the height is untouched — by
//! 0.15 m at the Dead Sea's shore, by nothing at all from 140 m under the
//! sea up ([`LIFT_REACH`]) — so ground that never goes under the sea, a
//! terrain without bathymetry and its imagery, is read exactly as before.
//!
//! Heights over the ellipsoid, not over the air's sphere: the sphere
//! osculates the ellipsoid under the eye and departs from it by kilometres
//! towards the horizon seen from orbit (2 km and more at the limb from
//! 2 500 km over 42°S), so a floor over the sphere would lift the far
//! sea's surface itself.

use glam::DVec3;
use tuile_core::geo::{ecef_to_geodetic, geodetic_to_ecef, Geodetic};

/// The lowest dry ground on Earth, metres over the ellipsoid: the Dead
/// Sea's shore, about 431 m under the sea (and the geoid there is some
/// twenty metres over the ellipsoid, which leaves it under −410 m).
pub const LOWEST_DRY_GROUND_M: f64 = -431.0;

/// The floor the air's ground is held above, metres over the ellipsoid:
/// under [`LOWEST_DRY_GROUND_M`] by enough softnesses that the lowest dry
/// ground keeps its own height to within 0.16 m (0.150 m).
pub const AIR_FLOOR_M: f64 = -500.0;

/// The softness of the floor, metres: the width over which the height
/// bends from its own to the floor's. Small against the depths of a sea
/// floor (hundreds to thousands of metres), large against an f32's metre
/// at the Earth's radius, so that the bend is smooth in the shader too.
pub const AIR_FLOOR_SOFTNESS_M: f64 = 15.0;

/// Where the floor's lift is taken as nought, in softnesses over the
/// floor: past it the lift is under s·e⁻²⁴, a nanometre, and ground from
/// 140 m under the sea up is read at its own height bit for bit.
pub const LIFT_REACH: f64 = 24.0;

/// How far the floor lifts ground at `height` (metres over the ellipsoid):
/// `s·ln(1 + e^((floor − h)/s))`, never negative, 0 well over the floor.
pub fn lift(height: f64) -> f64 {
    let x = (AIR_FLOOR_M - height) / AIR_FLOOR_SOFTNESS_M;
    if x < -LIFT_REACH {
        return 0.0;
    }
    // ln(1 + eˣ) without overflow: max(x, 0) + ln(1 + e^−|x|).
    AIR_FLOOR_SOFTNESS_M * (x.max(0.0) + (-x.abs()).exp().ln_1p())
}

/// The height the air is read at for ground at `height`, metres over the
/// ellipsoid.
pub fn air_height(height: f64) -> f64 {
    height + lift(height)
}

/// The ground the air is read at for the ground drawn at `ground` (ECEF):
/// the same point, lifted along the ellipsoid's normal to [`air_height`].
pub fn air_ground(ground: DVec3) -> DVec3 {
    let g = ecef_to_geodetic(ground);
    let lifted = lift(g.height);
    if lifted == 0.0 {
        return ground;
    }
    geodetic_to_ecef(Geodetic {
        height: g.height + lifted,
        ..g
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Dry ground keeps its height.** From the Dead Sea's shore up to
    /// the highest summits the air is read where the ground is, within
    /// 0.16 m (0.150 m at the shore); from 140 m under the sea up, exactly.
    #[test]
    fn dry_ground_keeps_its_height() {
        assert!(
            lift(LOWEST_DRY_GROUND_M) < 0.16,
            "{}",
            lift(LOWEST_DRY_GROUND_M)
        );
        let mut h = LOWEST_DRY_GROUND_M;
        while h < 9000.0 {
            assert!(
                (air_height(h) - h).abs() <= 0.16,
                "at {h} m: {}",
                air_height(h)
            );
            h += 1.0;
        }
        for h in [0.0, -1.0, -100.0, 10.0, 8848.0] {
            assert_eq!(air_height(h), h, "at {h} m");
        }
    }

    /// **The air never reads a sea floor.** Ground from 600 m to 11 km under
    /// the sea is read at the floor, within a softness of it: the two
    /// vertices of a coarse ocean triangle 4 500 m and 1 200 m deep, read
    /// 3 300 m apart before, are read within a metre of one another.
    #[test]
    fn the_air_never_reads_a_sea_floor() {
        let mut h = -11_000.0;
        while h <= -600.0 {
            let a = air_height(h);
            assert!(
                (AIR_FLOOR_M - 1e-6..AIR_FLOOR_M + AIR_FLOOR_SOFTNESS_M).contains(&a),
                "at {h} m the air is read at {a} m"
            );
            h += 10.0;
        }
        let apart = (air_height(-1200.0) - air_height(-4500.0)).abs();
        assert!(apart < 1.0, "{apart} m apart");
    }

    /// **No step anywhere.** Over every centimetre from 11 km under the sea
    /// to 1 km over it, the height read never falls as the ground rises,
    /// and never rises faster than the ground: its slope is in [0, 1], so
    /// two neighbouring points are read no further apart than they are.
    #[test]
    fn the_floor_is_smooth() {
        let step = 0.01;
        let mut h = -11_000.0;
        let mut last = air_height(h);
        while h < 1000.0 {
            h += step;
            let now = air_height(h);
            let rise = now - last;
            assert!(
                rise >= -1e-9 && rise <= step + 1e-9,
                "at {h} m: {rise} over {step}"
            );
            last = now;
        }
    }

    /// **The point is lifted along its vertical, and nowhere else.** A
    /// point 4 km under the sea at 30°S 170°E is read at the floor, at the
    /// same latitude and longitude; a point on the sea surface is the same
    /// point, bit for bit.
    #[test]
    fn the_point_rises_along_its_vertical() {
        let (lon, lat) = (170f64.to_radians(), -30f64.to_radians());
        let deep = geodetic_to_ecef(Geodetic {
            lon,
            lat,
            height: -4000.0,
        });
        let read = ecef_to_geodetic(air_ground(deep));
        assert!((read.lon - lon).abs() < 1e-12 && (read.lat - lat).abs() < 1e-12);
        assert!((read.height - air_height(-4000.0)).abs() < 1e-6, "{read:?}");
        let sea = geodetic_to_ecef(Geodetic {
            lon,
            lat,
            height: 0.0,
        });
        assert_eq!(air_ground(sea), sea);
    }
}
