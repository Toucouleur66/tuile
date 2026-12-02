// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The ground-height seam: what the surface is, where the camera is.
//!
//! A camera must not fly through a mountain, and deciding that needs one fact
//! no camera can hold: how high the ground stands under it. Height belongs to
//! the terrain data; a controller only needs to *ask*. So the question lives
//! here, as a trait, and the answer is supplied by whoever loaded the terrain
//! (`tuile_terrain::TerrainHeights`) — the same split as
//! [`TileFetcher`](crate::fetch::TileFetcher).
//!
//! Keeping this out of the camera crate is what lets it stay pure geometry, and
//! out of the terrain crate what lets a controller work over any surface at all
//! — a bare ellipsoid, a bathymetric grid, a fixed floor for a flat scene.

use crate::geo::Geodetic;

/// Reports how high the ground stands at a position.
///
/// Implementations back onto whatever surface data they have, and answer
/// `None` where they have none — a globe streams, so most of the planet is
/// unknown at any instant. `None` means "no opinion", never "sea level": a
/// caller that read it as zero would happily fly a camera through the Alps the
/// moment a tile fell out of residency.
///
/// Answers are advisory and change as data streams in; expect the height at a
/// point to rise as finer tiles arrive.
pub trait GroundHeight: Send + Sync {
    /// Height of the ground above the ellipsoid, in metres, at `lon`/`lat`
    /// (radians). `None` where nothing is known yet.
    fn height_at(&self, lon: f64, lat: f64) -> Option<f64>;
}

/// A flat surface at a fixed height — the whole ellipsoid, or a chosen datum.
///
/// Useful before terrain streams in, and for scenes that have no terrain at
/// all. Never returns `None`: it always has an opinion, by construction.
#[derive(Debug, Clone, Copy, Default)]
pub struct FlatGround(pub f64);

impl GroundHeight for FlatGround {
    fn height_at(&self, _lon: f64, _lat: f64) -> Option<f64> {
        Some(self.0)
    }
}

/// Raises `position` to sit at least `clearance` metres above the ground,
/// leaving it untouched when it already does.
///
/// Where the ground is unknown the position stands: refusing to move is the
/// honest response to not knowing, and a globe that jerked the camera upward
/// every time a tile was evicted would be worse than one that occasionally
/// clips. The eye rises along the geodetic normal, so longitude and latitude —
/// and therefore what is on screen — do not shift.
pub fn lift_above_ground(
    position: glam::DVec3,
    ground: &dyn GroundHeight,
    clearance: f64,
) -> glam::DVec3 {
    let g = crate::geo::ecef_to_geodetic(position);
    let Some(height) = ground.height_at(g.lon, g.lat) else {
        return position;
    };
    let floor = height + clearance;
    if g.height >= floor {
        return position;
    }
    crate::geo::geodetic_to_ecef(Geodetic {
        lon: g.lon,
        lat: g.lat,
        height: floor,
    })
}

/// Where a tile's ground is water, as its terrain source states it.
///
/// A coverage is a byte: `0` is land, `255` is water, and a value between
/// the two is a coast the source anti-aliased. The whole tile may be one
/// coverage, or a square grid of them laid over the tile the way an image
/// is: **row 0 is the north edge**, and each row runs west to east. That is
/// the opposite way to a mesh's `v`, which counts northward, and
/// [`WaterMask::coverage_at`] does the flip so that nobody else has to.
///
/// It is data a renderer reads — the quantized-mesh `watermask` extension
/// decodes to it — and nothing here says what water looks like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaterMask {
    /// The whole tile at one coverage.
    Uniform(u8),
    /// A grid of `side × side` coverages, row 0 the north edge, west to east.
    Grid {
        side: u32,
        coverage: std::sync::Arc<[u8]>,
    },
}

impl WaterMask {
    /// The coverage of land.
    pub const LAND: u8 = 0;
    /// The coverage of water.
    pub const WATER: u8 = 255;
    /// The smallest grid a cut makes: below this a coast is a few texels
    /// anyway, and a tile cut many levels below its source keeps that much
    /// rather than shrinking to nothing.
    pub const SMALLEST_CUT: u32 = 16;

