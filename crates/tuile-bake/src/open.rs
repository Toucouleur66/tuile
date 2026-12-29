// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Open sources: a globe baked with no account and no token.
//!
//! What a view from 70 or 300 kilometres needs is the whole planet imaged,
//! not a relief no camera that high can read. These are its two halves:
//!
//! - **`ELLIPSOID`**: terrain that is the WGS84 ellipsoid itself, every
//!   tile a regular grid at height zero, made here. Its curvature is the
//!   only relief there is to see from orbit.
//! - **[`BLUE_MARBLE`]**: NASA's *Blue Marble: Next Generation* (land
//!   surface, shallow water and shaded-relief bathymetry, cloud-free; a
//!   monthly composite, here the one GIBS serves by default), from NASA's
//!   Global Imagery Browse Services in Web Mercator, levels 0 to 8 (about
//!   600 m a pixel at the equator). **Public domain**: NASA imagery carries
//!   no copyright; GIBS asks to be credited — "Imagery: NASA Earth
//!   Observatory, Blue Marble: Next Generation, served by NASA EOSDIS GIBS".
//!
//! They are asked for by asset number like any other source, in a range no
//! ion asset uses, so a pack, a tile cache and a tile store name them as
//! they name every source.

use std::sync::Arc;

// The fetchers, the tile store's layers and the bake's own sources are a
// machine's: a page reads the night lights' plan and texels alone.
#[cfg(not(target_arch = "wasm32"))]
use bytes::Bytes;
#[cfg(not(target_arch = "wasm32"))]
use tuile_core::fetch::{Fetched, TileFetcher};
use tuile_core::geo::WGS84_A;
#[cfg(test)]
use tuile_core::geo::{geodetic_to_ecef, Geodetic};
use tuile_core::raster::{ImageryCoord, TilingScheme};
#[cfg(not(target_arch = "wasm32"))]
use tuile_core::raster::{ImageryProvider, RasterError};
// The ellipsoid and the empty ground are terrain made of no data, the
// terrain crate's own; a bake names them by asset number here.
pub use tuile_terrain::ellipsoid::{Ellipsoid, Nothing};
#[cfg(test)]
use tuile_terrain::ellipsoid::{ELLIPSOID_LEVELS, ELLIPSOID_STEPS};
#[cfg(test)]
use tuile_terrain::TileCoord;
#[cfg(not(target_arch = "wasm32"))]
use tuile_terrain::{LayerJson, TerrainSource};

#[cfg(not(target_arch = "wasm32"))]
use crate::globe::Sources;
#[cfg(not(target_arch = "wasm32"))]
use image::ImageEncoder as _;

/// Where a bake's ground comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ground {
    /// Cesium ion: its terrain and imagery assets (World Terrain and Bing
    /// Aerial unless the bake names others). Needs a token.
    #[default]
    Ion,
    /// The open Earth: the ellipsoid draped with NASA's Blue Marble. No
    /// token.
    OpenEarth,
    /// No ground at all: every frame baked through the same stages, its
    /// selection empty — a sky over the atmosphere's own smooth planet,
    /// what a sky is checked by. Only under a physical atmosphere.
    Empty,
}

impl Ground {
    /// From a command line's word: `ion`, `open-earth` or `empty`.
    pub fn parse(word: &str) -> Result<Self, String> {
        match word {
            "ion" => Ok(Self::Ion),
            "open-earth" => Ok(Self::OpenEarth),
            "empty" => Ok(Self::Empty),
            _ => Err(format!("ground is ion, open-earth or empty, not {word}")),
        }
    }

    /// Whether its sources need an ion token.
    pub fn needs_token(self) -> bool {
        self == Self::Ion
    }
}

// The open sources keep asset numbers of their own, in a range no ion asset
// uses: a tile cache and a tile store name every source's tiles by them.
// They are this module's; a bake chooses a [`Ground`].
/// The terrain that is the ellipsoid.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const ELLIPSOID: i64 = 1_000_000_001;
/// The terrain of no tile at all.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const NOTHING: i64 = 1_000_000_002;
/// NASA Blue Marble: Next Generation, its August 2004 composite, through
/// GIBS.
pub const BLUE_MARBLE: i64 = 1_000_000_101;
/// NASA Black Marble, its 2016 composite, through GIBS: the night lights, a
/// layer of the store a render reads whole ([`BlackMarble`]).
pub const BLACK_MARBLE: i64 = 1_000_000_201;

/// A layer of NASA's Global Imagery Browse Services, in Web Mercator.
#[cfg(not(target_arch = "wasm32"))]
pub struct Gibs<F> {
    fetcher: Arc<F>,
    layer: &'static str,
    /// The composite's date, pinned: another date is other imagery, under
    /// another asset number ([`BLUE_MARBLE`]).
    date: &'static str,
    extension: &'static str,
    maximum_level: u32,
}

#[cfg(not(target_arch = "wasm32"))]
impl<F: TileFetcher> Gibs<F> {
    /// Blue Marble: Next Generation.
    pub fn blue_marble(fetcher: Arc<F>) -> Self {
        Self {
            fetcher,
            layer: "BlueMarble_NextGeneration",
            date: "2004-08-01",
            extension: "jpeg",
            maximum_level: 8,
        }
    }

    /// The tile's address: GIBS's REST form, its date pinned, row from the
    /// north.
    pub fn url(&self, coord: ImageryCoord) -> String {
        format!(
            "https://gibs.earthdata.nasa.gov/wmts/epsg3857/best/{}/default/{}/GoogleMapsCompatible_Level{}/{}/{}/{}.{}",
            self.layer, self.date, self.maximum_level, coord.level, coord.y, coord.x, self.extension
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl<F: TileFetcher + 'static> ImageryProvider for Gibs<F> {
    fn tiling_scheme(&self) -> TilingScheme {
        TilingScheme {
            maximum_level: self.maximum_level,
            ..TilingScheme::web_mercator()
        }
    }

    async fn fetch_tile_bytes(&self, coord: ImageryCoord) -> Result<Fetched<Bytes>, RasterError> {
        let url = self
            .url(coord)
            .parse()
            .map_err(|e: url::ParseError| RasterError::Image(e.to_string()))?;
        Ok(self.fetcher.fetch_cacheable(&url).await?)
    }
}

/// The level of the store's geographic grid the whole Earth's night lights
/// are kept at, the coarse picture every film reads: sixteen by eight tiles,
/// 22.5° each, 5 120 by 2 560 texels, about 8 km a texel. The finest level
/// whose whole Earth fits a texture side every device has
/// ([`TEXTURE_SIDE`]): level 4 would be 10 240 across.
pub const NIGHT_LEVEL: u32 = 3;
/// The finest level the source serves: GIBS's `500m` tile matrix set stops
/// at its level 7 (160 by 80 tiles of 512), 0.0044° a texel, about 490 m
/// at the equator.
pub const NIGHT_FINEST: u32 = 7;
/// A night tile's side, in texels. At level `L` of the store's geographic
/// grid a tile is 180° / 2^L across, and at 320 texels its texel is
/// 0.5625° / 2^L — GIBS's own texel at its level `L`, both grids starting
/// at 180° W, 90° N: a tile of the store is GIBS's texels, cut out, never
/// resampled.
pub const NIGHT_SIDE: u32 = 320;
/// The side of a GIBS tile, in texels.
#[cfg(not(target_arch = "wasm32"))]
const GIBS_SIDE: u32 = 512;
/// The side of a 2D texture every device can make: WebGPU's default
/// `max_texture_dimension_2d`, which no adapter goes below. Structural: the
/// night lights are one texture.
pub const TEXTURE_SIDE: u32 = 8192;

/// The tiles across and down at [`NIGHT_LEVEL`].
pub fn night_grid() -> (u32, u32) {
    night_grid_at(NIGHT_LEVEL)
}

/// The tiles across and down of the store's geographic grid at `level`.
pub fn night_grid_at(level: u32) -> (u32, u32) {
    (2 << level, 1 << level)
}

/// The angle a tile of `level` spans, in radians, across and down.
fn tile_angle(level: u32) -> f64 {
    std::f64::consts::PI / f64::from(1u32 << level)
}

/// What a film's night lights may cost, as its specification sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NightSpec {
    /// The most texels the fine window over the film's ground may hold
    /// ([`NightWindow`]), beside the whole Earth's coarse picture: a byte
    /// each on the GPU, and the tiles the bake writes. The finest level
    /// whose window fits is the one read.
    pub texels: u64,
}

impl Default for NightSpec {
    /// 16 Mi texels: 16 MiB of texture, and enough for the source's finest
    /// level over all a camera a few kilometres up can see — its horizon,
    /// and the far relief past it, some 4.6° about it: at mid-latitudes a
    /// window of about nine million texels at level 7.
    fn default() -> Self {
        Self { texels: 16 << 20 }
    }
}

/// A rectangle of tiles at one level of the store's geographic grid, from
/// column `x0` eastwards (across the antimeridian if it must) and from row
/// `y0` southwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NightWindow {
    pub level: u32,
    pub x0: u32,
    pub y0: u32,
    pub across: u32,
    pub down: u32,
}

