// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A terrain layer of its own, baked into a tile store.
//!
//! The same description as a corridor's ([`crate::bake`]); each of its
//! terrain layers becomes a layer of the store: tiles in PMTiles archives by
//! zone, an entry in the store's catalog with its licence and attribution,
//! and a `layer.json` ([`tuile_tile_server::document`]) saying which tiles it
//! holds. A reader of the store reads it as any terrain layer, and lays it
//! over a world terrain.
//!
//! **Only tiles lying wholly inside the layer's bounds.** The layer is laid
//! over another terrain, which has the ground beyond them: a tile straddling
//! the bounds would need heights nobody gave. The pyramid therefore starts at
//! the shallowest level one of whose tiles fits, or at `min_level` when that
//! is deeper, and goes down to `max_level`: a client has a coarse tile of the
//! layer to draw while the fine ones load.
//!
//! **Named by what it is made of.** The layer's name in the store is
//! `<name>-<digest>`, the digest taken over everything its tiles depend on
//! ([`identity`]): the description, the bytes of every input and of the
//! datum's grid, the options that change a height, and
//! [`TILES_VERSION`]. Another description, another survey or another bake is
//! another layer, beside the first: a client's cache, keyed by the name,
//! never holds the tiles of one under the other's.
//!
//! **Idempotent, and safe to kill.** The document is written last, once every
//! tile is published. A layer whose document is there is whole, and baking it
//! again does nothing. Without it the bake starts over: the tiles already
//! there are found identical and not written twice.
//!
//! Tiles are kept gzipped, as the catalog's entry says
//! ([`tuile_tile_server::packed`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use object_store::ObjectStore;
use tuile_terrain::{AvailabilityRange, GeoRect, HeightfieldSource, LayerJson, TileCoord};
use tuile_tile_server::{catalog, document, Grid, LayerDef, StoreConfig, TileStore};

use crate::bake::{
    check, parallel, plan_memory, sha256_file, BakeOptions, Dem, DemHeights, Description,
    LayerDescription,
};
use crate::corridor::{digest_of, is_key, Bounds, Role};

/// Part of a layer's identity: raised when the bake makes other tiles from
/// the same inputs, so that they are another layer.
pub const TILES_VERSION: u32 = 1;

/// The level of the store's zones for a baked relief: a tile of 0.044°, some
/// 5 km by 3.4 at 45°. A survey is read a valley at a time, and a zone holds
/// a few hundred megabytes of a metre's relief rather than the tens of
/// gigabytes it would at a world terrain's level.
pub const ZONE_LEVEL: u8 = 12;

/// The media type of the tiles.
const CONTENT_TYPE: &str = "application/vnd.quantized-mesh";

/// What baking a layer into a store did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The layer was whole already: nothing was read but the inputs' bytes.
    AlreadyThere,
    Baked {
        tiles: u64,
        /// The meshes' bytes, before and after compression.
        mesh_bytes: u64,
        stored_bytes: u64,
    },
}

/// A terrain layer in the store.
#[derive(Debug, Clone)]
pub struct StoredLayer {
    /// Its name in the store: `<name>-<digest>`.
    pub name: String,
    pub outcome: Outcome,
    /// Its document: which tiles it holds.
    pub layer: LayerJson,
}

/// Bakes the terrain layers `description` states into the store of `bucket`,
/// inputs read relative to `base`. The bucket must have a catalog: a bake
/// adds layers to a store, it does not found one.
///
/// The catalog is read, added to and written back, as every writer of it
/// does: two bakes adding a layer at the same instant can lose one entry.
pub async fn bake_to_store(
    description: &str,
    base: &Path,
    bucket: Arc<dyn ObjectStore>,
    options: &BakeOptions,
) -> Result<Vec<StoredLayer>, String> {
    let desc = Description::parse(description)?;
    check(&desc)?;
    let mut out = Vec::new();
    for layer in &desc.layers {
        let job = Job::new(&desc, layer, base, options)?;
        out.push(job.run(&bucket).await?);
    }
    Ok(out)
}

/// One layer's bake.
struct Job {
    layer: LayerDescription,
    bounds: Bounds,
    base: PathBuf,
    options: BakeOptions,
    pyramid: Arc<Pyramid>,
}

impl Job {
    fn new(
        desc: &Description,
        layer: &LayerDescription,
        base: &Path,
        options: &BakeOptions,
    ) -> Result<Self, String> {
        let name = &layer.name;
        if layer.role != Role::Terrain {
            return Err(format!(
                "layer {name}: a store takes the terrain layers of a description"
            ));
        }
        if !is_key(name) {
            return Err(format!(
                "a layer's name is lower-case ASCII, digits and `-`, not {name:?}"
            ));
        }
        for (what, text) in [
            ("source", &layer.source),
            ("licence", &layer.licence),
            ("attribution", &layer.attribution),
        ] {
            if text.trim().is_empty() {
                return Err(format!("layer {name}: {what} is stated"));
            }
        }
        let bounds = layer.bounds.unwrap_or(desc.bounds);
        bounds.check(&format!("layer {name}"))?;
        let pyramid =
            Pyramid::within(bounds.rect(), layer.min_level, layer.max_level).ok_or_else(|| {
                format!(
                    "layer {name}: no tile of levels {}..={} fits whole inside its bounds",
                    layer.min_level, layer.max_level
                )
            })?;
        Ok(Self {
            layer: layer.clone(),
            bounds,
            base: base.to_owned(),
            options: options.clone(),
            pyramid: Arc::new(pyramid),
        })
    }

