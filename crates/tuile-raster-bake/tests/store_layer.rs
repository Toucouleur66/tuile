// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A terrain layer baked into a store, read back as the engine reads one.
//! The rasters are the tests' own: a plane, so every height is known.
//!
//! Not covered: a store on a real object store's network, a survey of
//! millions of tiles, two bakes adding to one catalog at the same instant.

use std::path::Path;
use std::sync::Arc;

use object_store::memory::InMemory;
use object_store::ObjectStore;
use tuile_core::fetch::Fetched;
use tuile_raster::tiff_writer::{write, Compression, Geo, Layout, Pixels, Predictor};
use tuile_raster_bake::bake::BakeOptions;
use tuile_raster_bake::store_layer::{bake_to_store, Outcome, StoredLayer};
use tuile_terrain::{
    decode, AvailabilityRange, CachedTerrain, GeoRect, GeographicTilingScheme, LayerJson,
    TerrainSource, TerrainSourceError, TileCoord,
};
use tuile_tile_server::{catalog, document, Catalog, StoreConfig, StoreContent, TileStore};

/// The survey: 0.06° a side, and a margin around the bounds stated.
const WEST: f64 = 6.80;
const SOUTH: f64 = 45.80;
const SIDE: f64 = 0.06;
const MARGIN: f64 = 0.002;

fn plane(lon: f64, lat: f64) -> f64 {
    1500.0 + 4000.0 * (lon - WEST) + 2500.0 * (lat - SOUTH)
}

fn write_dem(path: &Path, lift: f64) {
    let n = 320u32;
    let step = (SIDE + 2.0 * MARGIN) / f64::from(n);
    let (west, north) = (WEST - MARGIN, SOUTH + SIDE + MARGIN);
    let values: Vec<f32> = (0..n * n)
        .map(|k| {
            let (c, r) = (f64::from(k % n) + 0.5, f64::from(k / n) + 0.5);
            (plane(west + c * step, north - r * step) + lift) as f32
        })
        .collect();
    write(
        path,
        n,
        n,
        Pixels::F32(&values),
        Compression::Deflate,
        Predictor::Float,
        Layout::Strips { rows: 32 },
        &Geo::geographic(4326, (west, north), (step, step)),
    );
}

fn description(max_level: u32) -> String {
    format!(
        r#"
name = "synthetic"
[bounds]
west = {WEST}
south = {SOUTH}
east = {}
north = {}
[[layer]]
name = "survey"
role = "terrain"
source = "a synthetic plane"
licence = "Test-1.0"
attribution = "(c) the test"
min_level = 0
max_level = {max_level}
inputs = ["dem.tif"]
vertical = "ellipsoidal"
"#,
        WEST + SIDE,
        SOUTH + SIDE
    )
}

fn bounds() -> GeoRect {
    GeoRect::from_degrees(WEST, SOUTH, WEST + SIDE, SOUTH + SIDE)
}

async fn bucket() -> Arc<dyn ObjectStore> {
    let bucket: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    catalog::write(bucket.as_ref(), &Catalog::default())
        .await
        .expect("a catalog");
    bucket
}

async fn bake(
    text: &str,
    base: &Path,
    bucket: &Arc<dyn ObjectStore>,
) -> Result<StoredLayer, String> {
    let options = BakeOptions {
        jobs: 2,
        memory_bytes: 256 << 20,
        ..BakeOptions::default()
    };
    let mut made = bake_to_store(text, base, Arc::clone(bucket), &options).await?;
    Ok(made.remove(0))
}

/// A terrain nothing should be asked of: what the store holds is the layer.
struct Nobody;

#[async_trait::async_trait]
impl TerrainSource for Nobody {
    async fn fetch_tile(&self, at: TileCoord) -> Result<Fetched<Vec<u8>>, TerrainSourceError> {
        Err(TerrainSourceError::no_such_tile(format!("{at:?}")))
    }
}

/// The layer as the engine reads it: through the store's cache.
async fn reader(bucket: &Arc<dyn ObjectStore>, name: &str) -> CachedTerrain<Nobody> {
    let store = TileStore::open(Arc::clone(bucket), StoreConfig::default())
        .await
        .expect("opens");
    CachedTerrain::new(
        Nobody,
        Arc::new(StoreContent::read_only(Arc::new(store))),
        name,
    )
}