    /// The water the mask shows, as the budget names it: open water for a
    /// tile of one coverage other than land, a shore for a grid (it has
    /// both, a grid of one value being collapsed), none for a tile all
    /// land.
    pub fn water(&self) -> Option<crate::budget::Water> {
        match self {
            Self::Uniform(c) if *c == Self::LAND => None,
            Self::Uniform(_) => Some(crate::budget::Water::Open),
            Self::Grid { .. } => Some(crate::budget::Water::Shore),
        }
    }

    /// A grid of `side × side` coverages, or `None` when `coverage` is not
    /// that many bytes. A grid of one value collapses to that value.
    pub fn grid(side: u32, coverage: impl Into<std::sync::Arc<[u8]>>) -> Option<Self> {
        let coverage = coverage.into();
        if side == 0 || coverage.len() != (side as usize).checked_mul(side as usize)? {
            return None;
        }
        Some(Self::Grid { side, coverage }.collapsed())
    }

    /// The one coverage of the whole tile, when it has one.
    pub fn uniform(&self) -> Option<u8> {
        match self {
            Self::Uniform(c) => Some(*c),
            Self::Grid { coverage, .. } => {
                let first = *coverage.first()?;
                coverage.iter().all(|c| *c == first).then_some(first)
            }
        }
    }

    /// Whether every texel is land.
    pub fn is_all_land(&self) -> bool {
        self.uniform() == Some(Self::LAND)
    }

    /// Whether every texel is water.
    pub fn is_all_water(&self) -> bool {
        self.uniform() == Some(Self::WATER)
    }

    /// The coverage at a place in the tile: `u` west to east, `v` south to
    /// north, both in `0..=1` — the mesh's own coordinates. The nearest
    /// texel, so that a mask reads the same here and in a shader that
    /// samples it unfiltered.
    pub fn coverage_at(&self, u: f64, v: f64) -> u8 {
        match self {
            Self::Uniform(c) => *c,
            Self::Grid { side, coverage } => {
                let last = side.saturating_sub(1) as f64;
                let col = (u * f64::from(*side)).floor().clamp(0.0, last) as usize;
                // Row 0 is the north edge, and `v` grows northward.
                let row = ((1.0 - v) * f64::from(*side)).floor().clamp(0.0, last) as usize;
                coverage[row * *side as usize + col]
            }
        }
    }

    /// The mask of the quadrant `step` wide whose south-west corner is at
    /// `(u0, v0)` — what a tile cut out of this one holds. Nearest texels,
    /// at a side that shrinks with the quadrant down to [`Self::SMALLEST_CUT`];
    /// a quadrant of one coverage comes back as that coverage.
    pub fn cut(&self, u0: f64, v0: f64, step: f64) -> Self {
        let Self::Grid { side, .. } = self else {
            return self.clone();
        };
        // Shrinks with the quadrant, to no less than the smallest cut, and
        // never beyond the grid it is cut from.
        let out = ((f64::from(*side) * step).round() as u32)
            .max(Self::SMALLEST_CUT)
            .min(*side);
        let n = out as usize;
        let mut coverage = Vec::with_capacity(n * n);
        for row in 0..n {
            let v = v0 + step * (1.0 - (row as f64 + 0.5) / n as f64);
            for col in 0..n {
                let u = u0 + step * (col as f64 + 0.5) / n as f64;
                coverage.push(self.coverage_at(u, v));
            }
        }
        Self::Grid {
            side: out,
            coverage: coverage.into(),
        }
        .collapsed()
    }

