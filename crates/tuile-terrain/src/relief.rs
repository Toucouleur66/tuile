// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The heights of a terrain source under given places, at a stated level.
//!
//! What is read is the source's, not what a renderer has loaded: two hosts
//! that ask one source for the same places at the same level are given the
//! same heights, whatever each has drawn so far.

use std::collections::BTreeMap;

use futures_util::stream::{self, StreamExt, TryStreamExt};

use crate::decode::decode;
use crate::source::{TerrainSource, TerrainSourceError};
use crate::tiling::{GeographicTilingScheme, TileCoord};

/// Tiles asked of the source at once.
const AT_ONCE: usize = 16;

/// Metres above the ellipsoid under each of `places` (longitude and
/// latitude, degrees), from the tiles of `level`, or of the deepest level
/// the source has over the place. `None` where it has no ground at all.
///
/// A failure of the source is an error, never a missing height: only its
/// own statement that a tile does not exist sends the place to the tile
/// above it.
pub async fn heights_at(
    source: &dyn TerrainSource,
    level: u32,
    places: &[[f64; 2]],
) -> Result<Vec<Option<f64>>, TerrainSourceError> {
    let mut heights = vec![None; places.len()];
    let mut wanted: BTreeMap<(u64, u64), Vec<usize>> = BTreeMap::new();
    for (i, at) in places.iter().enumerate() {
        wanted.entry(tile_over(level, *at)).or_default().push(i);
    }
    for level in (0..=level).rev() {
        let read: Vec<Vec<(usize, Option<f64>)>> = stream::iter(std::mem::take(&mut wanted))
            .map(|((x, y), here)| under(source, TileCoord::new(level, x, y), here, places))
            .buffered(AT_ONCE)
            .try_collect()
            .await?;
        for (i, height) in read.into_iter().flatten() {
            match height {
                Some(height) => heights[i] = Some(height),
                None if level > 0 => wanted
                    .entry(tile_over(level - 1, places[i]))
                    .or_default()
                    .push(i),
                None => {}
            }
        }
        if wanted.is_empty() {
            break;
        }
    }
    Ok(heights)
}

/// The heights tile `coord` gives the places `here`: none of them when the
/// source has no such tile.
async fn under(
    source: &dyn TerrainSource,
    coord: TileCoord,
    here: Vec<usize>,
    places: &[[f64; 2]],
) -> Result<Vec<(usize, Option<f64>)>, TerrainSourceError> {
    let bytes = match source.fetch_tile(coord).await {
        Ok(fetched) => fetched.value,
        Err(e) if e.is_absence() => return Ok(here.into_iter().map(|i| (i, None)).collect()),
        Err(e) => return Err(e),
    };
    let mesh = decode(&bytes).map_err(|e| {
        TerrainSourceError::failed(format!(
            "terrain tile {}/{}/{}: {e}",
            coord.level, coord.x, coord.y
        ))
    })?;
    let rect = GeographicTilingScheme::default().tile_rect(coord);
    Ok(here
        .into_iter()
        .map(|i| {
            let [lon, lat] = places[i].map(f64::to_radians);
            let u = ((lon - rect.west) / rect.width()).clamp(0.0, 1.0);
            let v = ((lat - rect.south) / rect.height()).clamp(0.0, 1.0);
            (i, mesh.height_at_uv(u, v))
        })
        .collect())
}

/// The tile of `level` over a place, west and south edges its own.
fn tile_over(level: u32, [lon, lat]: [f64; 2]) -> (u64, u64) {
    let scheme = GeographicTilingScheme::default();
    let along = |share: f64, tiles: u64| ((share * tiles as f64).max(0.0) as u64).min(tiles - 1);
    (
        along((lon + 180.0) / 360.0, scheme.tiles_x(level)),
        along((lat + 90.0) / 180.0, scheme.tiles_y(level)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heightfield::{HeightfieldSource, Heights, Outside};
    use crate::tiling::GeoRect;
    use std::sync::Mutex;
    use tuile_core::fetch::Fetched;

    /// A plane: 1000 m at 6°, 45°, rising 2000 m a degree eastward and
    /// 1000 m northward.
    struct Slope;
    impl Heights for Slope {
        fn height(&self, lon: f64, lat: f64) -> f64 {
            1000.0 + 2000.0 * (lon - 6.0) + 1000.0 * (lat - 45.0)
        }
        fn footprint(&self) -> GeoRect {
            GeoRect::from_degrees(6.0, 45.0, 6.5, 45.5)
        }
    }

    /// The slope's tiles, counting what is asked, and failing where told.
    struct Asked {
        inner: HeightfieldSource<Slope>,
        asked: Mutex<Vec<TileCoord>>,
        torn: bool,
    }

    #[async_trait::async_trait]
    impl TerrainSource for Asked {
        async fn fetch_tile(
            &self,
            coord: TileCoord,
        ) -> Result<Fetched<Vec<u8>>, TerrainSourceError> {
            self.asked.lock().unwrap().push(coord);
            if self.torn {
                return Err(TerrainSourceError::failed("torn"));
            }
            self.inner.fetch_tile(coord).await
        }
    }

    fn source(max_level: u32, torn: bool) -> Asked {
        Asked {
            inner: HeightfieldSource {
                outside: Outside::NoSuchTile,
                ..HeightfieldSource::new(Slope, max_level)
            },
            asked: Mutex::new(Vec::new()),
            torn,
        }
    }

    fn read(source: &Asked, level: u32, places: &[[f64; 2]]) -> Vec<Option<f64>> {
        futures_executor::block_on(heights_at(source, level, places)).expect("read")
    }

    const PLACES: [[f64; 2]; 4] = [[6.05, 45.05], [6.051, 45.05], [6.3, 45.2], [6.4, 45.4]];

    /// The heights are the relief's, each tile asked once.
    #[test]
    fn heights_are_the_sources_at_the_stated_level() {
        let source = source(13, false);
        for (height, [lon, lat]) in read(&source, 12, &PLACES).into_iter().zip(PLACES) {
            let off = (height.expect("ground") - Slope.height(lon, lat)).abs();
            assert!(off < 0.1, "{off} m at {lon}, {lat}");
        }
        let mut asked = source.asked.into_inner().unwrap();
        assert!(asked.iter().all(|c| c.level == 12), "{asked:?}");
        let all = asked.len();
        asked.sort_by_key(|c| (c.x, c.y));
        asked.dedup();
        assert_eq!(asked.len(), all, "a tile asked twice");
    }

    /// Where the source stops short of the level, the deepest it has; where
    /// it has nothing, nothing.
    #[test]
    fn the_deepest_level_there_is_answers_for_a_deeper_one() {
        let source = source(9, false);
        // The other hemisphere: the relief's level-0 tile is a whole
        // hemisphere, so a place anywhere in the eastern one has ground.
        let places = [PLACES[0], [-120.0, -30.0]];
        let heights = read(&source, 11, &places);
        let off = (heights[0].expect("ground") - Slope.height(6.05, 45.05)).abs();
        assert!(off < 1.0, "{off} m");
        assert_eq!(heights[1], None);
    }

    /// A source that fails is not a source without ground.
    #[test]
    fn a_failure_is_not_an_absence() {
        let source = source(12, true);
        let e = futures_executor::block_on(heights_at(&source, 12, &PLACES)).unwrap_err();
        assert!(!e.is_absence());
    }
}