#[tokio::test]
async fn a_baked_layer_is_read_from_the_store_and_holds_the_survey_s_heights() {
    let work = tempfile::tempdir().expect("dir");
    write_dem(&work.path().join("dem.tif"), 0.0);
    let bucket = bucket().await;
    let made = bake(&description(14), work.path(), &bucket)
        .await
        .expect("bakes");

    // The document says exactly the tiles lying whole inside the bounds,
    // from the first level that has one.
    let kept = document::read(bucket.as_ref(), &made.name)
        .await
        .expect("read")
        .expect("a document");
    let layer = LayerJson::from_slice(&kept).expect("a layer.json");
    assert_eq!(layer, made.layer);
    let first = (0..=14)
        .find(|l| AvailabilityRange::within(bounds(), *l).is_some())
        .expect("a level");
    assert!((11..14).contains(&first), "level {first}");
    assert_eq!((layer.minzoom, layer.maxzoom), (first, 14));
    let mut listed = 0;
    for level in 0..=14u32 {
        let within: Vec<_> = AvailabilityRange::within(bounds(), level)
            .into_iter()
            .collect();
        assert_eq!(layer.available[level as usize], within, "level {level}");
        listed += within.iter().map(AvailabilityRange::count).sum::<u64>();
    }
    let Outcome::Baked {
        tiles,
        mesh_bytes,
        stored_bytes,
    } = made.outcome
    else {
        unreachable!("the first bake of a layer makes it")
    };
    assert_eq!(tiles, listed);
    assert!(stored_bytes < mesh_bytes, "{stored_bytes} of {mesh_bytes}");

    // Every tile of it reads back as a mesh on the plane; its neighbours
    // beyond the bounds are not there.
    let terrain = reader(&bucket, &made.name).await;
    let scheme = GeographicTilingScheme::default();
    for level in first..=14 {
        let r = layer.available[level as usize][0];
        for x in r.start_x..=r.end_x {
            for y in r.start_y..=r.end_y {
                let at = TileCoord::new(level, x, y);
                let mesh = decode(&terrain.fetch_tile(at).await.expect("held").value)
                    .expect("a plain quantized mesh");
                let rect = scheme.tile_rect(at);
                let (lo, hi) = (
                    f64::from(mesh.header.min_height),
                    f64::from(mesh.header.max_height),
                );
                for k in 0..mesh.vertex_count() {
                    let lon = (rect.west + mesh.u[k] * rect.width()).to_degrees();
                    let lat = (rect.south + mesh.v[k] * rect.height()).to_degrees();
                    let h = lo + mesh.height[k] * (hi - lo);
                    assert!(
                        (h - plane(lon, lat)).abs() < 0.1,
                        "{at:?}: {h} for {}",
                        plane(lon, lat)
                    );
                }
            }
        }
        let beyond = TileCoord::new(level, r.end_x + 1, r.start_y);
        assert!(terrain
            .fetch_tile(beyond)
            .await
            .expect_err("beyond the bounds")
            .is_absence());
    }

    // The catalog says whose it is.
    let listed = catalog::read(bucket.as_ref()).await.expect("catalog");
    let entry = &listed.layers[0];
    assert_eq!(entry.name, made.name);
    assert_eq!(entry.licence.as_deref(), Some("Test-1.0"));
    assert_eq!(entry.attribution.as_deref(), Some("(c) the test"));
    assert_eq!(layer.attribution.as_deref(), Some("(c) the test"));
}

#[tokio::test]
async fn baking_again_does_nothing_and_another_survey_is_another_layer() {
    let work = tempfile::tempdir().expect("dir");
    let dem = work.path().join("dem.tif");
    write_dem(&dem, 0.0);
    let bucket = bucket().await;
    let text = description(13);
    let first = bake(&text, work.path(), &bucket).await.expect("bakes");
    let again = bake(&text, work.path(), &bucket).await.expect("bakes");
    assert_eq!(again.outcome, Outcome::AlreadyThere);
    assert_eq!((&again.name, &again.layer), (&first.name, &first.layer));

    // The same file name, other heights.
    write_dem(&dem, 25.0);
    let other = bake(&text, work.path(), &bucket).await.expect("bakes");
    assert_ne!(other.name, first.name);
    assert!(matches!(other.outcome, Outcome::Baked { .. }));
    let deeper = bake(&description(14), work.path(), &bucket)
        .await
        .expect("bakes");
    assert_ne!(deeper.name, other.name);
    let listed = catalog::read(bucket.as_ref()).await.expect("catalog");
    assert_eq!(listed.layers.len(), 3, "each beside the others");
}

/// A bake that did not reach its end left no document: the next one bakes.
#[tokio::test]
async fn a_layer_without_its_document_is_baked_again() {
    use object_store::ObjectStoreExt;
    let work = tempfile::tempdir().expect("dir");
    write_dem(&work.path().join("dem.tif"), 0.0);
    let bucket = bucket().await;
    let first = bake(&description(13), work.path(), &bucket)
        .await
        .expect("bakes");
    let key = object_store::path::Path::from(document::document_key(&first.name));
    bucket.delete(&key).await.expect("deleted");
    let again = bake(&description(13), work.path(), &bucket)
        .await
        .expect("bakes");
    assert_eq!(again.outcome, first.outcome);
    let listed = catalog::read(bucket.as_ref()).await.expect("catalog");
    assert_eq!(listed.layers.len(), 1, "listed once");
}

/// Inputs short of the bounds: refused by name, and no document says the
/// layer is there.
#[tokio::test]
async fn inputs_that_do_not_cover_the_bounds_refuse_the_bake() {
    let work = tempfile::tempdir().expect("dir");
    write_dem(&work.path().join("dem.tif"), 0.0);
    let bucket = bucket().await;
    let wider = description(13).replace(&format!("west = {WEST}"), "west = 6.70");
    let refused = bake(&wider, work.path(), &bucket).await.expect_err("short");
    assert!(refused.contains("no DEM input covers"), "{refused}");
    let listed = catalog::read(bucket.as_ref()).await.expect("catalog");
    for l in &listed.layers {
        let kept = document::read(bucket.as_ref(), &l.name)
            .await
            .expect("read");
        assert!(kept.is_none(), "{} is said to be whole", l.name);
    }
}