    /// The bytes it holds.
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Uniform(_) => 1,
            Self::Grid { coverage, .. } => coverage.len(),
        }
    }

    fn collapsed(self) -> Self {
        match self.uniform() {
            Some(c) => Self::Uniform(c),
            None => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::{ecef_to_geodetic, geodetic_to_ecef};

    struct NoIdea;
    impl GroundHeight for NoIdea {
        fn height_at(&self, _lon: f64, _lat: f64) -> Option<f64> {
            None
        }
    }

    fn at(height: f64) -> glam::DVec3 {
        geodetic_to_ecef(Geodetic {
            lon: 0.1,
            lat: 0.8,
            height,
        })
    }

    #[test]
    fn a_position_below_the_ground_is_lifted_to_the_clearance() {
        // Ground at 3000 m, 150 m clearance: an eye at 500 m is underground.
        let lifted = lift_above_ground(at(500.0), &FlatGround(3000.0), 150.0);
        assert!((ecef_to_geodetic(lifted).height - 3150.0).abs() < 1.0);
    }

    #[test]
    fn a_position_already_clear_is_untouched() {
        let start = at(9000.0);
        let lifted = lift_above_ground(start, &FlatGround(3000.0), 150.0);
        assert_eq!(lifted, start, "no nudging when already above");
    }

    #[test]
    fn lifting_preserves_longitude_and_latitude() {
        let before = ecef_to_geodetic(at(500.0));
        let after = ecef_to_geodetic(lift_above_ground(at(500.0), &FlatGround(3000.0), 150.0));
        assert!((after.lon - before.lon).abs() < 1e-12);
        assert!((after.lat - before.lat).abs() < 1e-12);
    }

    /// Unknown ground must not read as sea level, or a camera would be flung
    /// upward — or worse, allowed downward — wherever terrain has not streamed.
    #[test]
    fn unknown_ground_leaves_the_position_alone() {
        let start = at(-2000.0);
        assert_eq!(lift_above_ground(start, &NoIdea, 150.0), start);
    }
}

#[cfg(test)]
mod water_mask_tests {
    use super::WaterMask;

    /// A 32 × 32 grid whose north half is water: the first 16 rows, as an
    /// image counts them.
    fn north_half_water() -> WaterMask {
        let mut coverage = vec![WaterMask::LAND; 32 * 32];
        coverage[..16 * 32].fill(WaterMask::WATER);
        WaterMask::grid(32, coverage).expect("1024 bytes make a 32 × 32 grid")
    }

    #[test]
    fn the_first_row_is_the_north_edge_and_v_counts_northward() {
        let mask = north_half_water();
        assert_eq!(mask.coverage_at(0.5, 0.9), WaterMask::WATER);
        assert_eq!(mask.coverage_at(0.5, 0.1), WaterMask::LAND);
        // The edges themselves, which a clamp must keep inside the grid.
        assert_eq!(mask.coverage_at(0.0, 1.0), WaterMask::WATER);
        assert_eq!(mask.coverage_at(1.0, 0.0), WaterMask::LAND);
    }

    #[test]
    fn a_cut_quadrant_keeps_its_own_corner_of_the_grid() {
        let mask = north_half_water();
        // The north-east quadrant is all water, the south-west all land, and
        // a quadrant of one coverage is that coverage, not a grid of it.
        assert_eq!(
            mask.cut(0.5, 0.5, 0.5),
            WaterMask::Uniform(WaterMask::WATER)
        );
        assert_eq!(mask.cut(0.0, 0.0, 0.5), WaterMask::Uniform(WaterMask::LAND));
        // A quadrant that straddles the coast keeps it, at the smallest side.
        let west = mask.cut(0.0, 0.25, 0.5);
        assert!(matches!(west, WaterMask::Grid { side: 16, .. }), "{west:?}");
        assert_eq!(west.coverage_at(0.5, 0.9), WaterMask::WATER);
        assert_eq!(west.coverage_at(0.5, 0.1), WaterMask::LAND);
        // A grid smaller than the smallest cut is cut no smaller than itself.
        let small = WaterMask::grid(4, vec![0, 255, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
            .expect("a 4 × 4 grid");
        assert!(matches!(
            small.cut(0.0, 0.5, 0.5),
            WaterMask::Grid { side: 4, .. }
        ));
    }

    #[test]
    fn a_grid_of_one_value_is_that_value_and_a_wrong_length_is_refused() {
        assert_eq!(
            WaterMask::grid(2, vec![WaterMask::WATER; 4]),
            Some(WaterMask::Uniform(WaterMask::WATER))
        );
        assert!(WaterMask::grid(2, vec![0u8; 5]).is_none());
        assert!(WaterMask::grid(0, Vec::<u8>::new()).is_none());
        assert!(WaterMask::Uniform(WaterMask::LAND).is_all_land());
        assert!(!north_half_water().is_all_land());
        assert_eq!(north_half_water().byte_len(), 32 * 32);
    }
}
