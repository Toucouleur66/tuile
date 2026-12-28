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
//! ```toml
//! [[layer]]
//! name = "survey"
//! role = "terrain"
//! # source, licence, attribution, min_level, max_level, inputs, vertical, grid
//! vertices_per_side = 39      # see VERTICES_PER_SIDE; or by level:
//! # tile_steps = { steps = 152, sample_spacing_m = 0.5 }   (TileSteps)
//! normals_over_m = 12.0       # see NORMALS_OVER_M
//!
//! [layer.surface]             # roofs and rock over the bare ground, high up
//! inputs = ["surface.tif"]    # in the layer's own datum
//! from_m = 2350.0
//! to_m = 2500.0
//!
//! [layer.fill]                # a coarser model in the holes and at the rim
//! inputs = ["coarse.tif"]
//! vertical = "egm2008"
//! grid = "undulations.tif"
//! blend_m = 200.0
//! ```
//!
//! **A hole is never guessed.** Where no input has data, a tile whose
//! vertices or slopes would need it is not made, and the document does not
//! list it: a client cuts it from the coarser tile above, as for any tile a
//! terrain does not have. `fill` is how a description says what stands there
//! instead: a coarser model of the same ground, which also takes over
//! smoothly at the bounds, so that the layer meets the terrain around it
//! without a step the size of the two models' disagreement
//! ([`tuile_terrain::Inset`]).
//!
//! **A tile's header spans the ground beneath it.** A summit between two
//! vertices of a coarse tile is in its header, not in its mesh: a client
//! bounds the finer tiles by it before they are there, and one that rose out
//! of those bounds would be culled while on screen.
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
use tuile_terrain::{
    HeightfieldSource, Heights, Inset, LayerJson, Outside, TileCoord, TileSteps,
    DEFAULT_INSET_BLEND_M,
};
use tuile_tile_server::{catalog, document, Grid, LayerDef, StoreConfig, TileStore};

use crate::bake::{
    check, plan_memory, sha256_file, BakeOptions, Dem, DemHeights, DemInputs, Description,
    FillDescription, LayerDescription, SurfaceDescription, Uncovered,
};
use crate::corridor::{digest_of, is_key, Bounds, Role};

mod pyramid;

pub use pyramid::Departure;
use pyramid::{Departures, Missing, Pyramid};

/// Part of a layer's identity: raised when the bake makes other tiles from
/// the same inputs, so that they are another layer.
pub const TILES_VERSION: u32 = 1;

/// Vertices along a tile's side unless the description says otherwise.
///
/// A tile weighs as the square of it in the graphics budget: at 77, the
/// vertices of the made-up terrains, a view of fine relief costs 3.8 times
/// what it does at 39. A level at 39 is, sample for sample, the level above
/// at 77: the detail is the same one level further down, and the choice is
/// how much of it a client holds at a given screen-space error. Measured on a
/// made-up ridge, 95 % of the ground lies within twice the error the level
/// states at 39, and within that error at 77.
pub const VERTICES_PER_SIDE: usize = 39;

/// The ground distance the lighting's slopes are taken over, metres, unless
/// the description says otherwise: the same light at every level whose
/// vertices are closer than that, so that rock and snow do not flicker as a
/// view goes from one level to the next.
pub const NORMALS_OVER_M: f64 = 12.0;

/// Places a side at which a tile is compared with the deepest level, for the
/// report ([`Departure`]): a few in a hundred of its vertices.
const COMPARED_PER_SIDE: usize = 16;

/// The level of the store's zones for a baked relief: a tile of 0.044°, some
/// 5 km by 3.4 at 45°. A survey is read a valley at a time, and a zone holds
/// a few hundred megabytes of a metre's relief rather than the tens of
/// gigabytes it would at a world terrain's level.
pub const ZONE_LEVEL: u8 = 12;

/// The media type of the tiles.
const CONTENT_TYPE: &str = "application/vnd.quantized-mesh";