impl NightWindow {
    /// Its tiles, row by row, columns wrapped at the antimeridian.
    pub fn tiles(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let columns = night_grid_at(self.level).0;
        (0..self.down).flat_map(move |j| {
            (0..self.across).map(move |i| ((self.x0 + i) % columns, self.y0 + j))
        })
    }

    /// Its size in texels.
    pub fn size(&self) -> (u32, u32) {
        (self.across * NIGHT_SIDE, self.down * NIGHT_SIDE)
    }

    /// Its west edge's longitude, its north edge's latitude, and the
    /// longitudes and latitudes it spans, in radians.
    pub fn bounds(&self) -> [f64; 4] {
        let a = tile_angle(self.level);
        [
            -std::f64::consts::PI + f64::from(self.x0) * a,
            std::f64::consts::FRAC_PI_2 - f64::from(self.y0) * a,
            f64::from(self.across) * a,
            f64::from(self.down) * a,
        ]
    }

    /// Whether it fits `spec` and one texture beside the coarse picture.
    fn fits(&self, spec: &NightSpec) -> bool {
        let (width, height) = self.size();
        let coarse_height = night_grid().1 * NIGHT_SIDE;
        width <= TEXTURE_SIDE
            && height + coarse_height <= TEXTURE_SIDE
            && u64::from(width) * u64::from(height) <= spec.texels
    }
}

/// The night lights a film reads: the coarse picture's tiles any of its
/// cameras can see, and the window of a finer level over its ground, when a
/// camera of it resolves finer than the coarse picture and one fits its
/// [`NightSpec`]. The bake writes these tiles and the render reads them:
/// both work it out from the film's cameras by [`night_plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NightPlan {
    pub coarse: std::collections::BTreeSet<(u32, u32)>,
    pub window: Option<NightWindow>,
}

impl NightPlan {
    /// Every tile it names, `(level, x, y)`: the coarse ones, then the
    /// window's.
    pub fn tiles(&self) -> Vec<(u32, u32, u32)> {
        let mut all: Vec<_> = self
            .coarse
            .iter()
            .map(|&(x, y)| (NIGHT_LEVEL, x, y))
            .collect();
        if let Some(w) = &self.window {
            all.extend(w.tiles().map(|(x, y)| (w.level, x, y)));
        }
        all
    }
}

/// A level's texel on the ground, north to south, in metres.
fn texel_metres(level: u32) -> f64 {
    WGS84_A * tile_angle(level) / f64::from(NIGHT_SIDE)
}

/// How finely the boundary of a camera's ground is sampled: rays along each
/// edge of its frustum, points around each circle that bounds it. The
/// window is a rectangle of whole tiles over them; a point between two
/// samples that falls outside it reads the coarse picture, never a hole.
const EDGE_RAYS: u32 = 64;
const CIRCLE_POINTS: u32 = 256;

/// One camera of a film, as the night lights' plan sees it.
struct Sight {
    eye: glam::DVec3,
    forward: glam::DVec3,
    up: glam::DVec3,
    right: glam::DVec3,
    /// The half-angles' tangents, across and down.
    tan_x: f64,
    tan_y: f64,
    /// The angle a pixel spans.
    pixel: f64,
    /// The radius of the ground under it: the ellipsoid's there, the ground
    /// near enough a sphere over what one camera sees.
    radius: f64,
    /// The finest level its nearest ground resolves.
    resolves: u32,
}

impl Sight {
    fn of(pose: &tuile_tape::Frame, viewport: (f64, f64)) -> Self {
        let eye = glam::DVec3::from_array(pose.position);
        let g = tuile_core::geo::ecef_to_geodetic(eye);
        let ground =
            tuile_core::geo::geodetic_to_ecef(tuile_core::geo::Geodetic { height: 0.0, ..g });
        let forward = glam::DVec3::from_array(pose.direction).normalize_or_zero();
        let right = forward
            .cross(glam::DVec3::from_array(pose.up))
            .normalize_or_zero();
        let up = right.cross(forward);
        let (width, height) = (viewport.0.max(1.0), viewport.1.max(1.0));
        let tan_y = libm::tan(pose.fovy / 2.0);
        let pixel = pose.fovy / height;
        // The ground a pixel spans straight below, where the ground is
        // nearest; the level whose texel is no wider. Under the Earth's
        // surface, the finest.
        let below = g.height.max(0.0) * pixel;
        let finest = texel_metres(0) / below.max(f64::MIN_POSITIVE);
        let resolves = libm::ceil(libm::log2(finest)).clamp(0.0, f64::from(NIGHT_FINEST));
        Self {
            eye,
            forward,
            up,
            right,
            tan_x: tan_y * width / height,
            tan_y,
            pixel,
            radius: ground.length(),
            resolves: resolves as u32,
        }
    }

    /// Whether the ground point `p` is seen: above the horizon, within the
    /// frustum, and no further than `range`.
    fn sees(&self, p: glam::DVec3, range: f64) -> bool {
        let w = p - self.eye;
        let z = w.dot(self.forward);
        let slack = 1e-9 * self.radius;
        p.dot(self.eye) >= self.radius * self.radius - slack * self.radius
            && w.length() <= range * (1.0 + 1e-9)
            && z > 0.0
            && w.dot(self.right).abs() <= self.tan_x * z * (1.0 + 1e-9)
            && w.dot(self.up).abs() <= self.tan_y * z * (1.0 + 1e-9)
    }

    /// Where the ray from the eye along `dir` meets the ground, if it does.
    fn hit(&self, dir: glam::DVec3) -> Option<glam::DVec3> {
        let b = self.eye.dot(dir);
        let c = self.eye.length_squared() - self.radius * self.radius;
        let disc = b * b - c;
        if disc < 0.0 {
            return None;
        }
        let s = -b - disc.sqrt();
        (s > 0.0).then(|| self.eye + dir * s)
    }

    /// The points that bound the ground it sees no further than `range`:
    /// the frustum's edges on the ground, and the parts of the circles at
    /// that range and at the horizon within the frustum. With the pole it
    /// sees, if it sees one.
    fn bounds(&self, range: f64) -> (Vec<glam::DVec3>, [bool; 2]) {
        let mut points = Vec::new();
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        for (&a, &b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
            for i in 0..=EDGE_RAYS {
                let t = f64::from(i) / f64::from(EDGE_RAYS);
                let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                let dir =
                    (self.forward + self.right * (x * self.tan_x) + self.up * (y * self.tan_y))
                        .normalize();
                if let Some(p) = self.hit(dir) {
                    if (p - self.eye).length() <= range {
                        points.push(p);
                    }
                }
            }
        }
        let distance = self.eye.length();
        let nadir = self.eye / distance;
        let across = nadir.any_orthonormal_vector();
        let along = nadir.cross(across);
        let r = self.radius;
        let at_range = (r * r + distance * distance - range * range) / (2.0 * r * distance);
        for cos in [at_range.clamp(-1.0, 1.0), r / distance] {
            let sin = (1.0 - cos * cos).max(0.0).sqrt();
            for i in 0..CIRCLE_POINTS {
                let phi = std::f64::consts::TAU * f64::from(i) / f64::from(CIRCLE_POINTS);
                let p =
                    (nadir * cos + (across * libm::cos(phi) + along * libm::sin(phi)) * sin) * r;
                if self.sees(p, range) {
                    points.push(p);
                }
            }
        }
        let pole = |z: f64| self.sees(glam::DVec3::new(0.0, 0.0, z * r), range);
        (points, [pole(1.0), pole(-1.0)])
    }
}

