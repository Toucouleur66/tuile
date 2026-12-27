// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! One tile of a frame, finished: named, or composed and encoded.
//!
//! Functions of a tile's content and nothing else: no file, no clock, no
//! thread, no environment. What runs them, and on how many threads, is the
//! shell's ([`crate::Session`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use glam::DVec3;
use tuile_core::budget::{DrawItem, ResourceId};
use tuile_core::content::{DecodedTileContent, DrapeContent};
use tuile_core::source::TileId;

/// What a session makes of a tile once its content has arrived.
///
/// A renderer is handed geometry and a picture. A bake that writes a pack
/// which only *refers* to the tile store is handed neither: such a pack names
/// each tile, its drape, and where both come from in the store, and whoever
/// renders it reads the terrain and the imagery there. Composing a mosaic and
/// encoding it to PNG for that pack is the cost of a frame — CPU, and the
/// memory of every picture held until the film is over — spent on bytes
/// nothing ever reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Finish {
    /// The mesh and the drape's mosaic, composed and encoded: what a renderer
    /// draws, and what a pack that carries its tiles stores.
    #[default]
    Pictures,
    /// The tile's identity only — its drape's fingerprint and what it refers
    /// to in the tile store. Nothing is composed, nothing encoded, and the
    /// mesh and the imagery are let go as soon as they have been named. The
    /// selection, the drapes and the fetches are exactly those of
    /// [`Finish::Pictures`]; a frame's tiles then carry no geometry, so this
    /// is for a pack by reference and nothing that draws.
    Identity,
}

/// Why a frame did not produce geometry.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame did not converge within {0:?}")]
    TimedOut(Duration),
    #[error("the geometry server hung up")]
    ServerGone,
    #[error("{count} tile(s) failed to load; first: {first}")]
    TilesFailed { count: usize, first: String },
    /// The selection named tiles whose content the session never received.
    ///
    /// Unreachable while the eager contract holds, and loud on purpose if it
    /// ever stops: the server sends a tile's `Content` **once per residency**,
    /// so a consumer that keeps its own residency and drops a tile has no way
    /// to ask for it again — it would simply render a hole.
    #[error("{count} selected tile(s) had no content; first: {first:?}")]
    MissingContent { count: usize, first: TileId },
    #[error("encoding a texture: {0}")]
    TextureEncode(String),
    /// A thread panicked while holding the frame's encode map. Only reachable
    /// if something above already went wrong, but the boundary must not turn it
    /// into a second panic.
    #[error("the frame's texture cache was left poisoned")]
    Poisoned,
    /// The host raised the session's [`crate::Cancel`]: the frame was given up,
    /// before it started or while it waited on its loads.
    #[error("the bake was cancelled")]
    Cancelled,
}

impl TextureKey {
    /// The drape's fingerprint. Zero for a texture the tile owns rather than
    /// one we composed.
    pub(crate) fn drape(&self) -> u64 {
        self.drape
    }
}

/// One tile's geometry, ready to hand to a renderer.
///
/// Positions are f32 **relative to `origin_ecef`** — the anti-jitter protocol.
/// A consumer places the tile with a double-precision transform built from
/// `origin_ecef` and its own render origin; going through f32 for that
/// subtraction is exactly what the protocol exists to avoid.
#[derive(Debug)]
pub struct TileGeometry {
    pub tile: TileId,
    pub origin_ecef: DVec3,
    pub content: DecodedTileContent,
    /// What this tile's baked mosaic is keyed by in the session's memo, when
    /// it has one. Computed before the bake so a repeat can be recognised.
    pub(crate) baked: Option<TextureKey>,
    /// The baked texture, when an earlier frame already produced it.
    ///
    /// Held as an `Arc` rather than looked up again on demand: the memo
    /// evicts, and a frame that promised a texture must be able to hand out
    /// its bytes however long it lives.
    pub(crate) memoized: Option<Arc<EncodedTexture>>,
    /// Where the tile comes from in the tile store, when the session's
    /// source notes it: the terrain tile its mesh was built from, and the
    /// imagery tiles of its drape with their placement.
    pub(crate) refs: Option<tuile_pack::TileRefs>,
    /// What is left of the mesh when the tile was finished by identity
    /// ([`Finish::Identity`]): its counts, which a pack by reference records
    /// beside each tile. `None` for a tile that still has its mesh.
    pub(crate) shape: Option<Shape>,
    /// The night drape it wears ([`tuile_planetary::NIGHT_LAYER`]), kept
    /// apart from its ground: `None` for none.
    pub(crate) night: Option<TileNight>,
}