    async fn run(self, bucket: &Arc<dyn ObjectStore>) -> Result<StoredLayer, String> {
        let job = Arc::new(self);
        let name = {
            let job = Arc::clone(&job);
            on_a_thread(move || job.name()).await?
        };
        if let Some(there) = document::read(bucket.as_ref(), &name).await.map_err(said)? {
            let layer = LayerJson::from_slice(&there).map_err(|e| format!("{name}: {e}"))?;
            return Ok(StoredLayer {
                name,
                outcome: Outcome::AlreadyThere,
                layer,
            });
        }
        job.list_in_catalog(bucket.as_ref(), &name).await?;
        let outcome = job.fill(bucket, &name).await?;
        let layer = job.document();
        document::write(bucket.as_ref(), &name, Bytes::from(layer.to_json()))
            .await
            .map_err(said)?;
        Ok(StoredLayer {
            name,
            outcome,
            layer,
        })
    }

    /// The layer's name in the store. Reads every input whole.
    fn name(&self) -> Result<String, String> {
        let identity = identity(&self.layer, &self.bounds, &self.base, &self.options)?;
        Ok(format!(
            "{}-{}",
            self.layer.name,
            digest_of(identity.as_bytes())
        ))
    }

    /// The layer's entry in the store's catalog, added when it is not there.
    async fn list_in_catalog(&self, bucket: &dyn ObjectStore, name: &str) -> Result<(), String> {
        let mut listed = catalog::read(bucket).await.map_err(said)?;
        if listed.layers.iter().any(|l| l.name == name) {
            return Ok(());
        }
        listed.layers.push(LayerDef {
            name: name.to_owned(),
            grid: Grid::Geographic,
            tile_type: "other".into(),
            tile_compression: "gzip".into(),
            zone_level: ZONE_LEVEL,
            expiry_days: None,
            content_type: CONTENT_TYPE.into(),
            index: false,
            licence: Some(self.layer.licence.clone()),
            attribution: Some(self.layer.attribution.clone()),
            derived_from: None,
        });
        catalog::write(bucket, &listed).await.map_err(said)
    }

    /// Makes every tile and publishes it. The tiles are made on threads and
    /// handed over one at a time: what waits is bounded, whatever the store's
    /// pace.
    async fn fill(
        self: &Arc<Self>,
        bucket: &Arc<dyn ObjectStore>,
        name: &str,
    ) -> Result<Outcome, String> {
        let store = TileStore::open(Arc::clone(bucket), StoreConfig::default())
            .await
            .map_err(said)?;
        let packing = store.layer(name).map_err(said)?.clone();
        let (made, mut tiles) = tokio::sync::mpsc::channel(self.options.jobs.max(1) * 2);
        let mesh_bytes = Arc::new(AtomicU64::new(0));
        let making = {
            let (job, mesh_bytes) = (Arc::clone(self), Arc::clone(&mesh_bytes));
            tokio::task::spawn_blocking(move || {
                job.make(&|at, mesh| {
                    mesh_bytes.fetch_add(mesh.len() as u64, Ordering::Relaxed);
                    let packed = tuile_tile_server::packed::pack(&packing, Bytes::from(mesh))
                        .map_err(said)?;
                    made.blocking_send((at, packed))
                        .map_err(|_| "the store stopped taking tiles".to_owned())
                })
            })
        };
        let (mut count, mut stored_bytes) = (0u64, 0u64);
        let mut refused = Ok(());
        while let Some((at, packed)) = tiles.recv().await {
            count += 1;
            stored_bytes += packed.len() as u64;
            refused = put(&store, name, at, packed).await;
            if refused.is_err() {
                break;
            }
        }
        // The makers stop at their next tile when the store refused one.
        drop(tiles);
        let made = making.await.map_err(said)?;
        refused?;
        made?;
        store.flush_all().await.map_err(said)?;
        Ok(Outcome::Baked {
            tiles: count,
            mesh_bytes: mesh_bytes.load(Ordering::Relaxed),
            stored_bytes,
        })
    }

