// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Georeferenced rasters baked into tiles.
//!
//! - [`bake`]: a DEM and an imagery source, read as
//!   [`tuile_raster::raster::Raster`]s, baked into quantized-mesh terrain and
//!   JPEG imagery archives under a memory bound;
//! - [`corridor`]: what the bake writes: the corridor's `corridor.toml`, its
//!   layers and the PMTiles archives;
//! - `store_layer` (feature `store`): a terrain layer of its own baked into a
//!   tile store, for the store's readers.
//!
//! Native only: nothing here is built for `wasm32-unknown-unknown`.

pub mod bake;
pub mod corridor;
#[cfg(feature = "store")]
pub mod store_layer;