/// The night lights the film whose cameras are `poses`, its picture
/// `viewport` pixels, reads under `spec`: see [`NightPlan`]. The window's
/// level is the finest a camera resolves whose window fits the spec; the
/// window holds the ground the cameras see where a texel of that level
/// spans a pixel or more — nearer, the level shows what the picture can
/// resolve; further, its texels would be finer than the pixels and the
/// coarse picture is read. None when no camera resolves finer than the
/// coarse picture: a film from far enough reads what it always read.
pub fn night_plan(
    poses: &[tuile_tape::Frame],
    viewport: (f64, f64),
    spec: &NightSpec,
) -> NightPlan {
    let sights: Vec<Sight> = poses.iter().map(|p| Sight::of(p, viewport)).collect();
    let finest = sights.iter().map(|s| s.resolves).max().unwrap_or(0);
    let window = (NIGHT_LEVEL + 1..=finest)
        .rev()
        .filter_map(|level| window_at(level, &sights))
        .find(|w| w.fits(spec));
    NightPlan {
        coarse: night_footprint(poses),
        window,
    }
}

/// The smallest window of `level` that holds the ground any of `sights`
/// sees where a texel of `level` spans a pixel or more: its rows from the
/// northernmost to the southernmost, its columns all but the widest run
/// none sees. None if none sees any.
fn window_at(level: u32, sights: &[Sight]) -> Option<NightWindow> {
    use std::f64::consts::{FRAC_PI_2, PI};
    let (columns, rows) = night_grid_at(level);
    let a = tile_angle(level);
    let row_of = |lat: f64| (libm::floor((FRAC_PI_2 - lat) / a).max(0.0) as u32).min(rows - 1);
    let column_of = |lon: f64| (libm::floor((lon + PI) / a).max(0.0) as u32).min(columns - 1);
    let mut seen = vec![false; columns as usize];
    let (mut north, mut south) = (rows, 0);
    for sight in sights {
        let range = texel_metres(level) / sight.pixel;
        let (points, poles) = sight.bounds(range);
        if points.is_empty() && !poles.contains(&true) {
            continue;
        }
        let places: Vec<(f64, f64)> = points
            .iter()
            .map(|&p| {
                let g = tuile_core::geo::ecef_to_geodetic(p);
                (g.lon, g.lat)
            })
            .collect();
        for &(_, lat) in &places {
            north = north.min(row_of(lat));
            south = south.max(row_of(lat));
        }
        if poles[0] {
            north = 0;
        }
        if poles[1] {
            south = rows - 1;
        }
        if poles.contains(&true) {
            seen.fill(true);
            continue;
        }
        // The arc of longitudes the points span: all but the widest gap
        // between two of them, round the antimeridian.
        let mut lons: Vec<f64> = places.iter().map(|&(lon, _)| lon).collect();
        lons.sort_by(f64::total_cmp);
        let gap_after = (0..lons.len())
            .max_by(|&i, &j| {
                let gap = |k: usize| {
                    let next = lons[(k + 1) % lons.len()];
                    (next - lons[k]).rem_euclid(std::f64::consts::TAU)
                };
                gap(i).total_cmp(&gap(j))
            })
            .unwrap_or(0);
        let (west, east) = (lons[(gap_after + 1) % lons.len()], lons[gap_after]);
        let (first, last) = (column_of(west), column_of(east));
        let mut c = first;
        loop {
            seen[c as usize] = true;
            if c == last {
                break;
            }
            c = (c + 1) % columns;
        }
    }
    if north > south {
        return None;
    }
    // The widest run of columns none sees, round the antimeridian.
    let (mut gap_start, mut gap) = (0u32, 0u32);
    let mut run = 0u32;
    for i in 0..2 * columns {
        if seen[(i % columns) as usize] {
            run = 0;
        } else {
            run += 1;
            if run > gap && run <= columns {
                gap = run;
                gap_start = i + 1 - run;
            }
        }
    }
    Some(NightWindow {
        level,
        x0: (gap_start + gap) % columns,
        y0: north,
        across: columns - gap,
        down: south - north + 1,
    })
}

/// A grey picture, one byte a texel, row 0 at its north edge.
#[derive(Clone, PartialEq)]
pub struct Mosaic {
    pub width: u32,
    pub height: u32,
    pub luma: Vec<u8>,
}

impl std::fmt::Debug for Mosaic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mosaic({}x{})", self.width, self.height)
    }
}

/// The Earth at night: NASA's *Black Marble* (VIIRS Day/Night Band, 2016
/// composite), from GIBS on its geographic grid — the whole Earth at
/// [`NIGHT_LEVEL`], and the film's ground at the finer level of its
/// [`NightPlan`]'s window. **Public domain** (NASA Earth Observatory);
/// credit "Imagery: NASA Earth Observatory, Black Marble 2016, served by
/// NASA EOSDIS GIBS".
#[derive(Debug, Clone, PartialEq)]
pub struct NightLights {
    /// The whole Earth: row 0 at the north pole, column 0 at the
    /// antimeridian.
    pub coarse: Mosaic,
    /// The window's texels, row 0 at its north edge, column 0 at its west.
    pub window: Option<(NightWindow, Mosaic)>,
}

/// The night lights as one texture: the coarse picture at its top left,
/// the window under it, and where each is.
#[derive(Debug, Clone, PartialEq)]
pub struct NightAtlas {
    pub width: u32,
    pub height: u32,
    pub luma: Vec<u8>,
    /// The window's west edge and north edge, and the longitudes and
    /// latitudes it spans, in radians; all nought for none.
    pub window: [f32; 4],
    /// The share of the texture's width and height the coarse picture
    /// takes, then the window's.
    pub shares: [f32; 4],
}

/// One tile's texels out of its grey PNG, checked for its side.
fn tile_luma(png: &[u8], at: (u32, u32, u32)) -> Result<Vec<u8>, String> {
    let (level, x, y) = at;
    let grey = image::load_from_memory(png)
        .map_err(|e| format!("night tile {level}/{x}/{y}: {e}"))?
        .to_luma8();
    if grey.dimensions() != (NIGHT_SIDE, NIGHT_SIDE) {
        return Err(format!(
            "night tile {level}/{x}/{y} is {:?}, not {NIGHT_SIDE} square",
            grey.dimensions()
        ));
    }
    Ok(grey.into_raw())
}

/// Copies a tile's texels into `mosaic` at tile column `i`, row `j`.
fn place(mosaic: &mut Mosaic, i: u32, j: u32, texels: &[u8]) {
    for (row, line) in texels.chunks(NIGHT_SIDE as usize).enumerate() {
        let at = ((j * NIGHT_SIDE + row as u32) * mosaic.width + i * NIGHT_SIDE) as usize;
        mosaic.luma[at..at + NIGHT_SIDE as usize].copy_from_slice(line);
    }
}

impl NightLights {
    /// Put together from the store's tiles of `plan`: `tile(level, x, y)`
    /// gives a tile's bytes, `None` where the store holds none. A coarse
    /// tile it does not hold is one no camera of the film could see, left
    /// dark; a window tile it does not hold is the coarse picture's there,
    /// never a hole.
    pub fn from_tiles(
        plan: &NightPlan,
        mut tile: impl FnMut(u32, u32, u32) -> Option<Vec<u8>>,
    ) -> Result<Self, String> {
        let (across, down) = night_grid();
        let mut coarse = Mosaic {
            width: across * NIGHT_SIDE,
            height: down * NIGHT_SIDE,
            luma: vec![0; (across * NIGHT_SIDE * down * NIGHT_SIDE) as usize],
        };
        for y in 0..down {
            for x in 0..across {
                if let Some(png) = tile(NIGHT_LEVEL, x, y) {
                    place(&mut coarse, x, y, &tile_luma(&png, (NIGHT_LEVEL, x, y))?);
                }
            }
        }
        let window = match plan.window {
            None => None,
            Some(w) => {
                let (width, height) = w.size();
                let mut fine = Mosaic {
                    width,
                    height,
                    luma: vec![0; (width * height) as usize],
                };
                for (n, (x, y)) in w.tiles().enumerate() {
                    let (i, j) = (n as u32 % w.across, n as u32 / w.across);
                    let texels = match tile(w.level, x, y) {
                        Some(png) => tile_luma(&png, (w.level, x, y))?,
                        None => coarse.under(w.level, x, y),
                    };
                    place(&mut fine, i, j, &texels);
                }
                Some((w, fine))
            }
        };
        Ok(Self { coarse, window })
    }