/// A finished tile's night drape, as a pack records it: on its own, by its
/// identity, beside the tile's ground ([`tuile_pack::NightWorn`]).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TileNight {
    /// Withheld by the loader: the pack holds it under this identity.
    Held(u64),
    /// An ancestor's, withheld by the loader: made from the ancestor's
    /// record the pack holds, through `uv`, under `drape`.
    HeldThrough {
        drape: u64,
        ancestor: tuile_pack::HeldNight,
        uv: tuile_core::budget::UvTransform,
    },
    /// Its tiles, named in the night layer's store, under this identity.
    Placed {
        drape: u64,
        placements: Vec<tuile_pack::ImageryPlacement>,
    },
    /// Its tiles, which the source noted nothing of: there is nothing to
    /// refer to, and a pack must refuse it.
    Unnamed(u64),
}

impl TileNight {
    /// The identity it is recorded under.
    pub(crate) fn drape(&self) -> u64 {
        match self {
            TileNight::Held(drape) | TileNight::Unnamed(drape) => *drape,
            TileNight::Placed { drape, .. } | TileNight::HeldThrough { drape, .. } => *drape,
        }
    }
}

/// The size of a mesh that was let go, and its base colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shape {
    pub vertex_count: u32,
    pub index_count: u32,
    pub base_color_factor: [f32; 4],
}

impl TileGeometry {
    /// One tile as a pack hands it over: geometry already decoded, texture
    /// already encoded, nothing left to bake.
    ///
    /// The drape travels through a `TextureKey` rather than a field of its
    /// own, because that is what the key *is* — (tile, drape, index) — and a
    /// second place to put it is a second place for the two to disagree. The
    /// texture is `memoized`, which is exactly the path a live session takes
    /// for a drape an earlier frame already baked: `Frame::texture_png` hands
    /// it back untouched and nothing is re-encoded.
    pub(crate) fn packed(
        tile: TileId,
        origin_ecef: DVec3,
        content: DecodedTileContent,
        drape: u64,
        memoized: Option<Arc<EncodedTexture>>,
    ) -> Self {
        Self {
            tile,
            origin_ecef,
            content,
            baked: Some(TextureKey {
                tile,
                drape,
                texture_index: 0,
            }),
            memoized,
            refs: None,
            shape: None,
            night: None,
        }
    }

    /// The identity of the night drape it wears, when it wears one.
    pub(crate) fn night_drape(&self) -> Option<u64> {
        self.night.as_ref().map(TileNight::drape)
    }

    /// What the baked mosaic on this tile was composed from, or `0` when the
    /// tile carries no drape of ours.
    ///
    /// Crossing the boundary so the consumer can tell "the same tile, redraped"
    /// from "the same tile, unchanged" with an integer compare — the one
    /// distinction that decides whether a kept prim needs its material dirtied.
    ///
    /// Public because a bake needs it for the same reason a renderer does, and
    /// for one more: it is half of a tile's identity in a pre-baked pack. A
    /// pack that deduplicated on the id alone would hand the last frame of a
    /// shot the imagery of the first.
    pub fn drape(&self) -> u64 {
        self.baked.map_or(0, |key| key.drape())
    }
}

/// A texture, as the renderer will ask for it.
#[derive(Debug)]
pub struct EncodedTexture {
    /// The `tuile://` URI a material points at, and the key the host's asset
    /// resolver will be handed back.
    pub uri: String,
    /// PNG bytes.
    pub png: Vec<u8>,
}

/// What makes one tile's texture unique across frames.
///
/// Identity alone is not enough. The same tile is re-draped at a different
/// imagery level when the camera moves, and serving the previous drape would
/// pin the ground at the sharpness of a frame that is gone. What decides the
/// pixels is the set of layers that went into the bake — so that is what
/// decides the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TextureKey {
    tile: TileId,
    /// Hash of the drape: every layer coordinate, in order, plus the bake
    /// size. Zero for a texture the tile owns rather than one we composed.
    drape: u64,
    texture_index: usize,
}

/// Baked, encoded textures kept **between** frames.
///
/// The reason this exists, measured on the farm: a camera orbit re-selects
/// almost the same tiles every frame, and without a memo each one is re-baked
/// (a 2048² mosaic composed from its layers) and re-encoded to PNG — around
/// sixty seconds of pure CPU per frame, on a GPU that draws it in
/// milliseconds. With it, only tiles that are new or re-draped pay.
///
/// Bounded on purpose. This holds megabytes per tile and a long shot visits
/// thousands: `TUILE_TEXTURE_MEMO_MB` (default 1024) caps it, and the
/// least-recently-used entries go first. Eviction is safe at any moment
/// because every frame holds an `Arc` to the textures it handed out.
#[derive(Debug)]
pub(crate) struct TextureMemo {
    inner: Mutex<MemoInner>,
    budget_bytes: usize,
}