/// What baking a layer into a store did.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The layer was whole already: nothing was read but the inputs' bytes.
    AlreadyThere,
    Baked {
        tiles: u64,
        /// Tiles inside the bounds not made: a hole reaches them.
        missing: u64,
        /// The meshes' bytes, before and after compression.
        mesh_bytes: u64,
        stored_bytes: u64,
        /// How far each level lies from the deepest.
        departures: Vec<Departure>,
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
        check_detail(layer)?;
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
        let (outcome, missing) = job.fill(bucket, &name).await?;
        let layer = job.document(&missing)?;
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
    ) -> Result<(Outcome, Missing), String> {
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
        let (missing, departures) = made?;
        store.flush_all().await.map_err(said)?;
        let outcome = Outcome::Baked {
            tiles: count,
            missing: missing.count(),
            mesh_bytes: mesh_bytes.load(Ordering::Relaxed),
            stored_bytes,
            departures,
        };
        Ok((outcome, missing))
    }

    /// Every tile of the pyramid the survey has the ground of, made and
    /// handed to `take`; says which are missing, and how far the levels lie
    /// from the deepest.
    fn make(
        &self,
        take: &(dyn Fn(TileCoord, Vec<u8>) -> Result<(), String> + Sync),
    ) -> Result<(Missing, Vec<Departure>), String> {
        let relief = Relief::open(&self.layer, &self.bounds, &self.base, &self.options)?;
        let source = HeightfieldSource {
            tile_steps: tile_steps(&self.layer),
            normal_reach_m: normals_over_m(&self.layer),
            outside: Outside::NoSuchTile,
            ..HeightfieldSource::new(Arc::clone(&relief.heights), self.layer.max_level)
        };
        let departures = Departures::new();
        let missing = self.pyramid.walk(self.options.jobs, &|at, beneath| {
            let made = source.relief(at, beneath);
            if let Some(tile) = &made {
                departures.add(at.level, &source.departures(tile, COMPARED_PER_SIDE));
            }
            if let Some(why) = relief.failure() {
                return Err(format!(
                    "terrain layer {}: tile {}/{}/{}: {why}",
                    self.layer.name, at.level, at.x, at.y
                ));
            }
            let Some(tile) = made else {
                return Ok(None);
            };
            take(at, tile.bytes)?;
            Ok(Some(tile.range))
        })?;
        Ok((missing, departures.by_level()))
    }

    /// The layer's `layer.json`; refused when it holds no tile at all.
    fn document(&self, missing: &Missing) -> Result<LayerJson, String> {
        let available = self.pyramid.available(missing);
        let first = available
            .iter()
            .position(|ranges| !ranges.is_empty())
            .ok_or_else(|| {
                format!(
                    "layer {}: no tile inside its bounds has all its ground in the inputs",
                    self.layer.name
                )
            })?;
        Ok(LayerJson {
            minzoom: u32::try_from(first).map_err(said)?,
            available,
            attribution: Some(self.layer.attribution.clone()),
            ..LayerJson::for_footprint(
                self.bounds.rect(),
                self.layer.max_level,
                &["octvertexnormals"],
            )
        })
    }
}

/// A layer's heights: the survey, its surface over it, its fill under it.
struct Relief {
    heights: Arc<dyn Heights>,
    /// The models read, for what went wrong reading them.
    read: Vec<Arc<DemHeights>>,
}

impl Relief {
    fn open(
        layer: &LayerDescription,
        bounds: &Bounds,
        base: &Path,
        options: &BakeOptions,
    ) -> Result<Self, String> {
        let plan = plan_memory(options, inputs_of(layer).count(), 0)?;
        let cache = plan.cache_per_input_bytes;
        let heights = |dem: &Dem| {
            DemHeights::new(dem, bounds.rect(), options.max_supersample, Uncovered::Hole)
        };
        let mut survey = heights(&Dem::open(layer.dem(), base, cache)?);
        if let Some(surface) = &layer.surface {
            let files = Dem::open(surface_dem(layer, surface), base, cache)?.files;
            survey = survey.with_surface(&files, surface);
        }
        let survey = Arc::new(survey);
        let Some(fill) = &layer.fill else {
            return Ok(Self {
                heights: Arc::clone(&survey) as Arc<dyn Heights>,
                read: vec![survey],
            });
        };
        let name = format!("{}, its fill", layer.name);
        let coarse = Arc::new(heights(&Dem::open(fill_dem(&name, fill), base, cache)?));
        let blend_m = fill.blend_m.unwrap_or(DEFAULT_INSET_BLEND_M);
        let inset = Inset::new(Arc::clone(&survey), Arc::clone(&coarse)).with_blend_m(blend_m);
        Ok(Self {
            heights: Arc::new(inset),
            read: vec![survey, coarse],
        })
    }

    /// Why a height could not be read, if one could not: never a hole.
    fn failure(&self) -> Option<String> {
        self.read.iter().find_map(|heights| heights.take_failure())
    }
}

fn surface_dem<'a>(layer: &'a LayerDescription, surface: &'a SurfaceDescription) -> DemInputs<'a> {
    DemInputs {
        inputs: &surface.inputs,
        ..layer.dem()
    }
}

