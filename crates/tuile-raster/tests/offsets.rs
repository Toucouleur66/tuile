// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A grid of vertical offsets, written by the test as a small GeoTIFF and
//! read through the reader into `tuile_geoid`'s conversion: at its samples,
//! between them, and where it has no value. And the datum a file states,
//! reported in `tuile_geoid`'s vocabulary.
//!
//! No real grid is read: these are synthetic, a few samples a side.

use std::path::Path;
use std::sync::Arc;

use tuile_geoid::{DatumError, GlobalGeoid, ToEllipsoidal, VerticalDatum};
use tuile_raster::geotiff::GeoTiff;
use tuile_raster::offsets::RasterOffsets;
use tuile_raster::raster::Raster;
use tuile_raster::tiff_writer::{write, Compression, Geo, Layout, Pixels, Predictor};

const BIG: u64 = 1 << 30;
/// The grid: 9 × 7 samples half a degree apart, pixel (0, 0)'s corner at
/// 2° E, 47° N, so sample `(c, r)` is centred at
/// `2.25 + 0.5·c` E, `46.75 − 0.5·r` N.
const COLUMNS: u32 = 9;
const ROWS: u32 = 7;
const NO_DATA: f32 = -9999.0;

fn centre(c: u32, r: u32) -> (f64, f64) {
    (2.25 + 0.5 * f64::from(c), 46.75 - 0.5 * f64::from(r))
}

/// The offsets: a plane plus a saddle, so bilinear is exact on the plane
/// and the saddle shows where it is not.
fn offset_at(c: u32, r: u32) -> f32 {
    let (lon, lat) = centre(c, r);
    (40.0 + 0.5 * lon + 0.25 * lat + 0.125 * f64::from(c) * f64::from(r)) as f32
}

fn write_grid(path: &Path, holes: &[((u32, u32), f32)]) {
    let values: Vec<f32> = (0..ROWS)
        .flat_map(|r| {
            (0..COLUMNS).map(move |c| {
                holes
                    .iter()
                    .find(|(at, _)| *at == (c, r))
                    .map_or_else(|| offset_at(c, r), |(_, v)| *v)
            })
        })
        .collect();
    let mut geo = Geo::geographic(4326, (2.0, 47.0), (0.5, 0.5));
    geo.nodata = Some(NO_DATA.to_string());
    write(
        path,
        COLUMNS,
        ROWS,
        Pixels::F32(&values),
        Compression::Deflate,
        Predictor::Float,
        Layout::Strips { rows: 3 },
        &geo,
    );
}

fn conversion(path: &Path) -> ToEllipsoidal<RasterOffsets> {
    let tiff: Arc<dyn Raster> = Arc::new(GeoTiff::open(path, BIG).expect("opens"));
    VerticalDatum::GridDefined { epsg: 5720 }
        .to_ellipsoidal(Some(RasterOffsets::new(tiff).expect("one channel")))
        .expect("a grid-defined datum with its grid")
}

/// On a sample, the sample's value, to the bit; the stated height plus it.
#[test]
fn at_a_sample_the_offset_is_the_sample() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("grid.tif");
    write_grid(&path, &[]);
    let to = conversion(&path);
    for (c, r) in [(0, 0), (8, 6), (3, 2), (5, 4), (8, 0), (0, 6)] {
        let (lon, lat) = centre(c, r);
        let want = f64::from(offset_at(c, r));
        assert_eq!(to.offset(lon, lat), Ok(want), "sample {c}, {r}");
        assert_eq!(to.ellipsoidal(lon, lat, 1234.5), Ok(1234.5 + want));
    }
}

/// Between samples, bilinear: on the plane the value is the plane's, and a
/// cell's centre is the mean of its four corners, saddle included. The
/// bound is the `f32` the samples are kept in: 45 m in an `f32` is within
/// 4 µm, rounded once stored and once read out, so 1e-5 m.
#[test]
fn between_samples_the_offset_is_bilinear() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("grid.tif");
    write_grid(&path, &[]);
    let to = conversion(&path);
    for (c, r) in [(0, 0), (3, 2), (7, 5), (2, 4)] {
        let corners = [(c, r), (c + 1, r), (c, r + 1), (c + 1, r + 1)];
        let mean = corners
            .iter()
            .map(|&(c, r)| f64::from(offset_at(c, r)))
            .sum::<f64>()
            / 4.0;
        let (lon, lat) = centre(c, r);
        let got = to.offset(lon + 0.25, lat - 0.25).expect("inside");
        assert!((got - mean).abs() < 1e-5, "cell {c}, {r}: {got} for {mean}");
    }
    // Along the first row (r = 0) the saddle vanishes: the plane, anywhere
    // between the first and last centres.
    for k in 0..=16 {
        let lon = 2.25 + 0.25 * f64::from(k);
        let lat = 46.75;
        let plane = 40.0 + 0.5 * lon + 0.25 * lat;
        let got = to.offset(lon, lat).expect("inside");
        assert!((got - plane).abs() < 1e-5, "lon {lon}: {got} for {plane}");
    }
}