    /// The tile `(x, y)` of [`NIGHT_LEVEL`], cut out of the coarse picture:
    /// a grey PNG, as the store keeps it.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn tile_png(&self, x: u32, y: u32) -> Result<Vec<u8>, String> {
        let mut cut = Vec::with_capacity((NIGHT_SIDE * NIGHT_SIDE) as usize);
        for row in 0..NIGHT_SIDE {
            let at = ((y * NIGHT_SIDE + row) * self.coarse.width + x * NIGHT_SIDE) as usize;
            cut.extend_from_slice(&self.coarse.luma[at..at + NIGHT_SIDE as usize]);
        }
        grey_png(&cut)
    }

    /// The one texture a renderer binds: the coarse picture alone when
    /// there is no window — the texture the night lights always were — else
    /// the window under it.
    pub fn atlas(&self) -> NightAtlas {
        let Some((w, fine)) = &self.window else {
            return NightAtlas {
                width: self.coarse.width,
                height: self.coarse.height,
                luma: self.coarse.luma.clone(),
                window: [0.0; 4],
                shares: [1.0, 1.0, 0.0, 0.0],
            };
        };
        let width = self.coarse.width.max(fine.width);
        let height = self.coarse.height + fine.height;
        let mut luma = vec![0u8; (width * height) as usize];
        for (row, line) in self
            .coarse
            .luma
            .chunks(self.coarse.width as usize)
            .chain(fine.luma.chunks(fine.width as usize))
            .enumerate()
        {
            let at = row * width as usize;
            luma[at..at + line.len()].copy_from_slice(line);
        }
        let share = |part: u32, whole: u32| (f64::from(part) / f64::from(whole)) as f32;
        NightAtlas {
            width,
            height,
            luma,
            window: w.bounds().map(|v| v as f32),
            shares: [
                share(self.coarse.width, width),
                share(self.coarse.height, height),
                share(fine.width, width),
                share(fine.height, height),
            ],
        }
    }
}

impl Mosaic {
    /// The tile `(x, y)` of `level`'s texels, as this coarse picture shows
    /// them there: each texel's centre sampled between its four nearest,
    /// as a renderer's filtering samples the coarse picture.
    fn under(&self, level: u32, x: u32, y: u32) -> Vec<u8> {
        let scale = f64::from(1u32 << (level - NIGHT_LEVEL));
        let texel = |c: i64, r: i64| -> f64 {
            let c = c.rem_euclid(i64::from(self.width));
            let r = r.clamp(0, i64::from(self.height) - 1);
            f64::from(self.luma[(r * i64::from(self.width) + c) as usize])
        };
        let mut out = Vec::with_capacity((NIGHT_SIDE * NIGHT_SIDE) as usize);
        for row in 0..NIGHT_SIDE {
            let v = (f64::from(y * NIGHT_SIDE + row) + 0.5) / scale - 0.5;
            let (r0, fy) = (libm::floor(v), v - libm::floor(v));
            for col in 0..NIGHT_SIDE {
                let u = (f64::from(x * NIGHT_SIDE + col) + 0.5) / scale - 0.5;
                let (c0, fx) = (libm::floor(u), u - libm::floor(u));
                let (c0, r0) = (c0 as i64, r0 as i64);
                let top = texel(c0, r0) * (1.0 - fx) + texel(c0 + 1, r0) * fx;
                let bottom = texel(c0, r0 + 1) * (1.0 - fx) + texel(c0 + 1, r0 + 1) * fx;
                out.push(libm::round(top * (1.0 - fy) + bottom * fy) as u8);
            }
        }
        out
    }
}

/// `texels`, a tile's, as a grey PNG.
#[cfg(not(target_arch = "wasm32"))]
fn grey_png(texels: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(texels, NIGHT_SIDE, NIGHT_SIDE, image::ExtendedColorType::L8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// A store tile's texels, `(level, x, y)` to [`NIGHT_SIDE`] squared bytes,
/// row by row from its north edge.
pub type GivenNight = Arc<dyn Fn(u32, u32, u32) -> Vec<u8> + Send + Sync>;

/// Where a bake takes the night lights from.
#[derive(Clone)]
pub enum NightLightsSource {
    /// NASA's GIBS, through the bake's cache.
    Gibs,
    /// Texels in hand: a test's, which reaches no network.
    Given(GivenNight),
}

impl std::fmt::Debug for NightLightsSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gibs => f.write_str("Gibs"),
            Self::Given(_) => f.write_str("Given"),
        }
    }
}

/// The night lights as a source: the store's geographic grid from
/// [`NIGHT_LEVEL`] to [`NIGHT_FINEST`], each tile cut from the one to four
/// GIBS tiles under it. The bake asks it through the tile store, as any
/// source, so that its tiles are written there by the same writer
/// ([`publish_night_layer`]).
#[cfg(not(target_arch = "wasm32"))]
pub struct BlackMarble {
    from: NightFrom,
}

#[cfg(not(target_arch = "wasm32"))]
enum NightFrom {
    Gibs {
        cache_dir: Option<std::path::PathBuf>,
        http: tokio::sync::OnceCell<tuile_native_fetchers::NativeHttp>,
    },
    Given(GivenNight),
}

#[cfg(not(target_arch = "wasm32"))]
impl BlackMarble {
    /// Fetched from GIBS, through the cache under `cache_dir`, a GIBS tile
    /// when a store tile over it is first asked for.
    pub fn from_gibs(cache_dir: Option<std::path::PathBuf>) -> Self {
        Self {
            from: NightFrom::Gibs {
                cache_dir,
                http: tokio::sync::OnceCell::new(),
            },
        }
    }

    /// Of texels already in hand (a test's).
    pub fn of(given: GivenNight) -> Self {
        Self {
            from: NightFrom::Given(given),
        }
    }

