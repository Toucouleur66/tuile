// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A raster of a vertical datum's height above the ellipsoid, read as the
//! grid [`tuile_geoid::ToEllipsoidal`] converts heights through.
//!
//! The grid is whatever raster the reader reads (a GeoTIFF of `f32`
//! offsets, metres, one channel), read where it lies through its own
//! bounded cache: a global grid at one arc-minute is close to a gigabyte,
//! and is never loaded whole. Between samples it is read bilinearly, pixel
//! centres as the sample points ([`sample`]); a place outside it, beside a
//! no-data sample, or on a value that is not a number has no offset, and
//! the conversion refuses it.

use std::sync::Arc;

use tuile_geoid::{DatumError, HeightOffsets};

use crate::raster::{sample, Raster};

/// A one-channel raster of offsets, metres: the datum's surface above the
/// WGS84 ellipsoid.
pub struct RasterOffsets {
    raster: Arc<dyn Raster>,
}

impl RasterOffsets {
    /// `raster` as a grid of offsets; refused unless it has one channel.
    pub fn new(raster: Arc<dyn Raster>) -> Result<Self, String> {
        match raster.channels() {
            1 => Ok(Self { raster }),
            n => Err(format!(
                "a grid of vertical offsets has one channel, this one has {n}"
            )),
        }
    }
}

impl std::fmt::Debug for RasterOffsets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RasterOffsets")
            .field("width", &self.raster.width())
            .field("height", &self.raster.height())
            .finish()
    }
}

impl HeightOffsets for RasterOffsets {
    fn height_offset(&self, lon_deg: f64, lat_deg: f64) -> Result<Option<f64>, DatumError> {
        let mut value = [0.0f32];
        let covered =
            sample(self.raster.as_ref(), lon_deg, lat_deg, &mut value).map_err(DatumError::Read)?;
        Ok(covered
            .then_some(value[0])
            .filter(|v| v.is_finite())
            .map(f64::from))
    }
}
