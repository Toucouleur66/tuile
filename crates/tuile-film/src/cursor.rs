// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

use std::collections::HashSet;

use tuile_pack::{fb, BakedView, Pack, PackError};

/// A tile's identity across frames: the same key the bake deduplicates on.
///
/// The drape is part of it on purpose. The same mesh under a sharper mosaic is
/// a different tile to draw, and keying on the id alone would keep the blurry
/// texture on screen for the rest of the film.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    pub id: u64,
    pub drape: u64,
}

impl TileKey {
    pub fn of(tile: &fb::Tile<'_>) -> Self {
        Self {
            id: tile.id(),
            drape: tile.drape(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FilmError {
    #[error(transparent)]
    Pack(#[from] PackError),
    #[error("frame {frame} is outside the pack's {first}..={last}")]
    OutOfRange { frame: u32, first: u32, last: u32 },
    #[error("imagery {level}/{x}/{y} is of a substitute the pack names no store layer for")]
    NoSubstituteLayer { level: u8, x: u32, y: u32 },
}

/// What changes between the previous frame and this one.
///
/// A renderer applies it in this order: create every `enter`, draw `selection`,
/// then release every `leave`. Releasing first would be cheaper on memory and
/// is the one order that can leave a frame without its ground.
pub struct FrameDiff<'a> {
    pub frame: u32,
    pub view: BakedView,
    /// Tiles this frame draws that the previous frame did not.
    pub enter: Vec<fb::Tile<'a>>,
    /// Tiles the previous frame drew that this one does not.
    pub leave: Vec<TileKey>,
    /// Everything this frame draws, in the order the bake recorded it.
    pub selection: Vec<TileKey>,
}

/// Walks a pack forward from any frame, one diff at a time.
///
/// Starting mid-film is the normal case, not an edge: each worker of a
/// parallel render owns a slice, and its first diff simply enters everything.
///
/// It holds no reference to the pack, only what was resident, so its owner can
/// hold the pack's bytes alongside it and lend them per frame.
pub struct Cursor {
    next: u32,
    last: u32,
    resident: HashSet<TileKey>,
}

impl Cursor {
    /// A cursor over `first..=last`, which must lie inside the pack's range.
    pub fn new(pack: &Pack<'_>, first: u32, last: u32) -> Result<Self, FilmError> {
        let (lo, hi) = pack.frame_range();
        for frame in [first, last] {
            if frame < lo || frame > hi {
                return Err(FilmError::OutOfRange {
                    frame,
                    first: lo,
                    last: hi,
                });
            }
        }
        Ok(Self {
            next: first,
            last,
            resident: HashSet::new(),
        })
    }

    /// Tiles currently resident, i.e. drawn by the last frame returned.
    pub fn resident(&self) -> usize {
        self.resident.len()
    }

    /// Frames left in the range.
    pub fn remaining(&self) -> u32 {
        (self.last + 1).saturating_sub(self.next)
    }

    /// The next frame's diff, or `None` past the end of the range. `pack`
    /// must be the pack the cursor was made for.
    pub fn advance<'a>(&mut self, pack: &Pack<'a>) -> Option<Result<FrameDiff<'a>, FilmError>> {
        if self.next > self.last {
            return None;
        }
        let frame = self.next;
        self.next += 1;
        Some(self.diff(pack, frame))
    }

    fn diff<'a>(&mut self, pack: &Pack<'a>, frame: u32) -> Result<FrameDiff<'a>, FilmError> {
        let view = pack.view_of(frame)?;
        let tiles = pack.frame(frame)?;
        let mut now = HashSet::with_capacity(tiles.len());
        let mut enter = Vec::new();
        let mut selection = Vec::with_capacity(tiles.len());
        for tile in tiles {
            let key = TileKey::of(&tile);
            if !now.insert(key) {
                continue;
            }
            selection.push(key);
            if !self.resident.contains(&key) {
                enter.push(tile);
            }
        }
        let mut leave: Vec<TileKey> = self.resident.difference(&now).copied().collect();
        leave.sort_unstable();
        self.resident = now;
        Ok(FrameDiff {
            frame,
            view,
            enter,
            leave,
            selection,
        })
    }
}