#[derive(Debug, Default)]
struct MemoInner {
    entries: HashMap<TextureKey, (Arc<EncodedTexture>, u64)>,
    bytes: usize,
    clock: u64,
}

impl TextureMemo {
    pub(crate) fn new(budget_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(MemoInner::default()),
            budget_bytes,
        }
    }

    /// The texture for `key`, if it is still held. Marks it as just used.
    pub(crate) fn get(&self, key: TextureKey) -> Option<Arc<EncodedTexture>> {
        // A poisoned memo degrades to a miss: it costs a re-bake, and that is
        // strictly better than failing a render over a cache.
        let mut inner = self.inner.lock().ok()?;
        inner.clock += 1;
        let clock = inner.clock;
        let (entry, used) = inner.entries.get_mut(&key)?;
        *used = clock;
        Some(Arc::clone(entry))
    }

    /// Records `entry` under `key`, evicting the oldest entries if the budget
    /// is exceeded.
    pub(crate) fn insert(&self, key: TextureKey, entry: &Arc<EncodedTexture>) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner.clock += 1;
        let clock = inner.clock;
        let size = entry.png.len();
        if inner
            .entries
            .insert(key, (Arc::clone(entry), clock))
            .is_none()
        {
            inner.bytes += size;
        }
        if inner.bytes <= self.budget_bytes {
            return;
        }
        // Bulk-evict down to 80 % rather than one entry at a time: the sort is
        // paid once instead of on every insert while a big frame streams in.
        let mut ages: Vec<(u64, TextureKey)> = inner
            .entries
            .iter()
            .map(|(k, (_, used))| (*used, *k))
            .collect();
        ages.sort_unstable_by_key(|(used, _)| *used);
        let target = self.budget_bytes * 4 / 5;
        for (_, key) in ages {
            if inner.bytes <= target {
                break;
            }
            if let Some((entry, _)) = inner.entries.remove(&key) {
                inner.bytes -= entry.png.len();
            }
        }
    }
}

/// A converged answer for one camera.
pub struct Frame {
    /// Tiles in traversal order.
    ///
    /// Ordered on purpose: the driver also returns a `HashMap`, whose iteration
    /// order is seeded per process, so a consumer that walked it would emit
    /// prims in a different order on every run — and a farm comparing two
    /// renders of the same frame would see a difference that is not there.
    pub tiles: Vec<Arc<TileGeometry>>,
    /// Textures encoded so far, keyed by (tile index, texture index).
    ///
    /// Filled on demand and never evicted, because the C boundary hands out
    /// borrows that stay valid until the frame is freed. Encoding is deferred
    /// rather than done up front for the ordinary reason: a renderer asks for
    /// the textures it will actually sample, which after frustum and material
    /// culling is rarely all of them.
    encoded: Mutex<HashMap<(usize, usize), Arc<EncodedTexture>>>,
    /// Textures kept across frames. The per-frame map above is what keeps a
    /// handed-out borrow alive; this is what stops the work being redone.
    memo: Arc<TextureMemo>,
    /// Scopes this frame's asset URIs. See [`Frame::texture_uri`].
    dataset: Arc<str>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("tiles", &self.tiles.len())
            .finish_non_exhaustive()
    }
}

impl Frame {
    /// Builds a frame that shares a session's texture memo.
    pub(crate) fn with_memo(
        dataset: impl Into<Arc<str>>,
        tiles: Vec<Arc<TileGeometry>>,
        memo: Arc<TextureMemo>,
    ) -> Self {
        Self {
            tiles,
            encoded: Mutex::new(HashMap::new()),
            memo,
            dataset: dataset.into(),
        }
    }

    /// What scopes this frame's asset URIs.
    pub fn dataset(&self) -> &str {
        &self.dataset
    }