    /// The source `source` names.
    pub fn from_source(source: &NightLightsSource, cache_dir: Option<std::path::PathBuf>) -> Self {
        match source {
            NightLightsSource::Gibs => Self::from_gibs(cache_dir),
            NightLightsSource::Given(given) => Self::of(given.clone()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl ImageryProvider for BlackMarble {
    fn tiling_scheme(&self) -> TilingScheme {
        TilingScheme {
            tile_size: NIGHT_SIDE,
            minimum_level: NIGHT_LEVEL,
            maximum_level: NIGHT_FINEST,
            ..TilingScheme::geographic()
        }
    }

    async fn fetch_tile_bytes(&self, coord: ImageryCoord) -> Result<Fetched<Bytes>, RasterError> {
        let level = coord.level;
        let (across, down) = night_grid_at(level.min(NIGHT_FINEST));
        if !(NIGHT_LEVEL..=NIGHT_FINEST).contains(&level)
            || coord.x >= u64::from(across)
            || coord.y >= u64::from(down)
        {
            return Err(RasterError::Image(format!(
                "the night lights are kept at levels {NIGHT_LEVEL} to {NIGHT_FINEST}, not {coord:?}"
            )));
        }
        let (x, y) = (coord.x as u32, coord.y as u32);
        let texels = match &self.from {
            NightFrom::Given(given) => given(level, x, y),
            NightFrom::Gibs { cache_dir, http } => {
                let http = http
                    .get_or_try_init(|| night_http(cache_dir.clone()))
                    .await
                    .map_err(RasterError::Image)?;
                gibs_cut(http, level, x, y)
                    .await
                    .map_err(RasterError::Image)?
            }
        };
        if texels.len() != (NIGHT_SIDE * NIGHT_SIDE) as usize {
            return Err(RasterError::Image(format!(
                "night tile {level}/{x}/{y}: {} texels, not {NIGHT_SIDE} squared",
                texels.len()
            )));
        }
        Ok(Fetched::undated(Bytes::from(
            grey_png(&texels).map_err(RasterError::Image)?,
        )))
    }
}

/// The night tiles of [`NIGHT_LEVEL`] any of `poses` can see: those within
/// its horizon, and a margin, of where it stands.
pub fn night_footprint(poses: &[tuile_tape::Frame]) -> std::collections::BTreeSet<(u32, u32)> {
    let scheme = TilingScheme::geographic();
    let (across, down) = night_grid();
    let mut seen = std::collections::BTreeSet::new();
    for pose in poses {
        let g = tuile_core::geo::ecef_to_geodetic(glam::DVec3::from_array(pose.position));
        // The horizon's angle at the Earth's centre, and a margin so that a
        // tile just past it is kept.
        let reach = libm::acos(WGS84_A / (WGS84_A + g.height.max(0.0))) + 0.05;
        for y in 0..down {
            for x in 0..across {
                let rect = scheme.tile_rect(ImageryCoord {
                    level: NIGHT_LEVEL,
                    x: u64::from(x),
                    y: u64::from(y),
                });
                // The point of the tile nearest the eye, then its angle.
                let lat = g.lat.clamp(rect.south, rect.north);
                let lon = if g.lon >= rect.west && g.lon <= rect.east {
                    g.lon
                } else {
                    let to = |l: f64| {
                        let d = (l - g.lon).rem_euclid(std::f64::consts::TAU);
                        d.min(std::f64::consts::TAU - d)
                    };
                    if to(rect.west) <= to(rect.east) {
                        rect.west
                    } else {
                        rect.east
                    }
                };
                let cos = libm::sin(g.lat) * libm::sin(lat)
                    + libm::cos(g.lat) * libm::cos(lat) * libm::cos(lon - g.lon);
                if libm::acos(cos.clamp(-1.0, 1.0)) <= reach {
                    seen.insert((x, y));
                }
            }
        }
    }
    seen
}

/// Writes the night tiles of `plan` into the tile store `store` through
/// `source`, as the store keeps any source's tiles: a tile it holds already
/// is read, not made again. Returns how many there are.
#[cfg(not(target_arch = "wasm32"))]
pub async fn publish_night_layer(
    store: Arc<dyn tuile_core::storage::ContentStore>,
    source: BlackMarble,
    plan: &NightPlan,
) -> Result<usize, String> {
    let cached = tuile_core::raster::CachedImagery::new(
        source,
        store,
        crate::source_namespace(BLACK_MARBLE),
    );
    let tiles = plan.tiles();
    for &(level, x, y) in &tiles {
        cached
            .fetch_tile_bytes(ImageryCoord {
                level,
                x: u64::from(x),
                y: u64::from(y),
            })
            .await
            .map_err(|e| format!("night tile {level}/{x}/{y}: {e}"))?;
    }
    Ok(tiles.len())
}

/// The night lights' layer in the tile store.
#[cfg(not(target_arch = "wasm32"))]
pub fn black_marble_layer() -> tuile_tile_server::LayerDef {
    tuile_tile_server::LayerDef {
        name: crate::source_namespace(BLACK_MARBLE),
        grid: tuile_tile_server::Grid::Geographic,
        tile_type: "png".into(),
        tile_compression: "none".into(),
        zone_level: 9,
        expiry_days: None,
        content_type: "image/png".into(),
        index: false,
        licence: Some("Public domain (NASA)".into()),
        attribution: Some(
            "Imagery: NASA Earth Observatory, Black Marble 2016, served by NASA EOSDIS GIBS".into(),
        ),
        derived_from: None,
    }
}

/// The address of GIBS's tile `(row, col)` of its `level`: the layer, its
/// 2016 composite and its `500m` tile matrix set pinned.
#[cfg(not(target_arch = "wasm32"))]
fn gibs_url(level: u32, row: u32, col: u32) -> String {
    format!(
        "https://gibs.earthdata.nasa.gov/wmts/epsg4326/best/VIIRS_Black_Marble/default/2016-01-01/500m/{level}/{row}/{col}.png"
    )
}

/// The client the night lights are fetched with, through the cache under
/// `cache_dir`.
#[cfg(not(target_arch = "wasm32"))]
async fn night_http(
    cache_dir: Option<std::path::PathBuf>,
) -> Result<tuile_native_fetchers::NativeHttp, String> {
    let transport = tuile_native_fetchers::TransportConfig {
        retry: tuile_native_fetchers::RetryConfig::patient(),
        ..match &cache_dir {
            Some(dir) => tuile_native_fetchers::TransportConfig::at(dir),
            None => tuile_native_fetchers::TransportConfig::at(
                tuile_native_fetchers::default_cache_dir(),
            ),
        }
    };
    tuile_native_fetchers::NativeHttp::with_transport(transport)
        .await
        .map_err(|e| e.to_string())
}

/// The GIBS tiles, `(row, col)`, a store tile `(x, y)` of the same level
/// lies over: the texels of both grids are the same, GIBS's tiles 512 and
/// the store's 320 of them.
#[cfg(not(target_arch = "wasm32"))]
fn gibs_tiles_under(x: u32, y: u32) -> impl Iterator<Item = (u32, u32)> {
    let span =
        |t: u32| (t * NIGHT_SIDE / GIBS_SIDE)..=((t * NIGHT_SIDE + NIGHT_SIDE - 1) / GIBS_SIDE);
    span(y).flat_map(move |row| span(x).map(move |col| (row, col)))
}

/// The store tile `(x, y)` of `level`, cut out of the GIBS tiles it lies
/// over, fetched through `http`'s cache.
#[cfg(not(target_arch = "wasm32"))]
async fn gibs_cut(
    http: &tuile_native_fetchers::NativeHttp,
    level: u32,
    x: u32,
    y: u32,
) -> Result<Vec<u8>, String> {
    let mut cut = vec![0u8; (NIGHT_SIDE * NIGHT_SIDE) as usize];
    let (left, top) = (x * NIGHT_SIDE, y * NIGHT_SIDE);
    for (row, col) in gibs_tiles_under(x, y) {
        let url = gibs_url(level, row, col);
        let parsed: url::Url = url.parse().map_err(|e: url::ParseError| e.to_string())?;
        let bytes = http
            .fetch_cacheable(&parsed)
            .await
            .map_err(|e| format!("{url}: {e}"))?
            .value;
        let tile = image::load_from_memory(&bytes)
            .map_err(|e| format!("{url}: {e}"))?
            .to_luma8();
        if tile.dimensions() != (GIBS_SIDE, GIBS_SIDE) {
            return Err(format!(
                "{url} is {:?}, not {GIBS_SIDE} square",
                tile.dimensions()
            ));
        }
        copy_overlap(
            &mut cut,
            (left, top),
            tile.as_raw(),
            (col * GIBS_SIDE, row * GIBS_SIDE),
        );
    }
    Ok(cut)
}

/// Copies into `cut`, a store tile whose north-west texel is `at`, the
/// texels it shares with `gibs`, a GIBS tile whose north-west texel is
/// `from` — both in the level's whole grid of texels.
#[cfg(not(target_arch = "wasm32"))]
fn copy_overlap(cut: &mut [u8], at: (u32, u32), gibs: &[u8], from: (u32, u32)) {
    let columns = at.0.max(from.0)..(at.0 + NIGHT_SIDE).min(from.0 + GIBS_SIDE);
    for t in at.1.max(from.1)..(at.1 + NIGHT_SIDE).min(from.1 + GIBS_SIDE) {
        let dst = ((t - at.1) * NIGHT_SIDE + columns.start - at.0) as usize;
        let src = ((t - from.1) * GIBS_SIDE + columns.start - from.0) as usize;
        let n = columns.len();
        cut[dst..dst + n].copy_from_slice(&gibs[src..src + n]);
    }
}

/// The tile store's layers of the sources `ground` reads, declared with
/// their licence and credit: their tiles are kept as any source's. For ion,
/// `ion` names the terrain and imagery assets the bake reads; only the
/// default two are known well enough to declare, the others are left to a
/// store that already describes them. A layer a store already has is never
/// redeclared ([`crate::tiles::Tiles::from_env_with_layers`]).
/// Whether the imagery asset `asset` is one of the open sources': it can
/// drape ion's terrain as well as the open ellipsoid.
pub fn is_open_imagery(asset: i64) -> bool {
    asset == BLUE_MARBLE
}

/// Blue Marble's layer in the tile store.
#[cfg(not(target_arch = "wasm32"))]
fn blue_marble_layer() -> tuile_tile_server::LayerDef {
    tuile_tile_server::LayerDef {
        name: crate::source_namespace(BLUE_MARBLE),
        grid: tuile_tile_server::Grid::WebMercator,
        tile_type: "jpeg".into(),
        tile_compression: "none".into(),
        zone_level: 10,
        expiry_days: None,
        content_type: "image/jpeg".into(),
        index: false,
        licence: Some("Public domain (NASA)".into()),
        attribution: Some(
            "Imagery: NASA Earth Observatory, Blue Marble: Next Generation, served by NASA EOSDIS GIBS"
                .into(),
        ),
        derived_from: None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn store_layers(ground: Ground, ion: (i64, Option<i64>)) -> Vec<tuile_tile_server::LayerDef> {
    use tuile_tile_server::{Grid, LayerDef};
    let terrain = |asset: i64| LayerDef {
        name: crate::source_namespace(asset),
        grid: Grid::Geographic,
        tile_type: "other".into(),
        tile_compression: "none".into(),
        zone_level: 9,
        expiry_days: None,
        content_type: "application/vnd.quantized-mesh".into(),
        index: false,
        licence: Some("CC0-1.0 (made by tuile: the WGS84 ellipsoid)".into()),
        attribution: None,
        derived_from: None,
    };
    match ground {
        Ground::Ion => {
            let proprietary = || Some("Proprietary: the source's terms of service".into());
            let mut layers = Vec::new();
            if ion.0 == crate::CESIUM_WORLD_TERRAIN {
                layers.push(LayerDef {
                    licence: proprietary(),
                    content_type: "application/vnd.quantized-mesh".into(),
                    ..terrain(ion.0)
                });
            }
            if ion.1.is_some_and(is_open_imagery) {
                layers.push(blue_marble_layer());
            }
            if ion.1 == Some(crate::BING_AERIAL) {
                layers.push(LayerDef {
                    name: crate::source_namespace(crate::BING_AERIAL),
                    grid: Grid::WebMercator,
                    tile_type: "jpeg".into(),
                    tile_compression: "none".into(),
                    zone_level: 10,
                    expiry_days: None,
                    content_type: "image/jpeg".into(),
                    index: false,
                    licence: proprietary(),
                    // Credited per view, as the source's session lists it.
                    attribution: None,
                    derived_from: None,
                });
            }
            layers
        }
        Ground::Empty => vec![terrain(NOTHING)],
        Ground::OpenEarth => vec![terrain(ELLIPSOID), blue_marble_layer()],
    }
}

/// The open sources, answering by asset number.
#[cfg(not(target_arch = "wasm32"))]
pub struct OpenSources {
    cache_dir: Option<std::path::PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl OpenSources {
    pub fn new(cache_dir: Option<std::path::PathBuf>) -> Self {
        Self { cache_dir }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl Sources for OpenSources {
    async fn terrain(&self, asset: i64) -> Result<(LayerJson, Arc<dyn TerrainSource>), String> {
        match asset {
            ELLIPSOID => Ok((Ellipsoid::layer(), Arc::new(Ellipsoid))),
            NOTHING => Ok((Nothing::layer(), Arc::new(Nothing))),
            other => Err(format!("terrain asset {other} is not an open source")),
        }
    }

    async fn imagery(&self, asset: i64) -> Result<Arc<dyn ImageryProvider>, String> {
        match asset {
            BLUE_MARBLE => {
                let transport = tuile_native_fetchers::TransportConfig {
                    retry: tuile_native_fetchers::RetryConfig::patient(),
                    ..match &self.cache_dir {
                        Some(dir) => tuile_native_fetchers::TransportConfig::at(dir),
                        None => tuile_native_fetchers::TransportConfig::at(
                            tuile_native_fetchers::default_cache_dir(),
                        ),
                    }
                };
                let http = tuile_native_fetchers::NativeHttp::with_transport(transport)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(Arc::new(Gibs::blue_marble(Arc::new(http))))
            }
            other => Err(format!("imagery asset {other} is not an open source")),
        }
    }
}

/// Where a point of an ellipsoid tile is, for tests.
#[cfg(all(test, not(target_arch = "wasm32")))]
fn on_ellipsoid(p: glam::DVec3) -> f64 {
    tuile_core::geo::ecef_to_geodetic(p).height
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// A night mosaic whose every texel says where it is.
    pub(crate) fn patterned_night() -> NightLights {
        let (across, down) = night_grid();
        let (width, height) = (across * NIGHT_SIDE, down * NIGHT_SIDE);
        let luma = (0..width * height)
            .map(|n| ((n % width) / 7 + (n / width) / 3) as u8)
            .collect();
        NightLights {
            coarse: Mosaic {
                width,
                height,
                luma,
            },
            window: None,
        }
    }

    /// A texel of the whole grid of `level`, saying where it is.
    fn patterned_texel(level: u32, column: u32, row: u32) -> u8 {
        (column.wrapping_mul(31) ^ row.wrapping_mul(17) ^ level.wrapping_mul(101)) as u8
    }

    /// A store tile of [`patterned_texel`]s.
    fn patterned_tile(level: u32, x: u32, y: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((NIGHT_SIDE * NIGHT_SIDE) as usize);
        for row in 0..NIGHT_SIDE {
            for col in 0..NIGHT_SIDE {
                out.push(patterned_texel(
                    level,
                    x * NIGHT_SIDE + col,
                    y * NIGHT_SIDE + row,
                ));
            }
        }
        out
    }

    /// A camera at `height` over `lon`, `lat` (degrees), looking north 25°
    /// below the horizontal, a field of 1 rad down.
    fn eye(lon: f64, lat: f64, height: f64) -> tuile_tape::Frame {
        looking(lon, lat, height, -25.0)
    }

    /// The same, its view `pitch` degrees over the horizontal.
    fn looking(lon: f64, lat: f64, height: f64, pitch: f64) -> tuile_tape::Frame {
        let at = Geodetic {
            lon: lon.to_radians(),
            lat: lat.to_radians(),
            height,
        };
        let enu = tuile_core::geo::enu_frame(at);
        let (north, up) = (enu.y_axis, enu.z_axis);
        let pitch = pitch.to_radians();
        let direction = north * pitch.cos() + up * pitch.sin();
        let above = up * pitch.cos() - north * pitch.sin();
        tuile_tape::Frame {
            position: geodetic_to_ecef(at).to_array(),
            direction: direction.to_array(),
            up: above.to_array(),
            fovy: 1.0,
        }
    }

    /// Whether `window` holds the point `lon`, `lat` (degrees).
    fn holds(window: &NightWindow, lon: f64, lat: f64) -> bool {
        let [west, north, span_lon, span_lat] = window.bounds();
        let (lon, lat) = (lon.to_radians(), lat.to_radians());
        let east = (lon - west).rem_euclid(std::f64::consts::TAU);
        east <= span_lon && lat <= north && lat >= north - span_lat
    }

    const HD: (f64, f64) = (1920.0, 1080.0);

    #[test]
    fn night_tiles_cut_from_the_mosaic_put_it_back_together() {
        let mosaic = patterned_night();
        let (across, down) = night_grid();
        assert_eq!((across, down), (16, 8));
        let coarse_only = NightPlan {
            coarse: Default::default(),
            window: None,
        };
        let whole = NightLights::from_tiles(&coarse_only, |level, x, y| {
            assert_eq!(level, NIGHT_LEVEL);
            Some(mosaic.tile_png(x, y).unwrap())
        })
        .unwrap();
        assert!(whole == mosaic);
        // A coarse tile the store does not hold stays dark, and only it.
        let holed = NightLights::from_tiles(&coarse_only, |_, x, y| {
            (x, y).ne(&(3, 2)).then(|| mosaic.tile_png(x, y).unwrap())
        })
        .unwrap();
        let at = |x: u32, y: u32| (y * holed.coarse.width + x) as usize;
        assert_eq!(
            holed.coarse.luma[at(3 * NIGHT_SIDE + 5, 2 * NIGHT_SIDE + 5)],
            0
        );
        assert_eq!(
            holed.coarse.luma[at(4 * NIGHT_SIDE + 5, 2 * NIGHT_SIDE + 5)],
            mosaic.coarse.luma[at(4 * NIGHT_SIDE + 5, 2 * NIGHT_SIDE + 5)]
        );
    }

    #[test]
    fn the_grids_of_the_store_and_of_the_source_share_their_texels() {
        // The finest level the source serves, as its capabilities state it:
        // 160 by 80 tiles of 512, the whole Earth.
        assert_eq!(NIGHT_FINEST, 7);
        let (across, down) = night_grid_at(NIGHT_FINEST);
        assert_eq!(
            (across * NIGHT_SIDE, down * NIGHT_SIDE),
            (160 * 512, 80 * 512)
        );
        // Every level from the coarse to the finest: the store's texel is
        // the source's.
        for level in NIGHT_LEVEL..=NIGHT_FINEST {
            let gibs = 10 * (1 << (level - 3)) * GIBS_SIDE;
            assert_eq!(night_grid_at(level).0 * NIGHT_SIDE, gibs, "level {level}");
        }
        // A store tile cut out of the source's tiles under it holds their
        // texels, where it straddles two of them in each direction too.
        let level = 7;
        for (x, y) in [(0, 0), (8, 3), (255, 127), (100, 50)] {
            let mut cut = vec![0u8; (NIGHT_SIDE * NIGHT_SIDE) as usize];
            let under: Vec<_> = gibs_tiles_under(x, y).collect();
            assert!((1..=4).contains(&under.len()), "{under:?}");
            for (row, col) in under {
                let gibs: Vec<u8> = (0..GIBS_SIDE * GIBS_SIDE)
                    .map(|n| {
                        patterned_texel(
                            level,
                            col * GIBS_SIDE + n % GIBS_SIDE,
                            row * GIBS_SIDE + n / GIBS_SIDE,
                        )
                    })
                    .collect();
                copy_overlap(
                    &mut cut,
                    (x * NIGHT_SIDE, y * NIGHT_SIDE),
                    &gibs,
                    (col * GIBS_SIDE, row * GIBS_SIDE),
                );
            }
            assert!(cut == patterned_tile(level, x, y), "tile {x},{y}");
        }
        assert_eq!(
            gibs_url(7, 21, 102),
            "https://gibs.earthdata.nasa.gov/wmts/epsg4326/best/VIIRS_Black_Marble/default/2016-01-01/500m/7/21/102.png"
        );
    }

    #[test]
    fn a_film_reads_the_finest_level_its_cameras_resolve_within_its_budget() {
        let spec = NightSpec::default();
        // From far away, no camera resolves finer than the coarse picture:
        // no window, the film reads what it always read.
        let far = night_plan(&[eye(2.35, 48.86, 36_000_000.0)], HD, &spec);
        assert_eq!(far.window, None);
        assert_eq!(
            far.coarse,
            night_footprint(&[eye(2.35, 48.86, 36_000_000.0)])
        );
        // A few kilometres up: the source's finest level, over the ground
        // it sees, within the budget.
        let low_eye = eye(2.35, 48.86, 3_000.0);
        let low = night_plan(&[low_eye], HD, &spec);
        let window = low.window.expect("a window");
        assert_eq!(window.level, NIGHT_FINEST);
        let (w, h) = window.size();
        assert!(u64::from(w) * u64::from(h) <= spec.texels, "{window:?}");
        // It holds the ground ahead out to the horizon, 196 km north, and
        // not the ground behind the camera.
        assert!(holds(&window, 2.35, 48.86 + 0.5), "{window:?}");
        assert!(holds(&window, 2.35, 48.86 + 1.5), "{window:?}");
        assert!(!holds(&window, 2.35, 48.86 - 3.0), "{window:?}");
        // Looking at the sky, nothing: the coarse picture alone.
        let sky = night_plan(&[looking(2.35, 48.86, 3_000.0, 30.0)], HD, &spec);
        assert_eq!(sky.window, None);
        // A tighter budget: a coarser level over the same ground.
        let tight = NightSpec {
            texels: u64::from(w) * u64::from(h) - 1,
        };
        let coarser = night_plan(&[low_eye], HD, &tight).window.expect("a window");
        assert_eq!(coarser.level, NIGHT_FINEST - 1);
        // None that fits: no window, the coarse picture alone.
        let none = night_plan(&[low_eye], HD, &NightSpec { texels: 0 });
        assert_eq!(none.window, None);
        // From 300 km: finer than the coarse picture, within the budget, and
        // only over the ground where its texels span a pixel or more.
        let orbit = night_plan(&[eye(2.35, 48.86, 300_000.0)], HD, &spec)
            .window
            .expect("a window");
        assert!(orbit.level > NIGHT_LEVEL + 1, "{orbit:?}");
        assert!(orbit.fits(&spec));
        // The same cameras, the same plan: the bake and the render agree.
        assert_eq!(night_plan(&[low_eye], HD, &spec), low);
    }

    #[test]
    fn a_4k_camera_in_orbit_reads_the_finest_level_whose_near_field_fits() {
        // 3 840 by 2 160, 0.6 rad down, 25° below the horizontal: from 400
        // and from 100 km a camera resolves level 7 straight below. The
        // window is the finest level whose near field — where a texel spans
        // a pixel — fits the default budget and the texture; a finer one
        // does not.
        let spec = NightSpec::default();
        for height in [400_000.0, 100_000.0] {
            let pose = tuile_tape::Frame {
                fovy: 0.6,
                ..eye(2.35, 45.0, height)
            };
            let viewport = (3840.0, 2160.0);
            let sight = Sight::of(&pose, viewport);
            assert_eq!(sight.resolves, NIGHT_FINEST, "{height} m");
            let plan = night_plan(&[pose], viewport, &spec);
            let w = plan.window.expect("a window");
            assert!(w.fits(&spec), "{height} m: {w:?}");
            for level in w.level + 1..=NIGHT_FINEST {
                let finer = window_at(level, std::slice::from_ref(&sight));
                if let Some(f) = finer {
                    let (width, rows) = f.size();
                    eprintln!(
                        "NIGHT-PLAN {height} m: level {level} would be {width}x{rows} = {} texels",
                        u64::from(width) * u64::from(rows)
                    );
                }
                assert!(
                    finer.is_none_or(|f| !f.fits(&spec)),
                    "{height} m: {finer:?}"
                );
            }
            let (width, rows) = w.size();
            eprintln!(
                "NIGHT-PLAN {height} m: level {} {width}x{rows} = {} texels, {} tiles",
                w.level,
                u64::from(width) * u64::from(rows),
                w.across * w.down
            );
            assert!(w.level >= NIGHT_FINEST - 1, "{height} m: {w:?}");
        }
    }

    #[test]
    fn a_window_across_the_antimeridian_wraps_and_a_path_widens_it() {
        let spec = NightSpec::default();
        let w = night_plan(&[eye(179.9, -17.0, 3_000.0)], HD, &spec)
            .window
            .expect("a window");
        let columns = night_grid_at(w.level).0;
        let xs: std::collections::BTreeSet<u32> = w.tiles().map(|(x, _)| x).collect();
        assert!(xs.contains(&0) && xs.contains(&(columns - 1)), "{w:?}");
        assert!(w.across < columns / 4, "{w:?}");
        // A camera moving east: its window holds both ends.
        let path: Vec<_> = (0..=10)
            .map(|i| eye(2.0 + f64::from(i) * 0.5, 45.0, 3_000.0))
            .collect();
        let widened = night_plan(&path, HD, &spec).window.expect("a window");
        let alone = night_plan(&path[..1], HD, &spec).window.expect("a window");
        assert!(widened.across > alone.across, "{widened:?} {alone:?}");
        assert_eq!(widened.level, alone.level);
    }

    #[test]
    fn a_window_tile_the_store_lacks_is_the_coarse_picture_never_dark() {
        let low = eye(2.35, 48.86, 10_000.0);
        let plan = night_plan(&[low], HD, &NightSpec::default());
        let window = plan.window.expect("a window");
        // The coarse picture lit everywhere; the window's tiles absent but
        // one.
        let kept = window.tiles().next().expect("a tile");
        let lights = NightLights::from_tiles(&plan, |level, x, y| {
            if level == NIGHT_LEVEL {
                Some(grey_png(&[200u8; (NIGHT_SIDE * NIGHT_SIDE) as usize]).unwrap())
            } else {
                ((x, y) == kept).then(|| grey_png(&patterned_tile(level, x, y)).unwrap())
            }
        })
        .unwrap();
        let (_, fine) = lights.window.as_ref().expect("a window");
        // The tile it holds is its own texels.
        assert_eq!(
            fine.luma[..NIGHT_SIDE as usize],
            patterned_tile(window.level, kept.0, kept.1)[..NIGHT_SIDE as usize]
        );
        // Every other is the coarse picture's: lit, never dark.
        assert!(window.down > 1, "{window:?}");
        assert!(fine.luma[(NIGHT_SIDE * fine.width) as usize..]
            .iter()
            .all(|&v| v == 200));
    }

    #[test]
    fn the_night_texture_is_the_coarse_picture_alone_without_a_window() {
        let mosaic = patterned_night();
        let atlas = mosaic.atlas();
        assert_eq!((atlas.width, atlas.height), (5120, 2560));
        assert!(atlas.luma == mosaic.coarse.luma);
        assert_eq!(atlas.window, [0.0; 4]);
        assert_eq!(atlas.shares, [1.0, 1.0, 0.0, 0.0]);
        // With a window: under the coarse picture, both where they say.
        let window = NightWindow {
            level: 7,
            x0: 130,
            y0: 30,
            across: 3,
            down: 2,
        };
        let fine = Mosaic {
            width: 960,
            height: 640,
            luma: (0..960 * 640).map(|n| (n % 251) as u8).collect(),
        };
        let lit = NightLights {
            window: Some((window, fine.clone())),
            ..mosaic.clone()
        };
        let atlas = lit.atlas();
        assert_eq!((atlas.width, atlas.height), (5120, 2560 + 640));
        let shares = [1.0, 2560.0 / 3200.0, 960.0 / 5120.0, 640.0 / 3200.0];
        assert!(
            atlas
                .shares
                .iter()
                .zip(shares)
                .all(|(a, b)| (f64::from(*a) - b).abs() < 1e-7),
            "{:?}",
            atlas.shares
        );
        let row = |r: usize| &atlas.luma[r * 5120..(r + 1) * 5120];
        assert!(row(0) == &mosaic.coarse.luma[..5120]);
        assert!(row(2560)[..960] == fine.luma[..960]);
        assert!(row(3199)[..960] == fine.luma[639 * 960..]);
        let [west, north, span_lon, span_lat] = window.bounds();
        let a = std::f64::consts::PI / 128.0;
        assert_eq!(
            atlas.window,
            [west as f32, north as f32, span_lon as f32, span_lat as f32]
        );
        assert!((west - (-std::f64::consts::PI + 130.0 * a)).abs() < 1e-12);
        assert!((north - (std::f64::consts::FRAC_PI_2 - 30.0 * a)).abs() < 1e-12);
    }

    #[test]
    fn a_night_footprint_holds_what_the_horizon_holds() {
        // A summit sees its own tile; Pic du Midi's (lon 0.14, lat 42.9) is
        // column 8 (0 to 22.5° E), row 2 (45° to 22.5° N).
        let summit = night_footprint(&[eye(0.1423, 42.9364, 2877.0)]);
        assert!(summit.contains(&(8, 2)), "{summit:?}");
        assert!(summit.len() <= 4, "{summit:?}");
        // From 300 km a wider ground, still not the far side.
        let orbit = night_footprint(&[eye(0.1423, 42.9364, 300_000.0)]);
        assert!(orbit.len() > summit.len(), "{orbit:?}");
        assert!(orbit.is_superset(&summit));
        assert!(!orbit.contains(&(0, 5)), "{orbit:?}");
        // Across the antimeridian: a tile on the other side of it is near.
        let dateline = night_footprint(&[eye(179.9, 0.0, 300_000.0)]);
        assert!(
            dateline.contains(&(0, 3)) || dateline.contains(&(0, 4)),
            "{dateline:?}"
        );
    }

    #[test]
    fn the_night_layer_is_declared_with_its_licence_and_credit() {
        let layer = black_marble_layer();
        assert_eq!(layer.name, crate::source_namespace(BLACK_MARBLE));
        assert_eq!(layer.grid, tuile_tile_server::Grid::Geographic);
        assert!(layer.licence.as_deref().unwrap().contains("Public domain"));
        assert!(layer
            .attribution
            .as_deref()
            .unwrap()
            .contains("Black Marble"));
    }

    #[test]
    fn ions_default_assets_are_declared_and_no_other() {
        let names = |ion| -> Vec<String> {
            store_layers(Ground::Ion, ion)
                .into_iter()
                .map(|l| {
                    assert!(l.licence.is_some(), "{} has no licence", l.name);
                    l.name
                })
                .collect()
        };
        assert_eq!(
            names((crate::CESIUM_WORLD_TERRAIN, Some(crate::BING_AERIAL))),
            ["asset-1", "asset-2"]
        );
        assert!(names((7, Some(9))).is_empty());
        assert_eq!(names((crate::CESIUM_WORLD_TERRAIN, None)), ["asset-1"]);
        // An open imagery over ion's relief: declared with its own licence.
        assert_eq!(
            names((crate::CESIUM_WORLD_TERRAIN, Some(BLUE_MARBLE))),
            ["asset-1", "asset-1000000101"]
        );
    }

    #[test]
    fn an_ellipsoid_tile_lies_on_the_ellipsoid_and_closes_on_its_neighbours() {
        let layer = Ellipsoid::layer();
        for coord in [
            TileCoord::new(0, 0, 0),
            TileCoord::new(6, 64, 50),
            TileCoord::new(14, 16_390, 12_000),
        ] {
            assert!(layer.is_available(coord));
            let mesh = tuile_terrain::decode::decode(&Ellipsoid::tile(coord)).expect("decodes");
            assert_eq!(mesh.u.len(), (ELLIPSOID_STEPS + 1).pow(2));
            assert!(mesh.height.iter().all(|h| *h == 0.0));
            assert!(mesh.header.min_height == 0.0 && mesh.header.max_height == 0.0);
            let centre = glam::DVec3::from_array(mesh.header.center);
            assert!(on_ellipsoid(centre).abs() < 1e-3);
            assert!(mesh.edges.iter().all(|e| e.len() == ELLIPSOID_STEPS + 1));
        }
        assert!(!layer.is_available(TileCoord::new(ELLIPSOID_LEVELS + 1, 0, 0)));
        assert_eq!(Ground::parse("open-earth"), Ok(Ground::OpenEarth));
        assert!(Ground::Ion.needs_token() && !Ground::Empty.needs_token());
    }

    #[test]
    fn a_blue_marble_tile_is_asked_for_by_row_from_the_north() {
        struct Never;
        #[async_trait::async_trait]
        impl TileFetcher for Never {
            async fn fetch(&self, _: &url::Url) -> Result<Bytes, tuile_core::fetch::FetchError> {
                unreachable!()
            }
        }
        let gibs = Gibs::blue_marble(Arc::new(Never));
        assert_eq!(
            gibs.url(ImageryCoord { level: 3, x: 4, y: 2 }),
            "https://gibs.earthdata.nasa.gov/wmts/epsg3857/best/BlueMarble_NextGeneration/default/2004-08-01/GoogleMapsCompatible_Level8/3/2/4.jpeg"
        );
        assert_eq!(gibs.tiling_scheme().maximum_level, 8);
    }
}
