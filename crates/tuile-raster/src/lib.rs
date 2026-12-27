// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Georeferenced rasters, read from files.
//!
//! - [`geotiff`]: a GeoTIFF read as a [`raster::Raster`], bounded in memory;
//! - [`raster`]: the pixels a georeferenced file holds and where they lie;
//! - [`crs`]: the coordinate systems that place them (geographic, UTM,
//!   Lambert-93);
//! - [`offsets`]: a raster of a vertical datum's height above the
//!   ellipsoid, read as the grid `tuile_geoid` converts heights through.
//!
//! Native only: nothing here is built for `wasm32-unknown-unknown`.

pub mod crs;
pub mod geotiff;
pub mod offsets;
pub mod raster;
/// The hand-written GeoTIFF writer the tests build their inputs with.
#[cfg(feature = "test-support")]
pub mod tiff_writer;