    /// The URI under which a tile's texture is published.
    ///
    /// Defined here, in one place, because both sides must agree: the material
    /// a consumer authors names this string and the asset resolver is handed it
    /// back verbatim. Deriving it independently on each side is how they drift
    /// and every texture silently resolves to nothing.
    ///
    /// # Why the dataset is in the path
    ///
    /// A [`TileId`] is unique **within one tree**, not globally. Two sessions —
    /// two ion assets, or a terrain-only globe beside a textured one — hand out
    /// the same ids for different tiles, and a resolver keyed on the id alone
    /// would serve one session's texture to the other. Silently: the bytes are
    /// a valid PNG, so nothing errors, and the wrong imagery simply appears.
    ///
    /// # Why a name and not a counter
    ///
    /// The dataset is derived from what the session reads — for an ion globe,
    /// its asset ids — rather than assigned from a counter at open time. A
    /// counter depends on the order sessions happen to be opened, so two farm
    /// nodes rendering the same frame would emit different asset paths for
    /// identical data, and a comparison would report a difference that is not
    /// there. Same reason `BulkFrame.selected` is iterated rather than its
    /// `HashMap`.
    /// # Why the drape is in the name
    ///
    /// A tile keeps its id when the camera moves, but its imagery does not: it
    /// is re-draped at another level and the pixels change underneath. With a
    /// name that ignored that, every asset cache between here and the renderer
    /// would go on serving the picture it already had — the tile would render,
    /// plausibly, at yesterday's sharpness. Naming the bytes rather than the
    /// slot makes a re-drape a different asset, which is the only way a cache
    /// can be right by construction.
    pub fn texture_uri(dataset: &str, tile: TileId, texture: usize, drape: u64) -> String {
        format!(
            "tuile://{dataset}/tile/{}/texture/{texture}.{drape:016x}.png",
            tile.0
        )
    }