/// A tile of the store, by level, column and row.
pub type StoreAt = (u8, u32, u32);

/// The store's tiles the frames `first..=last` of a pack read: every terrain
/// tile and every imagery tile their entering tiles refer to, each once.
/// Empty for a pack that carries its tiles.
///
/// What a renderer asks the store for before its first frame, so that the
/// archives those tiles lie in are fetched once, ahead, and no frame waits
/// on a network.
pub fn referred(
    pack: &Pack<'_>,
    first: u32,
    last: u32,
) -> Result<
    (
        std::collections::BTreeSet<StoreAt>,
        std::collections::BTreeSet<StoreAt>,
    ),
    FilmError,
> {
    let mut cursor = Cursor::new(pack, first, last)?;
    let (mut terrain, mut imagery) = (
        std::collections::BTreeSet::new(),
        std::collections::BTreeSet::new(),
    );
    while let Some(diff) = cursor.advance(pack) {
        for tile in &diff?.enter {
            let Some(refs) = tuile_pack::refs_of(tile) else {
                continue;
            };
            terrain.insert((refs.terrain.level, refs.terrain.x, refs.terrain.y));
            for placed in &refs.imagery {
                imagery.insert((placed.tile.level, placed.tile.x, placed.tile.y));
            }
        }
    }
    Ok((terrain, imagery))
}

/// A layer of the store, and tiles of it.
pub type LayerTiles = (String, Vec<StoreAt>);

/// The tiles [`referred`] gives, by the store layer each is read from and
/// at its level there: the terrain's layer first, then the imagery's, then
/// each substitute's in the pack's order — a layer only when a tile is
/// read from it. `None` for a pack that carries its tiles; an imagery tile
/// of a substitute the pack names no layer for is refused.
pub fn by_layer(
    pack: &Pack<'_>,
    terrain: impl IntoIterator<Item = StoreAt>,
    imagery: impl IntoIterator<Item = StoreAt>,
) -> Result<Option<Vec<LayerTiles>>, FilmError> {
    let Some((terrain_layer, imagery_layer)) = pack.store_layers() else {
        return Ok(None);
    };
    let mut layers: Vec<LayerTiles> = std::iter::once(terrain_layer)
        .chain(std::iter::once(imagery_layer))
        .chain(pack.substitute_layers())
        .map(|layer| (layer.to_string(), Vec::new()))
        .collect();
    layers[0].1.extend(terrain);
    for (level, x, y) in imagery {
        let index = tuile_pack::StoreTile {
            level,
            x,
            y,
            digest: 0,
        }
        .substitute_index()
        .map_or(1, |i| i + 2);
        let store_level =
            level & !(tuile_pack::StoreTile::SUBSTITUTE | tuile_pack::StoreTile::SUBSTITUTE_INDEX);
        layers
            .get_mut(index)
            .ok_or(FilmError::NoSubstituteLayer { level, x, y })?
            .1
            .push((store_level, x, y));
    }
    // The imagery's own layer stays, read or not, where it always was.
    let mut index = 0;
    layers.retain(|(_, tiles)| {
        index += 1;
        index <= 2 || !tiles.is_empty()
    });
    Ok(Some(layers))
}

