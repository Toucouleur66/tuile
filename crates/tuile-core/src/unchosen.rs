// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The ground a view sees and nobody chose.
//!
//! A frame's counts of what it lacks are over the draw set: the tiles wanted
//! and drawn by nothing, or drawn without a drape. They are blind to ground
//! the selection never listed — it was made for an earlier camera, or culled
//! what it should have kept — and that ground is drawn by nothing too. This
//! looks from the other end: from the picture to the tiles.

use glam::DVec3;

use crate::geo::{WGS84_A, WGS84_B};
use crate::math::Obb;
use crate::traversal::ViewState;

/// Points looked at across the picture, and down it.
const ACROSS: u32 = 16;
const DOWN: u32 = 12;

/// The share, 0 to 1, of the ground `view` sees that no tile is on: of the
/// rays through a grid of points of the picture that meet the globe, those
/// that cross none of `drawn`, the boxes of the tiles drawn. `None` where no
/// ray meets the globe.
///
/// A lower bound. A ray that crosses no box sees no tile, whatever the
/// relief; one that crosses a box may still pass beside the ground in it.
/// And a hole smaller than a step of the grid can be missed.
pub fn unchosen_share(view: &ViewState, drawn: impl IntoIterator<Item = Obb>) -> Option<f32> {
    let right = view.direction().cross(view.up()).normalize_or_zero();
    let (h, v) = view.half_angles();
    let (tan_h, tan_v) = (libm::tan(h), libm::tan(v));
    let at = |k: u32, n: u32| (f64::from(k) + 0.5) / f64::from(n) * 2.0 - 1.0;
    let mut bare: Vec<DVec3> = (0..ACROSS)
        .flat_map(|i| (0..DOWN).map(move |j| (i, j)))
        .map(|(i, j)| {
            (view.direction() + right * (at(i, ACROSS) * tan_h) + view.up() * (at(j, DOWN) * tan_v))
                .normalize()
        })
        .filter(|ray| globe_hit(view.position(), *ray).is_some())
        .collect();
    let ground = bare.len();
    for tile in drawn {
        if bare.is_empty() {
            break;
        }
        bare.retain(|ray| !tile.hit_by_ray(view.position(), *ray));
    }
    (ground > 0).then(|| bare.len() as f32 / ground as f32)
}

/// Where the ray from `from` along the unit `ray` first meets the ellipsoid.
/// `None` when it passes over it, or starts under.
pub fn globe_hit(from: DVec3, ray: DVec3) -> Option<DVec3> {
    let k = DVec3::new(1.0 / WGS84_A, 1.0 / WGS84_A, 1.0 / WGS84_B);
    let (o, d) = (from * k, ray * k);
    let (a, b, c) = (d.dot(d), o.dot(d), o.dot(o) - 1.0);
    let under = b * b - a * c;
    if c <= 0.0 || b >= 0.0 || under < 0.0 {
        return None;
    }
    // The near root, written so that nothing close cancels.
    Some(from + ray * (c / (-b + libm::sqrt(under))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::{geodetic_to_ecef, Geodetic};
    use glam::{DMat3, DVec2};

    const EYE: f64 = 5_000.0;

    /// A point `east` and `north` metres of 6.8 E, 45.5 N, `up` metres high,
    /// and the three ways there.
    fn place(east: f64, north: f64, up: f64) -> (DVec3, DMat3) {
        let (lon, lat) = (6.8f64.to_radians(), 45.5f64.to_radians());
        let o = geodetic_to_ecef(Geodetic {
            lon,
            lat,
            height: 0.0,
        });
        let e = DVec3::new(-lon.sin(), lon.cos(), 0.0);
        let u = DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin());
        let ways = DMat3::from_cols(e, u.cross(e), u);
        (o + ways * DVec3::new(east, north, up), ways)
    }

    fn looking(to: DVec3) -> ViewState {
        let (eye, ways) = place(0.0, 0.0, EYE);
        ViewState::perspective(
            eye,
            ways * to,
            ways.y_axis,
            DVec2::new(1200.0, 900.0),
            50f64.to_radians(),
        )
    }

    /// A tile a kilometre wide, its ground from 0 to `top` metres.
    fn tile(east: f64, north: f64, top: f64) -> Obb {
        let (center, ways) = place(east * 1_000.0, north * 1_000.0, top / 2.0);
        Obb {
            center,
            half_axes: DMat3::from_cols(
                ways.x_axis * 500.0,
                ways.y_axis * 500.0,
                ways.z_axis * (top / 2.0),
            ),
        }
    }

    fn all_but(left_out: Option<(i32, i32)>) -> Vec<Obb> {
        (-6..=6)
            .flat_map(|e| (-6..=6).map(move |n| (e, n)))
            .filter(|at| Some(*at) != left_out)
            .map(|(e, n)| tile(f64::from(e), f64::from(n), 100.0))
            .collect()
    }

    /// Of the tiles the view sees, one left out is its share of the picture.
    #[test]
    fn a_tile_left_out_is_seen() {
        let view = looking(DVec3::NEG_Z);
        assert_eq!(unchosen_share(&view, all_but(None)), Some(0.0));
        // Of the 29 km² seen, one.
        let share = unchosen_share(&view, all_but(Some((0, 0)))).expect("ground");
        assert!((0.01..0.08).contains(&share), "{share}");
        assert_eq!(unchosen_share(&view, []), Some(1.0));
    }

    /// Ground far under the eye's own, in a valley, or far over it, is
    /// ground all the same: no height is supposed.
    #[test]
    fn relief_is_no_hole() {
        let slope = looking(DVec3::new(0.0, 1.0, -0.6));
        let valley = (-40..=40).flat_map(|e| {
            (-2..=80).map(move |n| {
                tile(
                    f64::from(e),
                    f64::from(n),
                    if n < 4 { 4_000.0 } else { 60.0 },
                )
            })
        });
        assert_eq!(unchosen_share(&slope, valley), Some(0.0));
    }

    #[test]
    fn the_sky_is_no_ground() {
        assert_eq!(unchosen_share(&looking(DVec3::Z), all_but(None)), None);
    }
}
