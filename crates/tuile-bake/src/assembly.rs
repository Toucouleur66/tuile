// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The globe a bake converges on, from sources already opened.
//!
//! Which sources, and over what transport, is the shell's; how a bake
//! builds a globe of them is one rule, here ([`Making`]).

use std::sync::Arc;

use tuile_core::fetch::Fetched;
use tuile_core::raster::{
    CachedImagery, ImageryCoord, ImageryProvider, Projection, RasterError, TilingScheme,
};
use tuile_core::storage::{ContentStore, Stamp};
use tuile_core::texels::{ImageryPlan, StoredPlan};
use tuile_planetary::{
    GlobeOptions, Held, HeldDrape, ImageryPlanHandle, LayerBudget, NightImagery, Sources,
    SubstituteImagery,
};
use tuile_terrain::{CachedTerrain, LayerJson, TerrainSource, TerrainSourceError, TileCoord};

use crate::tile::Finish;

/// The cache namespace of a source asset: `asset-1` for the terrain asset 1.
/// A tile store names its layers the same way.
pub fn source_namespace(asset_id: i64) -> String {
    format!("asset-{asset_id}")
}

/// The source asset a namespace names: the inverse of [`source_namespace`].
/// A pack of references records its two sources this way, as the layers of
/// the tile store its tiles came through.
pub fn asset_of_namespace(namespace: &str) -> Option<i64> {
    namespace.strip_prefix("asset-")?.parse().ok()
}

/// How a bake makes its globe: what of it a caller chooses.
#[derive(Clone)]
pub(crate) struct Making {
    /// How deep the quadtree may divide; none is as deep as the imagery.
    pub max_level: Option<u32>,
    /// What the caller already holds, so its layers are never fetched.
    pub held_drape: Option<HeldDrape>,
    /// The largest side a tile's mosaic is composed at.
    pub composed_at: u32,
    pub finish: Finish,
    /// The terrain's allowance above its ancestors' ranges
    /// ([`GlobeOptions::terrain_errors_allowed`]).
    pub terrain_errors_allowed: f64,
}

impl Making {
    /// The options of a globe of terrain alone.
    pub(crate) fn bare(&self) -> GlobeOptions {
        // Not a budget — the count of imagery layers one drape may CARRY. The
        // loader silently drops layers past it and the ground reverts to the
        // coarse capture exactly where tiles straddle worst: measured as an
        // exposure checkerboard across the whole frame, absent from the viewer
        // over the same data. The bake runs on the CPU, where a layer costs a
        // loop iteration and not a per-fragment fetch, so the ceiling applies.
        let imagery_slots = LayerBudget::default();
        imagery_slots.set_unbounded();
        // Whether its tiles are named and never drawn: a session that
        // finishes its tiles by identity composes no drape, so a tile the
        // store can describe need not be downloaded
        // (`GlobeOptions::imagery_by_stamp`), and lights no mesh, so no
        // terrain tile's normals are decoded (`GlobeOptions::decode_normals`)
        // — the render decodes the store's bytes again, normals and all.
        // (Every terrain tile's skirts come apart from its surface —
        // `tuile_terrain::to_ground` — and a bake that draws its frames
        // hangs them back: `tile::finished_as`.)
        let names_only = self.finish == Finish::Identity;
        GlobeOptions {
            no_imagery: true,
            max_level: self.max_level,
            imagery_slots,
            // On, and not a knob. Everything else in this crate is exact by
            // construction — `exact_traversal` refuses stand-ins and forbids
            // holes for the same reason — and a coarse layer chosen from
            // whatever a bounded cache happens to hold is the last decision
            // here that depends on how fast tiles arrived. It was measured
            // re-draping 16 of 80 identically selected tiles between two runs
            // of one frame.
            deterministic_floor: true,
            held_drape: self.held_drape.clone(),
            composed_at: self.composed_at,
            imagery_by_stamp: names_only,
            // A bake never compresses: its textures are written out as PNG, and
            // a tile stored compressed is unpacked to RGBA8.
            imagery_plan: ImageryPlanHandle::new(ImageryPlan::RGBA8),
            stored_imagery: StoredPlan::OFF,
            tones: Default::default(),
            decode_normals: !names_only,
            substitute: None,
            night: None,
            imagery_draws: tuile_planetary::DEFAULT_IMAGERY_PASSES,
            imagery_cache_tiles: tuile_planetary::DEFAULT_CACHE_TILES,
            mesh_cache_tiles: tuile_planetary::DEFAULT_CACHE_TILES,
            terrain_errors_allowed: self.terrain_errors_allowed,
        }
    }

    /// The options of a globe draped with its imagery, the substitute of its
    /// far tiles and the night layer above it when there are any.
    pub(crate) fn draped(
        &self,
        substitute: Option<SubstituteImagery>,
        night: Option<NightImagery>,
    ) -> GlobeOptions {
        GlobeOptions {
            no_imagery: false,
            substitute,
            night,
            ..self.bare()
        }
    }
}

