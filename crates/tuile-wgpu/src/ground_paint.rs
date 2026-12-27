// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Colour a host lays over the ground: sheets of a stated piece of the map —
//! how steep a slope is, which way it faces, where a park ends — read
//! straight down onto whatever surface is drawn there and lit with it.
//!
//! A sheet is in Web Mercator, as every map tile is, so one is composed of
//! tiles without resampling. Each has its strength, stated every frame: a
//! film brings one up and takes another away.

use std::sync::Arc;

use glam::DVec3;
use tuile_core::geo::{geodetic_to_ecef, Geodetic};

use crate::paint_sheets::mips;

/// How many sheets lie over the ground at once.
pub const PAINT_SHEETS: usize = 4;

/// One sheet's texels, row by row from the north-west, RGBA, straight alpha,
/// sRGB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The sheets, all of one size over one piece of the map.
#[derive(Debug, Clone)]
pub struct GroundPaint {
    /// West, south, east, north, radians.
    pub bounds: [f64; 4],
    /// One to [`PAINT_SHEETS`] of them. Compared by address: another `Arc`
    /// is uploaded again.
    pub sheets: Arc<Vec<Sheet>>,
    /// How much of each is seen, 0 to 1, in the sheets' order: a later one
    /// lies over an earlier.
    pub strength: [f32; PAINT_SHEETS],
}

/// Why the sheets a host states are not laid over the ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PaintRefusal {
    /// The ground's stage has no texture unit left for them once the
    /// imagery and the sun's maps have theirs.
    #[error("this device has no texture unit left for the ground's paint")]
    NoUnit,
    /// No sheet, more than [`PAINT_SHEETS`], or sheets of several sizes.
    #[error("the ground's paint is one to four whole sheets of one size")]
    Sheets,
    /// A side past what the device binds.
    #[error("a sheet of the ground's paint is wider than this device's textures")]
    Side,
    /// Bounds that are not a piece of the map, or so wide a one that the
    /// shader would place a colour more than half a texel off.
    #[error("the ground's paint covers no piece of the map it can be placed on")]
    Bounds,
}

/// How the ground reads a host's sheets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintSheets {
    /// Not at all: the stage has no unit for them
    /// ([`crate::context::paint_unit`]).
    Unbound,
    Bound,
}

impl PaintSheets {
    pub(crate) fn of(paint_unit: bool) -> Self {
        if paint_unit {
            Self::Bound
        } else {
            Self::Unbound
        }
    }
}

/// `GroundPaint` of `shader.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct GroundPaintUniform {
    /// The middle of the sheets on the ellipsoid, from the render origin.
    pub anchor: [f32; 4],
    /// Its east, north and up; in `w` the tangent of its latitude, and one
    /// over its radii along the meridian and across it.
    pub east: [f32; 4],
    pub north: [f32; 4],
    pub up: [f32; 4],
    /// One over the sheets' width in longitude, over the cosine of the
    /// latitude, and over their height in Mercator's; then the square of how
    /// far from the anchor the ground under them ends, metres: past it, the
    /// other side of the globe included, nothing is read.
    pub map: [f32; 4],
    pub strength: [f32; 4],
}

fn mercator(lat: f64) -> f64 {
    (std::f64::consts::FRAC_PI_4 + lat / 2.0).tan().ln()
}

/// How far over or under the ellipsoid the Earth's ground stands at the
/// most, metres.
const GROUND_HEIGHT_M: f64 = 11_000.0;

impl GroundPaint {
    /// The GPU bytes the sheets hold, their mips with them.
    pub fn bytes(&self) -> u64 {
        let Some(sheet) = self.sheets.first() else {
            return 0;
        };
        let texels: u64 = (0..mips(sheet.width, sheet.height))
            .map(|mip| {
                u64::from((sheet.width >> mip).max(1)) * u64::from((sheet.height >> mip).max(1))
            })
            .sum();
        texels * 4 * self.sheets.len() as u64
    }

    /// Whether the sheets are ones a device of `most` texels a side can lay.
    pub(crate) fn check(&self, most: u32) -> Result<(), PaintRefusal> {
        let first = self.sheets.first().ok_or(PaintRefusal::Sheets)?;
        let (w, h) = (first.width, first.height);
        let whole = |s: &Sheet| {
            let texels = u64::from(w) * u64::from(h);
            s.width == w && s.height == h && s.rgba.len() as u64 == 4 * texels
        };
        if w == 0 || h == 0 || self.sheets.len() > PAINT_SHEETS || !self.sheets.iter().all(whole) {
            return Err(PaintRefusal::Sheets);
        }
        if w > most || h > most {
            return Err(PaintRefusal::Side);
        }
        if self.is_placed(w.max(h)) {
            Ok(())
        } else {
            Err(PaintRefusal::Bounds)
        }
    }