/// Beside a no-data sample or a value that is not a number, and outside
/// the grid, there is no offset: the conversion refuses, naming the place,
/// and never gives the stated height back as if the offset were zero.
#[test]
fn where_the_grid_has_no_value_the_height_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("grid.tif");
    write_grid(&path, &[((4, 3), NO_DATA), ((1, 1), f32::NAN)]);
    let to = conversion(&path);
    for (c, r) in [(4, 3), (1, 1)] {
        let (lon, lat) = centre(c, r);
        for (dlon, dlat) in [
            (0.0, 0.0),
            (0.25, 0.25),
            (-0.25, 0.25),
            (0.25, -0.25),
            (-0.25, -0.25),
        ] {
            let (lon, lat) = (lon + dlon, lat + dlat);
            assert_eq!(
                to.ellipsoidal(lon, lat, 100.0),
                Err(DatumError::NoOffset { lon, lat }),
                "beside sample {c}, {r}"
            );
        }
    }
    for (lon, lat) in [(1.99, 45.0), (6.51, 45.0), (4.0, 47.01), (4.0, 43.49)] {
        assert_eq!(
            to.ellipsoidal(lon, lat, 100.0),
            Err(DatumError::NoOffset { lon, lat }),
            "outside, {lon}, {lat}"
        );
    }
    // Two cells away from both holes, the grid answers.
    let (lon, lat) = centre(7, 5);
    assert_eq!(to.offset(lon, lat), Ok(f64::from(offset_at(7, 5))));
}

/// A grid of more than one channel is not a grid of offsets.
#[test]
fn a_grid_of_several_channels_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("rgb.tif");
    let bytes = vec![7u8; (COLUMNS * ROWS * 3) as usize];
    write(
        &path,
        COLUMNS,
        ROWS,
        Pixels::Rgb8(&bytes),
        Compression::None,
        Predictor::None,
        Layout::Strips { rows: 3 },
        &Geo::geographic(4326, (2.0, 47.0), (0.5, 0.5)),
    );
    let tiff: Arc<dyn Raster> = Arc::new(GeoTiff::open(&path, BIG).expect("opens"));
    let e = RasterOffsets::new(tiff).expect_err("three channels");
    assert!(e.contains("one channel"), "{e}");
}

/// The datum a file states, in the one vocabulary: the table's codes read
/// as what they are, none as none, any other code refused naming it.
#[test]
fn a_file_reports_its_datum_in_the_one_vocabulary() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("dem.tif");
    let values = vec![100.0f32; 4];
    let datum_of = |vertical: Option<u32>| {
        let mut geo = Geo::geographic(4326, (2.0, 47.0), (0.5, 0.5));
        geo.vertical = vertical;
        write(
            &path,
            2,
            2,
            Pixels::F32(&values),
            Compression::None,
            Predictor::None,
            Layout::Strips { rows: 2 },
            &geo,
        );
        GeoTiff::open(&path, BIG).expect("opens").vertical_datum()
    };
    assert_eq!(datum_of(None), Ok(None));
    assert_eq!(datum_of(Some(4979)), Ok(Some(VerticalDatum::Ellipsoidal)));
    assert_eq!(
        datum_of(Some(5773)),
        Ok(Some(VerticalDatum::Geoid(GlobalGeoid::Egm96)))
    );
    assert_eq!(
        datum_of(Some(3855)),
        Ok(Some(VerticalDatum::Geoid(GlobalGeoid::Egm2008)))
    );
    assert_eq!(
        datum_of(Some(5720)),
        Ok(Some(VerticalDatum::GridDefined { epsg: 5720 }))
    );
    assert_eq!(
        datum_of(Some(5703)),
        Err(DatumError::UnknownEpsg { code: 5703 })
    );
}