/// Where source tiles are kept, when they are.
pub(crate) type Cache = Option<Arc<dyn ContentStore>>;

type HeldTerrain = Held<dyn TerrainSource>;
type HeldImagery = Held<dyn ImageryProvider>;

/// The terrain `asset` of a host's sources, through `cache`.
pub(crate) async fn terrain_of(
    sources: &dyn Sources,
    asset: i64,
    cache: Cache,
) -> Result<(LayerJson, Cached<HeldTerrain, CachedTerrain<HeldTerrain>>), String> {
    let (layer, terrain) = sources.terrain(asset).await?;
    Ok((layer, Cached::terrain(Held(terrain), cache, asset)))
}

/// The imagery `asset` of a host's sources, through `cache`.
pub(crate) async fn imagery_of(
    sources: &dyn Sources,
    asset: i64,
    cache: Cache,
) -> Result<Cached<HeldImagery, CachedImagery<HeldImagery>>, String> {
    let imagery = sources.imagery(asset).await?;
    let namespace = source_namespace(asset);
    Ok(Cached::imagery(Held(imagery), cache, namespace))
}

/// Stands in for an imagery provider when there is to be no imagery.
///
/// `globe()` is generic over a provider and there is no null implementation to
/// hand it, so terrain-only would otherwise mean resolving Bing and then
/// throwing the result away — a network round trip and a set of credentials for
/// data nothing reads.
///
/// Its fetch is unreachable rather than empty: with `no_imagery` set the loader
/// never drapes, so a call here would mean the option stopped being honoured,
/// and an error naming that is worth more than a blank texture that quietly
/// looks like a missing tile.
pub(crate) struct NoImagery;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ImageryProvider for NoImagery {
    fn tiling_scheme(&self) -> TilingScheme {
        // Never consulted for draping; shaped to be obviously inert if it is.
        TilingScheme {
            projection: Projection::Geographic,
            root_tiles_x: 2,
            root_tiles_y: 1,
            tile_size: 1,
            minimum_level: 0,
            maximum_level: 0,
        }
    }

    async fn fetch_tile_bytes(
        &self,
        coord: ImageryCoord,
    ) -> Result<Fetched<bytes::Bytes>, RasterError> {
        Err(RasterError::Image(format!(
            "imagery is disabled for this session, but {coord:?} was requested"
        )))
    }
}

/// A source, behind the tile cache or not — one type either way, so the globe
/// is assembled by the same code in both cases.
pub(crate) enum Cached<T, C> {
    Direct(T),
    Through(C),
}

impl<T: TerrainSource> Cached<T, CachedTerrain<T>> {
    pub(crate) fn terrain(inner: T, cache: Cache, asset: i64) -> Self {
        match cache {
            Some(c) => Cached::Through(CachedTerrain::new(inner, c, source_namespace(asset))),
            None => Cached::Direct(inner),
        }
    }
}

impl<P: ImageryProvider> Cached<P, CachedImagery<P>> {
    /// `inner`, its tiles kept under `namespace`: an asset's
    /// ([`source_namespace`]), or a source's own that is no catalog's asset.
    pub(crate) fn imagery(inner: P, cache: Cache, namespace: String) -> Self {
        match cache {
            Some(c) => Cached::Through(CachedImagery::new(inner, c, namespace)),
            None => Cached::Direct(inner),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl<T: TerrainSource, C: TerrainSource> TerrainSource for Cached<T, C> {
    async fn fetch_tile(&self, coord: TileCoord) -> Result<Fetched<Vec<u8>>, TerrainSourceError> {
        match self {
            Cached::Direct(s) => s.fetch_tile(coord).await,
            Cached::Through(s) => s.fetch_tile(coord).await,
        }
    }

    fn vertices_per_side(&self, coord: TileCoord) -> Option<usize> {
        match self {
            Cached::Direct(s) => s.vertices_per_side(coord),
            Cached::Through(s) => s.vertices_per_side(coord),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl<P: ImageryProvider, C: ImageryProvider> ImageryProvider for Cached<P, C> {
    fn tiling_scheme(&self) -> TilingScheme {
        match self {
            Cached::Direct(p) => p.tiling_scheme(),
            Cached::Through(p) => p.tiling_scheme(),
        }
    }

    async fn fetch_tile_bytes(
        &self,
        coord: ImageryCoord,
    ) -> Result<Fetched<bytes::Bytes>, RasterError> {
        match self {
            Cached::Direct(p) => p.fetch_tile_bytes(coord).await,
            Cached::Through(p) => p.fetch_tile_bytes(coord).await,
        }
    }

    async fn fetch_tile_stamp(&self, coord: ImageryCoord) -> Stamp {
        match self {
            Cached::Direct(p) => p.fetch_tile_stamp(coord).await,
            Cached::Through(p) => p.fetch_tile_stamp(coord).await,
        }
    }
}