    /// The bounds' point at the shares `x` and `y` from the north-west, on
    /// the map, at `height`.
    fn point(&self, x: f64, y: f64, height: f64) -> DVec3 {
        let [west, south, east, north] = self.bounds;
        let m = mercator(north) + (mercator(south) - mercator(north)) * y;
        geodetic_to_ecef(Geodetic {
            lon: west + (east - west) * x,
            lat: 2.0 * m.exp().atan() - std::f64::consts::FRAC_PI_2,
            height,
        })
    }

    /// Whether the shader finds the bounds' edges, where its second order is
    /// farthest off, within half a texel of `side`.
    fn is_placed(&self, side: u32) -> bool {
        let [west, south, east, north] = self.bounds;
        let poles = std::f64::consts::FRAC_PI_2;
        if !(west < east && south < north && south > -poles && north < poles) {
            return false;
        }
        let origin = self.point(0.5, 0.5, 0.0);
        let uniform = self.uniform(origin);
        let edges = [0.0, 0.5, 1.0];
        edges.iter().all(|x| {
            edges.iter().all(|y| {
                let world = self.point(*x, *y, 0.0) - origin;
                let [u, v] = place(&uniform, world.as_vec3().to_array());
                let off = (f64::from(u) - x).hypot(f64::from(v) - y);
                off * f64::from(side) < 0.5
            })
        })
    }

    /// Whether anything of it is seen.
    pub fn is_seen(&self) -> bool {
        self.strength
            .iter()
            .zip(self.sheets.iter())
            .any(|(s, _)| *s > 0.0)
    }

    pub(crate) fn uniform(&self, origin: DVec3) -> GroundPaintUniform {
        let [west, south, east, north] = self.bounds;
        let (m0, m1) = (mercator(south), mercator(north));
        let lon = (west + east) / 2.0;
        let lat = 2.0 * ((m0 + m1) / 2.0).exp().atan() - std::f64::consts::FRAC_PI_2;
        let (sin, cos) = lat.sin_cos();
        let anchor = geodetic_to_ecef(Geodetic {
            lon,
            lat,
            height: 0.0,
        }) - origin;
        // WGS84's radii of curvature there.
        let (a, e2) = (6_378_137.0_f64, 6.694_379_990_14e-3_f64);
        let w2 = 1.0 - e2 * sin * sin;
        let across = a / w2.sqrt();
        let along = a * (1.0 - e2) / w2.powf(1.5);
        let v = |d: DVec3, w: f64| [d.x as f32, d.y as f32, d.z as f32, w as f32];
        // The ground under the sheets, as high or as deep as ground is.
        let reach = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
            .iter()
            .map(|(x, y)| (self.point(*x, *y, 0.0) - origin - anchor).length())
            .fold(0.0, f64::max)
            + GROUND_HEIGHT_M;
        let mut strength = self.strength.map(|s| s.clamp(0.0, 1.0));
        for s in strength.iter_mut().skip(self.sheets.len()) {
            *s = 0.0;
        }
        GroundPaintUniform {
            anchor: v(anchor, 0.0),
            east: v(DVec3::new(-lon.sin(), lon.cos(), 0.0), lat.tan()),
            north: v(
                DVec3::new(-sin * lon.cos(), -sin * lon.sin(), cos),
                1.0 / along,
            ),
            up: v(
                DVec3::new(cos * lon.cos(), cos * lon.sin(), sin),
                1.0 / across,
            ),
            map: [
                (1.0 / (east - west)) as f32,
                (1.0 / cos) as f32,
                (1.0 / (m1 - m0)) as f32,
                (reach * reach) as f32,
            ],
            strength,
        }
    }
}