    /// Every tile of the pyramid, made and handed to `take`.
    fn make(
        &self,
        take: &(dyn Fn(TileCoord, Vec<u8>) -> Result<(), String> + Sync),
    ) -> Result<(), String> {
        let inputs = self.layer.inputs.len() + usize::from(self.layer.grid.is_some());
        let plan = plan_memory(&self.options, inputs, 0)?;
        let dem = Dem::open(&self.layer, &self.base, plan.cache_per_input_bytes)?;
        let heights = Arc::new(DemHeights::new(
            &dem,
            self.bounds.rect(),
            self.options.max_supersample,
        ));
        let source = HeightfieldSource::new(Arc::clone(&heights), self.layer.max_level);
        let count = usize::try_from(self.pyramid.count()).map_err(said)?;
        parallel(count, self.options.jobs, &|i| {
            let at = self
                .pyramid
                .tile(i as u64)
                .ok_or_else(|| format!("tile {i} is not of the pyramid"))?;
            let mesh = source
                .tile(at)
                .map_err(|e| format!("terrain {}/{}/{}: {e}", at.level, at.x, at.y))?;
            if let Some(why) = heights.take_failure() {
                return Err(format!(
                    "terrain layer {}: tile {}/{}/{} cannot be baked whole: {why}",
                    self.layer.name, at.level, at.x, at.y
                ));
            }
            take(at, mesh)
        })
    }

    /// The layer's `layer.json`.
    fn document(&self) -> LayerJson {
        LayerJson {
            minzoom: self.pyramid.first_level(),
            available: self.pyramid.available(),
            attribution: Some(self.layer.attribution.clone()),
            ..LayerJson::for_footprint(
                self.bounds.rect(),
                self.layer.max_level,
                &["octvertexnormals"],
            )
        }
    }
}

/// Everything a layer's tiles depend on, as text: the same text is the same
/// tiles. The inputs count by their bytes and their order, not their names.
pub fn identity(
    layer: &LayerDescription,
    bounds: &Bounds,
    base: &Path,
    options: &BakeOptions,
) -> Result<String, String> {
    let sha = |p: &PathBuf| sha256_file(&base.join(p)).map(|(sha, _)| sha);
    let inputs: Vec<String> = layer.inputs.iter().map(sha).collect::<Result<_, _>>()?;
    let grid = layer.grid.as_ref().map(sha).transpose()?;
    Ok(serde_json::json!({
        "tiles_version": TILES_VERSION,
        "name": layer.name,
        "source": layer.source,
        "licence": layer.licence,
        "attribution": layer.attribution,
        "min_level": layer.min_level,
        "max_level": layer.max_level,
        "bounds": bounds,
        "vertical": layer.vertical,
        "inputs": inputs,
        "grid": grid,
        "max_supersample": options.max_supersample,
        "vertices_per_side": tuile_terrain::heightfield::DEFAULT_VERTICES_PER_SIDE,
    })
    .to_string())
}

/// The tiles baked: at each level, those lying wholly inside the bounds.
struct Pyramid {
    /// The levels that have one, shallowest first.
    levels: Vec<(u32, AvailabilityRange)>,
}

impl Pyramid {
    /// `None` when no tile of `min..=max` fits inside `rect`.
    fn within(rect: GeoRect, min: u32, max: u32) -> Option<Self> {
        let levels: Vec<_> = (min..=max)
            .filter_map(|level| Some((level, AvailabilityRange::within(rect, level)?)))
            .collect();
        (!levels.is_empty()).then_some(Self { levels })
    }

    fn first_level(&self) -> u32 {
        self.levels.first().map_or(0, |(level, _)| *level)
    }

    fn count(&self) -> u64 {
        self.levels.iter().map(|(_, r)| r.count()).sum()
    }

    /// Tile `i` of the pyramid, the shallowest level first.
    fn tile(&self, mut i: u64) -> Option<TileCoord> {
        for (level, r) in &self.levels {
            if i < r.count() {
                let across = r.end_x - r.start_x + 1;
                return Some(TileCoord::new(
                    *level,
                    r.start_x + i % across,
                    r.start_y + i / across,
                ));
            }
            i -= r.count();
        }
        None
    }

    /// `available[level]`, as a `layer.json` lists it.
    fn available(&self) -> Vec<Vec<AvailabilityRange>> {
        let last = self.levels.last().map_or(0, |(level, _)| *level);
        (0..=last)
            .map(|level| {
                self.levels
                    .iter()
                    .filter(|(l, _)| *l == level)
                    .map(|(_, r)| *r)
                    .collect()
            })
            .collect()
    }
}

async fn put(store: &TileStore, name: &str, at: TileCoord, packed: Bytes) -> Result<(), String> {
    let level = u8::try_from(at.level).map_err(said)?;
    let x = u32::try_from(at.x).map_err(said)?;
    let y = u32::try_from(at.y).map_err(said)?;
    store
        .put(name, level, x, y, packed)
        .await
        .map_err(|e| format!("{name}: tile {level}/{x}/{y}: {e}"))
}

async fn on_a_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(said)?
}

fn said(e: impl std::fmt::Display) -> String {
    e.to_string()
}