fn fill_dem<'a>(name: &'a str, fill: &'a FillDescription) -> DemInputs<'a> {
    DemInputs {
        name,
        inputs: &fill.inputs,
        vertical: fill.vertical.as_deref(),
        grid: fill.grid.as_ref(),
    }
}

/// Every file a layer is made of, in the order its identity counts them.
fn inputs_of(layer: &LayerDescription) -> impl Iterator<Item = &PathBuf> {
    let surface = layer.surface.iter().flat_map(|s| &s.inputs);
    let fill = layer
        .fill
        .iter()
        .flat_map(|f| f.inputs.iter().chain(&f.grid));
    layer
        .inputs
        .iter()
        .chain(&layer.grid)
        .chain(surface)
        .chain(fill)
}

fn vertices_per_side(layer: &LayerDescription) -> usize {
    layer.vertices_per_side.unwrap_or(VERTICES_PER_SIDE)
}

/// The steps along a tile's side, by level: the description's
/// `tile_steps`, or its `vertices_per_side` at every level
/// ([`VERTICES_PER_SIDE`] unless said).
fn tile_steps(layer: &LayerDescription) -> TileSteps {
    layer.tile_steps.clone().unwrap_or_else(|| {
        let steps = u32::try_from(vertices_per_side(layer).saturating_sub(1)).unwrap_or(u32::MAX);
        TileSteps::uniform(steps)
    })
}

fn normals_over_m(layer: &LayerDescription) -> f64 {
    layer.normals_over_m.unwrap_or(NORMALS_OVER_M)
}

/// Refuses numbers no tile can be made with.
fn check_detail(layer: &LayerDescription) -> Result<(), String> {
    let refused = |why: String| Err(format!("layer {}: {why}", layer.name));
    // As many as a declaration by level may give (`TileSteps`): past 256 a
    // side a quantized mesh numbers its vertices in 32 bits.
    let vertices = vertices_per_side(layer);
    let most = tuile_terrain::heightfield::MAX_TILE_STEPS as usize + 1;
    if !(2..=most).contains(&vertices) {
        return refused(format!("vertices_per_side is 2 to {most}, not {vertices}"));
    }
    let normals = normals_over_m(layer);
    if !(normals.is_finite() && normals >= 0.0) {
        return refused(format!("normals_over_m is a distance, not {normals}"));
    }
    if let Some(s) = &layer.surface {
        if s.inputs.is_empty() || !s.from_m.is_finite() || !s.to_m.is_finite() || s.from_m > s.to_m
        {
            return refused("surface has inputs, and from_m no higher than to_m".into());
        }
    }
    if let Some(f) = &layer.fill {
        if f.inputs.is_empty() || f.blend_m.is_some_and(|m| !(m.is_finite() && m >= 0.0)) {
            return refused("fill has inputs, and blend_m is a distance".into());
        }
    }
    Ok(())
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
    let inputs: Vec<String> = inputs_of(layer).map(sha).collect::<Result<_, _>>()?;
    // How many of them are each model's: the same files in other roles are
    // another layer.
    let surface = layer.surface.as_ref().map(
        |s| serde_json::json!({ "inputs": s.inputs.len(), "from_m": s.from_m, "to_m": s.to_m }),
    );
    let fill = layer.fill.as_ref().map(|f| {
        serde_json::json!({
            "inputs": f.inputs.len(),
            "vertical": f.vertical,
            "grid": f.grid.is_some(),
            "blend_m": f.blend_m.unwrap_or(DEFAULT_INSET_BLEND_M),
        })
    });
    let mut identity = serde_json::json!({
        "tiles_version": TILES_VERSION,
        "name": layer.name,
        "source": layer.source,
        "licence": layer.licence,
        "attribution": layer.attribution,
        "min_level": layer.min_level,
        "max_level": layer.max_level,
        "bounds": bounds,
        "vertical": layer.vertical,
        "grid": layer.grid.is_some(),
        "surface": surface,
        "fill": fill,
        "files": inputs,
        "max_supersample": options.max_supersample,
        "vertices_per_side": vertices_per_side(layer),
        "normals_over_m": normals_over_m(layer),
    });
    // Stated by level, the steps are in the name; unstated, the name is the
    // one the layer had before they could be.
    if let (Some(steps), Some(map)) = (&layer.tile_steps, identity.as_object_mut()) {
        map.insert("tile_steps".into(), serde_json::json!(steps));
    }
    Ok(identity.to_string())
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