/// The shader's own arithmetic (`paint_place`), in its own precision.
fn place(u: &GroundPaintUniform, world: [f32; 3]) -> [f32; 2] {
    let d: [f32; 3] = std::array::from_fn(|i| world[i] - u.anchor[i]);
    let dot = |v: [f32; 4]| d[0] * v[0] + d[1] * v[1] + d[2] * v[2];
    let (tan, inv_m, inv_n) = (u.east[3], u.north[3], u.up[3]);
    let (mut x, mut y, z) = (dot(u.east), dot(u.north), dot(u.up));
    let high = 1.0 / (1.0 + (z + (x * x + y * y) * 0.5 * inv_n) * inv_n);
    x *= high;
    y *= high;
    let lon = x * inv_n * u.map[1] * (1.0 + y * tan * inv_m);
    let lat = y * inv_m - 0.5 * x * x * tan * inv_n * inv_m;
    let m = lat * u.map[1] * (1.0 + 0.5 * lat * tan);
    [0.5 + lon * u.map[0], 0.5 - m * u.map[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fourteen kilometres of the Alps, one sheet `side` texels wide.
    fn alps(side: u32) -> GroundPaint {
        let r = f64::to_radians;
        GroundPaint {
            bounds: [r(6.20), r(44.94), r(6.38), r(45.07)],
            sheets: Arc::new(vec![Sheet {
                width: side,
                height: side,
                rgba: vec![0; 4 * (side * side) as usize],
            }]),
            strength: [1.0; 4],
        }
    }

    #[test]
    fn a_place_is_read_where_the_map_has_it_whatever_its_height() {
        let r = f64::to_radians;
        let paint = alps(1);
        let origin = geodetic_to_ecef(Geodetic {
            lon: r(6.21),
            lat: r(44.95),
            height: 4000.0,
        });
        let u = paint.uniform(origin);
        assert_eq!(
            u.strength,
            [1.0, 0.0, 0.0, 0.0],
            "a sheet that is not there is not read"
        );
        let [w, s, e, n] = paint.bounds;
        for i in 0..=4 {
            for j in 0..=4 {
                for height in [1500.0, 3980.0] {
                    let (fx, fy) = (f64::from(i) / 4.0, f64::from(j) / 4.0);
                    let lat = 2.0
                        * (mercator(n) + (mercator(s) - mercator(n)) * fy)
                            .exp()
                            .atan()
                        - std::f64::consts::FRAC_PI_2;
                    let p = geodetic_to_ecef(Geodetic {
                        lon: w + (e - w) * fx,
                        lat,
                        height,
                    }) - origin;
                    let got = place(&u, p.as_vec3().to_array());
                    let off = (f64::from(got[0]) - fx).hypot(f64::from(got[1]) - fy) * 4096.0;
                    assert!(off < 0.5, "{fx} {fy} at {height}: {off} texels");
                }
            }
        }
    }

    /// Ground that is not under the sheets is past their reach: the other
    /// side of the globe, where the second order means nothing, and a town
    /// away — and the ground under them, as high as ground is, is not.
    #[test]
    fn nothing_is_read_past_the_ground_under_the_sheets() {
        let paint = alps(4096);
        let anchor = paint.point(0.5, 0.5, 0.0);
        let u = paint.uniform(anchor);
        let read = |at: DVec3| (at - anchor).length_squared() < f64::from(u.map[3]);
        assert!(!read(-anchor));
        assert!(!read(paint.point(4.0, 0.5, 0.0)));
        assert!(read(paint.point(0.0, 1.0, 8_800.0)));
    }

    /// The sheets a device cannot lay are refused, each for its own reason,
    /// and bounds are refused where the shader would misplace them.
    #[test]
    fn sheets_that_cannot_be_laid_are_refused_by_name() {
        let paint = alps(64);
        assert_eq!(paint.check(8192), Ok(()));
        assert_eq!(paint.check(32), Err(PaintRefusal::Side));
        let with = |sheets: Vec<Sheet>| GroundPaint {
            sheets: Arc::new(sheets),
            ..paint.clone()
        };
        let one = paint.sheets[0].clone();
        let torn = Sheet {
            height: 63,
            ..one.clone()
        };
        for sheets in [vec![], vec![one.clone(); 5], vec![one, torn]] {
            assert_eq!(with(sheets).check(8192), Err(PaintRefusal::Sheets));
        }
        let over = |bounds| GroundPaint {
            bounds,
            ..paint.clone()
        };
        for bounds in [[0.1, 0.8, 0.1, 0.9], [0.0, 0.5, 1.0, 1.2]] {
            assert_eq!(over(bounds).check(8192), Err(PaintRefusal::Bounds));
        }
    }
}
