// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Two made-up reliefs at a metre a sample, some 1.5 km a side: an alpine
//! ridge and a town. What a fine survey holds that a world terrain does not:
//! a sharp crest with rough flanks, and walls.

#![allow(dead_code)]

use tuile_terrain::{GeoRect, Grid};

pub const WEST: f64 = 6.900;
pub const SOUTH: f64 = 45.900;
pub const EAST: f64 = 6.920;
pub const NORTH: f64 = 45.914;

pub fn footprint() -> GeoRect {
    GeoRect::from_degrees(WEST, SOUTH, EAST, NORTH)
}

/// A value in 0..1 for a lattice point: the same on every target.
fn hash(x: i64, y: i64, seed: u64) -> f64 {
    let mut h = (x as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((h ^ (h >> 31)) >> 12) as f64 / (1u64 << 52) as f64
}

/// Smooth noise in 0..1 with a feature every `size` metres.
fn noise(x: f64, y: f64, size: f64, seed: u64) -> f64 {
    let (x, y) = (x / size, y / size);
    let (i, j) = (x.floor(), y.floor());
    let ease = |t: f64| t * t * (3.0 - 2.0 * t);
    let (u, v) = (ease(x - i), ease(y - j));
    let at = |di: i64, dj: i64| hash(i as i64 + di, j as i64 + dj, seed);
    let south = at(0, 0) * (1.0 - u) + at(1, 0) * u;
    let north = at(0, 1) * (1.0 - u) + at(1, 1) * u;
    south * (1.0 - v) + north * v
}

/// A crest running north, its flanks at 40 to 45 degrees, broken by gullies
/// and rock down to a few metres across.
pub fn alpine(x: f64, y: f64) -> f64 {
    let crest = 780.0 + 120.0 * libm::sin(y / 210.0);
    let mut h = 2300.0 + 900.0 * (1.0 - (x - crest).abs() / 1000.0);
    let (mut size, mut tall) = (240.0, 80.0);
    for octave in 0..7 {
        let fold = 1.0 - (2.0 * noise(x, y, size, octave) - 1.0).abs();
        h += tall * fold * fold;
        size /= 2.0;
        tall /= 2.0;
    }
    h
}

/// Buildings of 5 to 18 m, a dozen metres across, on ground sloping by 2 %.
pub fn town(x: f64, y: f64) -> f64 {
    const PLOT: f64 = 28.0;
    let ground = 150.0 + 0.02 * x;
    let (i, j) = ((x / PLOT).floor(), (y / PLOT).floor());
    let (px, py) = (x - i * PLOT, y - j * PLOT);
    let of = |seed| hash(i as i64, j as i64, seed);
    let (w, d) = (8.0 + 14.0 * of(1), 8.0 + 14.0 * of(2));
    if of(3) < 0.7 && px < w && py < d {
        ground + 5.0 + 13.0 * of(4)
    } else {
        ground
    }
}

/// `f` (metres east and north of the south-west corner) at a metre a sample.
pub fn surveyed(f: fn(f64, f64) -> f64) -> Grid {
    const METRES_PER_DEGREE: f64 = 111_320.0;
    let across = (EAST - WEST) * METRES_PER_DEGREE * libm::cos(SOUTH.to_radians());
    let up = (NORTH - SOUTH) * METRES_PER_DEGREE;
    let (columns, rows) = (across as usize, up as usize);
    let heights = (0..rows)
        .flat_map(|r| (0..columns).map(move |c| (c, r)))
        .map(|(c, r)| {
            let x = c as f64 / (columns - 1) as f64 * across;
            let y = up - r as f64 / (rows - 1) as f64 * up;
            f(x, y) as f32
        })
        .collect();
    Grid::new(columns, rows, heights, footprint()).expect("a grid")
}