/// The store tiles a whole pack reads, by layer — its terrain layer first,
/// its imagery layer second — each once: what an extract of the pack's
/// tiles asks the store for. `None` for a pack that carries its tiles.
pub fn store_tiles(pack: &Pack<'_>) -> Result<Option<Vec<LayerTiles>>, FilmError> {
    if pack.store_layers().is_none() {
        return Ok(None);
    }
    let (first, last) = pack.frame_range();
    let (terrain, imagery) = referred(pack, first, last)?;
    by_layer(pack, terrain, imagery)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tuile_pack::{BakedTile, PackWriter, TextureFormat};

    pub(crate) fn tile(id: u64, drape: u64) -> BakedTile {
        let positions: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let normals: Vec<u8> = [0.0f32, 0.0, 1.0]
            .repeat(3)
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let uvs: Vec<u8> = [0.0f32, 0.0, 1.0, 0.0, 0.0, 1.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        BakedTile {
            id,
            drape,
            origin_ecef: [6_378_137.0, 0.0, 0.0],
            positions,
            normals,
            uvs,
            indices: [0u32, 1, 2].iter().flat_map(|v| v.to_le_bytes()).collect(),
            vertex_count: 3,
            index_count: 3,
            base_color_factor: [1.0; 4],
            texture: None,
            texture_format: TextureFormat::None,
            refs: None,
        }
    }

    pub(crate) fn view(x: f64) -> BakedView {
        BakedView {
            position: [x, 0.0, 0.0],
            direction: [-1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            viewport_px: [640.0, 480.0],
            fovy_rad: 1.0,
        }
    }

    /// Frames 10..=12: {a, b}, {b, c}, {b, c'} where c' is c re-draped.
    pub(crate) fn three_frames() -> Vec<u8> {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut w = PackWriter::new("scene", [6_378_137.0, 0.0, 0.0], dir.path().join("blob"))
            .expect("writer");
        w.frame(10, view(6_379_000.0), [tile(1, 0), tile(2, 0)]);
        w.frame(11, view(6_378_900.0), [tile(2, 0), tile(3, 0)]);
        w.frame(12, view(6_378_800.0), [tile(2, 0), tile(3, 7)]);
        let path = dir.path().join("film.tuilepack");
        w.finish_to(&path).expect("finish");
        std::fs::read(path).expect("read")
    }

    #[test]
    fn a_pack_by_reference_says_every_store_tile_its_frames_read_each_once() {
        use tuile_pack::{Content, ImageryPlacement, StoreTile, TileRefs};
        let at = |level, x, y| StoreTile {
            level,
            x,
            y,
            digest: 0,
        };
        let referring = |id, terrain: StoreTile, imagery: &[StoreTile]| BakedTile {
            refs: Some(TileRefs {
                terrain,
                skirt_height: 0.0,
                imagery: imagery
                    .iter()
                    .map(|t| ImageryPlacement {
                        tile: *t,
                        coverage: [0.0, 0.0, 1.0, 1.0],
                        translation: [0.0; 2],
                        scale: [1.0; 2],
                    })
                    .collect(),
                composed_side: 256,
            }),
            ..tile(id, 0)
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut w = PackWriter::new("scene", [6_378_137.0, 0.0, 0.0], dir.path().join("blob"))
            .expect("writer")
            .with_content(Content::References, "asset-1", "asset-2");
        let (a, b) = (
            referring(1, at(12, 1, 2), &[at(15, 10, 20), at(15, 11, 20)]),
            referring(2, at(12, 1, 3), &[at(15, 11, 20)]),
        );
        w.frame(1, view(6_379_000.0), [a.clone()]);
        w.frame(2, view(6_378_900.0), [a, b]);
        let path = dir.path().join("film.tuilepack");
        w.finish_to(&path).expect("finish");
        let bytes = std::fs::read(path).expect("read");
        let pack = Pack::open(&bytes).expect("open");
        let layers = store_tiles(&pack).expect("read").expect("by reference");
        assert_eq!(
            layers,
            [
                ("asset-1".to_string(), vec![(12, 1, 2), (12, 1, 3)]),
                ("asset-2".to_string(), vec![(15, 10, 20), (15, 11, 20)]),
            ]
        );
        assert!(store_tiles(&Pack::open(&three_frames()).expect("open"))
            .expect("read")
            .is_none());
    }

    /// **A substitute's tiles are read from its own layer**, at their level
    /// there, each substitute's from the layer the pack names for it; and
    /// a tile of a substitute the pack names no layer for is refused, not
    /// read from the imagery's.
    #[test]
    fn a_substitutes_tiles_are_said_under_its_own_layer() {
        use tuile_pack::{Content, StoreTile};
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("film.tuilepack");
        let mut w = PackWriter::new("scene", [6_378_137.0, 0.0, 0.0], dir.path().join("blob"))
            .expect("writer")
            .with_content(Content::Both, "asset-1", "asset-2")
            .with_substitute_layers(&["far-0".into(), "far-1".into()]);
        w.frame(1, view(6_379_000.0), [tile(1, 0)]);
        w.finish_to(&path).expect("finish");
        let bytes = std::fs::read(path).expect("read");
        let pack = Pack::open(&bytes).expect("open");
        let (first, second) = (
            StoreTile::substitute_level(9, 0),
            StoreTile::substitute_level(7, 1),
        );
        let layers = by_layer(
            &pack,
            [(12, 1, 2)],
            [(15, 10, 20), (first, 3, 4), (second, 5, 6), (first, 3, 5)],
        )
        .expect("read")
        .expect("by reference");
        assert_eq!(
            layers,
            [
                ("asset-1".to_string(), vec![(12, 1, 2)]),
                ("asset-2".to_string(), vec![(15, 10, 20)]),
                ("far-0".to_string(), vec![(9, 3, 4), (9, 3, 5)]),
                ("far-1".to_string(), vec![(7, 5, 6)]),
            ]
        );
        // Unread, a substitute's layer is not asked; the imagery's always is.
        let layers = by_layer(&pack, [(12, 1, 2)], [(second, 5, 6)])
            .expect("read")
            .expect("by reference");
        let names: Vec<&str> = layers.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(names, ["asset-1", "asset-2", "far-1"]);
        let third = StoreTile::substitute_level(7, 2);
        assert!(matches!(
            by_layer(&pack, [], [(third, 5, 6)]),
            Err(FilmError::NoSubstituteLayer { x: 5, y: 6, .. })
        ));
    }

    fn key(id: u64, drape: u64) -> TileKey {
        TileKey { id, drape }
    }

    #[test]
    fn diffs_enter_and_leave() {
        let bytes = three_frames();
        let pack = Pack::open(&bytes).expect("open");
        let mut c = Cursor::new(&pack, 10, 12).expect("cursor");

        let f = c.advance(&pack).expect("10").expect("ok");
        assert_eq!(f.frame, 10);
        assert_eq!(
            f.enter.iter().map(TileKey::of).collect::<Vec<_>>(),
            [key(1, 0), key(2, 0)]
        );
        assert!(f.leave.is_empty());

        let f = c.advance(&pack).expect("11").expect("ok");
        assert_eq!(
            f.enter.iter().map(TileKey::of).collect::<Vec<_>>(),
            [key(3, 0)]
        );
        assert_eq!(f.leave, [key(1, 0)]);
        assert_eq!(f.selection, [key(2, 0), key(3, 0)]);

        // A new drape over the same mesh is a new tile, and the old one leaves.
        let f = c.advance(&pack).expect("12").expect("ok");
        assert_eq!(
            f.enter.iter().map(TileKey::of).collect::<Vec<_>>(),
            [key(3, 7)]
        );
        assert_eq!(f.leave, [key(3, 0)]);
        assert_eq!(c.resident(), 2);

        assert!(c.advance(&pack).is_none());
    }

    #[test]
    fn a_slice_starting_mid_film_enters_everything() {
        let bytes = three_frames();
        let pack = Pack::open(&bytes).expect("open");
        let mut c = Cursor::new(&pack, 11, 11).expect("cursor");
        let f = c.advance(&pack).expect("11").expect("ok");
        assert_eq!(f.enter.len(), 2);
        assert!(f.leave.is_empty());
        assert!(c.advance(&pack).is_none());
    }

    #[test]
    fn a_range_outside_the_pack_is_refused() {
        let bytes = three_frames();
        let pack = Pack::open(&bytes).expect("open");
        assert!(matches!(
            Cursor::new(&pack, 9, 12),
            Err(FilmError::OutOfRange { frame: 9, .. })
        ));
    }
}