    /// The PNG for one tile's texture, encoding it on first request.
    ///
    /// Returns `None` for an out-of-range index. The `Arc` is what makes the
    /// borrow handed across the C boundary safe: the bytes live as long as the
    /// frame, whatever the caller does with the map afterwards.
    pub fn texture_png(
        &self,
        tile_index: usize,
        texture_index: usize,
    ) -> Result<Option<Arc<EncodedTexture>>, FrameError> {
        let Some(tile) = self.tiles.get(tile_index) else {
            return Ok(None);
        };

        let key = (tile_index, texture_index);
        if let Some(hit) = self
            .encoded
            .lock()
            .map_err(|_| FrameError::Poisoned)?
            .get(&key)
        {
            return Ok(Some(Arc::clone(hit)));
        }

        // Already baked and encoded by an earlier frame: the bake was skipped,
        // so this is the only copy that exists.
        if texture_index == 0 {
            if let Some(hit) = &tile.memoized {
                let mut map = self.encoded.lock().map_err(|_| FrameError::Poisoned)?;
                return Ok(Some(Arc::clone(
                    map.entry(key).or_insert_with(|| Arc::clone(hit)),
                )));
            }
        }

        let Some(texture) = tile.content.textures.get(texture_index) else {
            return Ok(None);
        };

        // Encoded outside the lock: this is milliseconds of CPU per texture,
        // and holding the map while it runs would serialise every other tile's
        // encode behind it for no reason.
        let rgba8 = texture.rgba8().ok_or_else(|| {
            FrameError::TextureEncode("block-compressed texels cannot be written as PNG".into())
        })?;
        let mut png = Vec::new();
        image::write_buffer_with_format(
            &mut std::io::Cursor::new(&mut png),
            rgba8,
            texture.width,
            texture.height,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .map_err(|e| FrameError::TextureEncode(e.to_string()))?;

        let entry = Arc::new(EncodedTexture {
            uri: Self::texture_uri(&self.dataset, tile.tile, texture_index, tile.drape()),
            png,
        });

        // Another thread may have won the race; keep whichever landed first so
        // every caller sees one buffer at one address.
        let mut map = self.encoded.lock().map_err(|_| FrameError::Poisoned)?;
        let entry = Arc::clone(map.entry(key).or_insert_with(|| Arc::clone(&entry)));
        drop(map);
        // Offered to the next frame. Only a baked drape is worth keeping: a
        // texture the tile owns is decoded from its own content anyway.
        if let (0, Some(baked)) = (texture_index, tile.baked) {
            self.memo.insert(baked, &entry);
        }
        Ok(Some(entry))
    }
}

/// A tile dressed for a bake: the ground's drapes worn on its content as
/// [`tuile_core::drive::dress`] wears them, and the night layer's
/// ([`tuile_planetary::NIGHT_LAYER`]) kept apart — not the ground's
/// picture, never composed into it, recorded on its own
/// ([`tuile_pack::NightWorn`]).
pub(crate) struct Dressed {
    pub(crate) content: DecodedTileContent,
    pub(crate) night: Option<NightDressed>,
}

/// The night drape a tile wears, as it was delivered.
pub(crate) enum NightDressed {
    /// Withheld: the pack holds it under this identity.
    Held(u64),
    /// An ancestor's, withheld: the pack holds it as the ancestor's,
    /// recorded for the tile under `drape` from that record, through `uv`.
    HeldThrough {
        drape: u64,
        ancestor: tuile_pack::HeldNight,
        uv: tuile_core::budget::UvTransform,
    },
    /// Its tiles, placed in the tile's uv square — an ancestor's through
    /// the uv the budget chose it with — under this identity.
    Worn {
        drape: u64,
        layers: Vec<tuile_core::raster::ImageryLayer>,
    },
}

/// The identity a night drape is recorded under, worn through `uv`: the
/// drape's own — the very number the loader asks the pack about before it
/// composes the drape ([`tuile_planetary::GlobeOptions::held_drape`]) — for
/// a tile's own drape; mixed with `uv` for an ancestor's, whose placements
/// are another tile's.
fn night_key(identity: u64, uv: tuile_core::budget::UvTransform) -> u64 {
    if uv == tuile_core::budget::UvTransform::IDENTITY {
        return identity;
    }
    uv.scale.iter().chain(&uv.offset).fold(identity, |h, v| {
        (h ^ v.to_bits()).wrapping_mul(0x0100_0000_01b3)
    })
}

/// `item`'s drapes on `mesh`, as [`Dressed`]: a tile only named is dressed
/// without a copy of its meshes.
pub(crate) fn dress_for(
    mesh: &DecodedTileContent,
    item: &DrawItem,
    drapes: &HashMap<ResourceId, Arc<DrapeContent>>,
    finish: Finish,
) -> Dressed {
    let is_night = |r: &ResourceId| r.layer() == Some(tuile_planetary::NIGHT_LAYER);
    let ground: HashMap<ResourceId, Arc<DrapeContent>> = drapes
        .iter()
        .filter(|&(r, _)| !is_night(r))
        .map(|(r, d)| (*r, Arc::clone(d)))
        .collect();
    let content = match finish {
        Finish::Identity => tuile_core::drive::dress_named(mesh, item, &ground),
        Finish::Pictures => tuile_core::drive::dress(mesh, item, &ground),
    };
    // One night layer, so one night drape at most.
    let night = item
        .drapes
        .iter()
        .filter(|choice| is_night(&choice.resource))
        .find_map(|choice| drapes.get(&choice.resource).map(|d| (choice, d)))
        .map(|(choice, drape)| night_dressed(choice.resource.tile(), choice.uv, drape));
    Dressed { content, night }
}

/// `drape`, `owner`'s night drape, as a tile wears it through `uv`:
/// withheld, its own is the pack's record and an ancestor's is made from
/// the ancestor's record; delivered, its tiles placed in the tile's uv
/// square.
fn night_dressed(
    owner: TileId,
    uv: tuile_core::budget::UvTransform,
    drape: &DrapeContent,
) -> NightDressed {
    let key = night_key(drape.identity, uv);
    if !drape.withheld {
        return NightDressed::Worn {
            drape: key,
            layers: drape.tiles.iter().filter_map(|l| l.through(uv)).collect(),
        };
    }
    if uv == tuile_core::budget::UvTransform::IDENTITY {
        return NightDressed::Held(key);
    }
    NightDressed::HeldThrough {
        drape: key,
        ancestor: tuile_pack::HeldNight {
            tile: owner.0,
            drape: drape.identity,
        },
        uv,
    }
}

/// One decoded tile, made boundary-ready.
///
/// Draped imagery is baked to a single owned texture here — before anything
/// crosses the ABI — so the host sees `textures` and a `base_color_texture`
/// index and never the layer stack. Without this, every ion terrain tile
/// crosses with `textures` empty and `base_color_texture == -1`.
#[cfg(test)]
pub(crate) fn finish_tile(
    memo: &TextureMemo,
    dataset: &str,
    tile: TileId,
    decoded: DecodedTileContent,
    bake_max_size: u32,
) -> TileGeometry {
    finish_tile_from(memo, dataset, tile, decoded, bake_max_size, None)
}

/// Where a decoded tile comes from in the tile store: its terrain tile, and
/// the imagery tiles of its drape as they are stacked.
///
/// `None` when the source noted nothing of this tile, or of one of its
/// layers: a reference that names half of what a tile is made from is worse
/// than none, since it reads as complete.
fn refs_of(
    provenance: &tuile_planetary::Provenance,
    tile: TileId,
    decoded: &DecodedTileContent,
    bake_max_size: u32,
) -> Option<tuile_pack::TileRefs> {
    use tuile_pack::{StoreTile, TileRefs};
    use tuile_planetary::ImagerySet;
    let (level, x, y) = tile.terrain_coord();
    // By the tile and by the centre of this mesh: a tile can be built twice
    // in a session, from two places, and this is one of the two.
    let origin = provenance.terrain(
        tuile_terrain::TileCoord::new(level, x, y),
        decoded.local_origin_ecef.to_array(),
    )?;
    let imagery = decoded
        .imagery
        .iter()
        .map(|layer| {
            // A substitute's tile is named in the substitute's store: the
            // level's top bit, the digest its lane noted.
            let set = if layer.source & tuile_core::raster::SUBSTITUTE_SOURCE != 0 {
                ImagerySet::Substitute
            } else {
                ImagerySet::Source
            };
            placement_of(provenance, set, layer)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(TileRefs {
        terrain: StoreTile {
            level: u8::try_from(origin.source.level).ok()?,
            x: u32::try_from(origin.source.x).ok()?,
            y: u32::try_from(origin.source.y).ok()?,
            digest: origin.digest,
        },
        skirt_height: origin.skirt_height as f32,
        composed_side: tuile_core::raster::composed_side(&decoded.imagery, bake_max_size),
        imagery,
    })
}

/// A tile's night drape as a pack records it: its tiles named in the night
/// layer's store, as they lie.
fn night_of(
    provenance: Option<&tuile_planetary::Provenance>,
    dressed: Option<NightDressed>,
) -> Option<TileNight> {
    Some(match dressed? {
        NightDressed::Held(drape) => TileNight::Held(drape),
        NightDressed::HeldThrough {
            drape,
            ancestor,
            uv,
        } => TileNight::HeldThrough {
            drape,
            ancestor,
            uv,
        },
        NightDressed::Worn { drape, layers } => provenance
            .and_then(|p| {
                layers
                    .iter()
                    .map(|l| placement_of(p, tuile_planetary::ImagerySet::Night, l))
                    .collect::<Option<Vec<_>>>()
            })
            .map_or(TileNight::Unnamed(drape), |placements| TileNight::Placed {
                drape,
                placements,
            }),
    })
}

/// Where `layer`, a tile of the imagery set `set`, lies on its terrain tile
/// and what it is in its store: `None` when its lane noted nothing of it.
/// A substitute's level carries [`tuile_pack::StoreTile::SUBSTITUTE`] and
/// its place in the pack's list of substitutes: the loader's one
/// substitute lane is the first.
fn placement_of(
    provenance: &tuile_planetary::Provenance,
    set: tuile_planetary::ImagerySet,
    layer: &tuile_core::raster::ImageryLayer,
) -> Option<tuile_pack::ImageryPlacement> {
    use tuile_pack::StoreTile;
    let level = u8::try_from(layer.coord.level).ok().filter(|l| *l < 32)?;
    Some(tuile_pack::ImageryPlacement {
        tile: StoreTile {
            level: match set {
                tuile_planetary::ImagerySet::Substitute => StoreTile::substitute_level(level, 0),
                _ => level,
            },
            x: u32::try_from(layer.coord.x).ok()?,
            y: u32::try_from(layer.coord.y).ok()?,
            digest: provenance.imagery_of(set, layer.coord)?,
        },
        coverage: layer.coverage,
        translation: layer.translation,
        scale: layer.scale,
    })
}

/// [`finish_tile`], noting where the tile comes from when `provenance` knows.
#[cfg(test)]
pub(crate) fn finish_tile_from(
    memo: &TextureMemo,
    dataset: &str,
    tile: TileId,
    decoded: DecodedTileContent,
    bake_max_size: u32,
    provenance: Option<&tuile_planetary::Provenance>,
) -> TileGeometry {
    finish_tile_as(
        memo,
        dataset,
        tile,
        decoded,
        bake_max_size,
        provenance,
        Finish::Pictures,
    )
}

/// [`finish_dressed_as`] of a tile wearing no night drape.
#[cfg(test)]
pub(crate) fn finish_tile_as(
    memo: &TextureMemo,
    dataset: &str,
    tile: TileId,
    decoded: DecodedTileContent,
    bake_max_size: u32,
    provenance: Option<&tuile_planetary::Provenance>,
    finish: Finish,
) -> TileGeometry {
    finish_dressed_as(
        memo,
        dataset,
        tile,
        Dressed {
            content: decoded,
            night: None,
        },
        bake_max_size,
        provenance,
        finish,
    )
}

/// A tile as the session keeps it, dressed with a night drape or not,
/// finished as `finish` says.
///
/// Timed whatever the mode, into `finish_seconds`: an identity finish is the
/// cheap end of the same series, and a pack by reference reading near zero
/// there is the measurement, not a gap in it.
pub(crate) fn finish_dressed_as(
    memo: &TextureMemo,
    dataset: &str,
    tile: TileId,
    dressed: Dressed,
    bake_max_size: u32,
    provenance: Option<&tuile_planetary::Provenance>,
    finish: Finish,
) -> TileGeometry {
    tuile_core::metrics::metrics().finish_seconds.time(|| {
        finished_as(
            memo,
            dataset,
            tile,
            dressed,
            bake_max_size,
            provenance,
            finish,
        )
    })
}

/// [`finish_dressed_as`], untimed.
fn finished_as(
    memo: &TextureMemo,
    dataset: &str,
    tile: TileId,
    dressed: Dressed,
    bake_max_size: u32,
    provenance: Option<&tuile_planetary::Provenance>,
    finish: Finish,
) -> TileGeometry {
    let Dressed {
        content: mut decoded,
        night,
    } = dressed;
    // Before the layers are composed and gone: they are what a reference
    // into the tile store is made of.
    let refs = provenance.and_then(|p| refs_of(p, tile, &decoded, bake_max_size));
    let night = night_of(provenance, night);
    if tracing::enabled!(tracing::Level::DEBUG) && !decoded.imagery.is_empty() {
        let mut levels: Vec<u32> = decoded.imagery.iter().map(|l| l.coord.level).collect();
        levels.sort_unstable();
        levels.dedup();
        tracing::debug!(
            tile = tile.0,
            layers = decoded.imagery.len(),
            ?levels,
            "draped imagery before bake"
        );
    }
    // A drape the loader withheld names itself; nothing else can name it,
    // because its layers were never fetched and `drape_key` reads the layers.
    //
    // This is the demand side of `withheld_drape`'s contract. Ignoring it here
    // would give the tile a drape of zero, which the pack would store as "this
    // tile has no imagery" — real terrain, no picture, no error anywhere.
    let withheld = decoded.withheld_drape;
    let baked = withheld
        .map(|drape| TextureKey {
            tile,
            drape,
            texture_index: 0,
        })
        .or_else(|| drape_key(tile, &decoded, bake_max_size));
    if finish == Finish::Identity {
        // Named — its drape from its layers, its references from the record
        // of what was fetched — and that is all a pack by reference keeps.
        // The layers, the mesh and any texture go now rather than at the end
        // of the film: they are megabytes a tile, and nothing will read them.
        let origin_ecef = decoded.local_origin_ecef;
        // Its first mesh, held or shed: what a pack by reference records.
        let shape = decoded
            .meshes
            .first()
            .map(|m| tuile_core::content::ShedMesh::of(m, decoded.local_origin_ecef))
            .or_else(|| decoded.shed.first().copied())
            .map(|mesh| Shape {
                vertex_count: mesh.vertex_count,
                index_count: mesh.index_count,
                base_color_factor: mesh.base_color_factor,
            });
        decoded.shed.clear();
        decoded.imagery.clear();
        decoded.textures.clear();
        decoded.meshes.clear();
        return TileGeometry {
            tile,
            origin_ecef,
            content: decoded,
            baked,
            memoized: None,
            refs,
            shape,
            night,
        };
    }
    // A frame handed to a host renderer is drawn as given, with no stitch
    // between its tiles: the skirts that came apart from the surface
    // (`tuile_terrain::to_ground`) are hung back under it.
    tuile_terrain::hang_apart(&mut decoded);
    let memoized = baked.and_then(|key| memo.get(key));
    match &memoized {
        // The same tile under the same drape was baked and encoded by an
        // earlier frame: skip both. This is where the sixty seconds went — an
        // orbit re-selects nearly the same tiles every frame, and composing a
        // 2048² mosaic then PNG-encoding it, per tile, per frame, is the
        // whole cost of a frame the GPU draws in milliseconds.
        Some(_) => {
            decoded.imagery.clear();
            for mesh in &mut decoded.meshes {
                mesh.material.base_color_texture = Some(0);
            }
        }
        // Withheld: there is nothing to compose — the layers were never
        // fetched — but the material must still point at texture 0, because
        // that is where the drape the consumer holds will be bound.
        None if withheld.is_some() => {
            for mesh in &mut decoded.meshes {
                mesh.material.base_color_texture = Some(0);
            }
        }
        None => tuile_core::raster::bake_imagery(&mut decoded, bake_max_size),
    }
    // Composée, encodée, et la mosaïque brute s'en va — dans la foulée, pas à
    // la demande.
    //
    // C'est ce qui a tué deux cuissons à 20 km (19 septembre 2026, statut 137,
    // zéro frame). Une frame en vrac ne rend la main que lorsque TOUTES ses
    // tuiles sont résidentes, et une tuile fraîchement cuite gardait sa
    // mosaïque en RGBA brut : 2048², soit seize mébioctets, multipliés par le
    // nombre de tuiles de la frame. À 90 km la frame 1 en sélectionne 444 —
    // sept gibioctets, ça passait. À 20 km l'imagerie descend de deux niveaux
    // et la sélection enfle d'autant : le conteneur meurt avant la première
    // frame.
    //
    // Le PNG du même contenu pèse quelques mébioctets. Encoder tout de suite
    // échange donc du CPU — qu'on paie de toute façon, puisque CHAQUE tuile
    // d'une cuisson finit dans le pack — contre un facteur cinq à huit sur la
    // mémoire résidente.
    //
    // Et ça unifie les deux branches : sur un succès de mémo la tuile ne
    // portait déjà que son PNG, et c'est aussi la forme exacte que produit le
    // lecteur de pack (`packed.rs`). Une seule forme de tuile résidente, quelle
    // que soit sa provenance.
    let memoized = memoized.or_else(|| encode_baked(memo, dataset, tile, &mut decoded, baked));
    TileGeometry {
        tile,
        origin_ecef: decoded.local_origin_ecef,
        content: decoded,
        baked,
        memoized,
        refs,
        shape: None,
        night,
    }
}

/// Encodes the mosaic just baked into `decoded`, and removes it from the tile.
///
/// Returns `None` when there is nothing to encode — no baked drape, or no
/// texture where one was expected — and in that case the tile keeps whatever
/// it had, so a failure here costs sharpness, never ground.
///
/// An encode that fails is **not** an error either: the raw texture stays where
/// it is and [`Frame::texture_png`] will try again on demand, exactly as before
/// this existed. Losing a render over a PNG encoder would be a poor trade for
/// memory.
fn encode_baked(
    memo: &TextureMemo,
    dataset: &str,
    tile: TileId,
    decoded: &mut DecodedTileContent,
    baked: Option<TextureKey>,
) -> Option<Arc<EncodedTexture>> {
    let baked = baked?;
    let texture = decoded.textures.first()?;
    let rgba8 = texture.rgba8()?;
    let mut png = Vec::new();
    image::write_buffer_with_format(
        &mut std::io::Cursor::new(&mut png),
        rgba8,
        texture.width,
        texture.height,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .ok()?;
    let entry = Arc::new(EncodedTexture {
        uri: Frame::texture_uri(dataset, tile, 0, baked.drape),
        png,
    });
    memo.insert(baked, &entry);
    // The tile now carries its texture in encoded form only. The material keeps
    // pointing at index 0, which is what a memo hit leaves behind too — and
    // what `Frame::texture_png` resolves through `memoized`.
    decoded.textures.clear();
    for mesh in &mut decoded.meshes {
        mesh.material.base_color_texture = Some(0);
    }
    Some(entry)
}

/// The memo key for a tile's baked mosaic, or `None` when there is nothing to
/// bake.
///
/// The guard mirrors [`tuile_core::raster::bake_imagery`]'s own, plus one: the
/// tile must own no texture of its own, so the baked mosaic is unambiguously
/// texture 0 — which is what lets a memo hit stand in for content that was
/// never composed at all.
///
/// The ground's alone: a night drape is recorded apart ([`TileNight`]).
fn drape_key(tile: TileId, content: &DecodedTileContent, bake_max_size: u32) -> Option<TextureKey> {
    if content.imagery.is_empty()
        || !content.textures.is_empty()
        || content.meshes.iter().any(|m| m.uvs.is_none())
        || content.shed.iter().any(|m| !m.uvs)
    {
        return None;
    }
    // The same function the loader runs over the coords it is ABOUT to
    // request, and it has to be the same one: the loader withholds a drape by
    // recognising the identity this produces. Two implementations of one hash
    // would agree until the day one of them was edited.
    Some(TextureKey {
        tile,
        drape: tuile_core::raster::drape_identity(
            content.imagery.iter().map(|layer| layer.coord),
            bake_max_size,
        ),
        texture_index: 0,
    })
}
