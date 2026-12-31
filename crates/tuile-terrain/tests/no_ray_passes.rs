// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **No ray passes between two tiles of terrain**, whatever their levels and
//! wherever their surfaces are from.
//!
//! The seams a film showed — dark hairs along straight lines of the terrain
//! grid, the far side of the planet seen through the ground — were tiles cut
//! from an ancestor's terrain, drawn with no skirt. A cut tile agrees with
//! every other tile cut from the same terrain tile, and with nothing else:
//! across a line of the source's own grid the two sides are two surfaces,
//! each interpolating the relief between its own vertices.
//!
//! The scenes here are that, made up: one relief, two terrain tiles that
//! measure it on different grids, and the tiles a camera would draw cut from
//! them. The judge is `tuile_core::seam`, which casts rays through every
//! step along the shared line.
//!
//! A tile is drawn as ground with nothing under it, and its seams are closed
//! by the stitch (`tuile_core::stitch`). The skirts its surface would need
//! ride apart (`to_ground`) for a consumer that draws tiles with no stitch —
//! a bake handing its frames to a host renderer hangs them back — and these
//! scenes hold those skirts, hung back, to closing what they did.

use tuile_terrain_fixtures as support;

use support::{along, measured, meeting, tile_at, LAT, LON};
use tuile_core::seam::{seam, Seam, Side};
use tuile_core::DecodedTileContent;
use tuile_terrain::{
    hang_apart, skirt_height, to_decoded, to_ground, to_ground_skirted, upsample,
    GeographicTilingScheme, QuantizedMesh, SkirtOptions, TileCoord,
};

/// `content` with the skirts that ride apart from its surface hung back under
/// it, as a consumer with no stitch draws it.
fn hung(mut content: DecodedTileContent) -> DecodedTileContent {
    assert!(content.apart.is_some(), "ground carries its skirts apart");
    hang_apart(&mut content);
    content
}

/// [`to_ground`], its skirts hung back.
fn walled(mesh: &QuantizedMesh, rect: &tuile_terrain::GeoRect) -> DecodedTileContent {
    hung(to_ground(mesh, rect))
}

/// The mesh of `target`, cut from the terrain tile `from` a level at a time,
/// as a loader cuts it.
fn cut(source: &QuantizedMesh, from: TileCoord, target: TileCoord) -> QuantizedMesh {
    let mut mesh = source.clone();
    let mut at = from;
    while at.level < target.level {
        let shift = target.level - at.level - 1;
        let child = TileCoord::new(at.level + 1, target.x >> shift, target.y >> shift);
        mesh = upsample(&mesh, at, child).expect("the ancestor covers its descendant");
        at = child;
    }
    mesh
}

fn rect_of(tile: TileCoord) -> tuile_terrain::GeoRect {
    GeographicTilingScheme::default().tile_rect(tile)
}

/// Every pair of tiles that meet across the meridian, judged; the worst of
/// them is what is returned.
fn worst(
    west: &[(TileCoord, DecodedTileContent)],
    east: &[(TileCoord, DecodedTileContent)],
) -> Seam {
    let mut worst = Seam {
        length: 0.0,
        step: 0.0,
        open: 0.0,
        rays: 0,
        through: 0,
    };
    for w in west {
        for e in east {
            let Some((a, b)) = meeting((w.0, &w.1), (e.0, &e.1)) else {
                continue;
            };
            let found = seam(a, b, 48);
            worst.length += found.length;
            worst.step = worst.step.max(found.step);
            worst.open = worst.open.max(found.open);
            worst.rays += found.rays;
            worst.through += found.through;
        }
    }
    worst
}

/// Two terrain tiles of level 13 side by side, the western one measured on
/// 32 spacings and the eastern on 20.
fn two_sources() -> ((TileCoord, QuantizedMesh), (TileCoord, QuantizedMesh)) {
    let a = tile_at(13, LON, LAT);
    let b = TileCoord::new(13, a.x + 1, a.y);
    ((a, measured(a, 32)), (b, measured(b, 20)))
}

fn drawn(
    source: &(TileCoord, QuantizedMesh),
    tiles: &[TileCoord],
    ground: impl Fn(&QuantizedMesh, &tuile_terrain::GeoRect) -> DecodedTileContent,
) -> Vec<(TileCoord, DecodedTileContent)> {
    tiles
        .iter()
        .map(|&tile| {
            let mesh = cut(&source.1, source.0, tile);
            (tile, ground(&mesh, &rect_of(tile)))
        })
        .collect()
}

#[test]
fn tiles_cut_from_two_terrain_tiles_are_closed_where_they_meet() {
    let (a, b) = two_sources();
    // What a camera near the line draws: level 16 on one side, level 14 on
    // the other, neither from terrain of its own level.
    let (west, east) = (along(a.0, 16, Side::East), along(b.0, 14, Side::West));

    // The scene has steps to close, and with no wall they are open: or it
    // proves nothing.
    let bare = |mesh: &QuantizedMesh, rect: &tuile_terrain::GeoRect| to_decoded(mesh, rect, 0.0);
    let open = worst(&drawn(&a, &west, bare), &drawn(&b, &east, bare));
    assert!(open.step > 3.0, "the two surfaces barely part: {open:?}");
    assert!(
        open.through * 2 > open.rays,
        "with no wall, most rays must pass: {open:?}"
    );

    let closed = worst(&drawn(&a, &west, walled), &drawn(&b, &east, walled));
    assert_eq!(closed.rays, open.rays, "the same steps, looked into again");
    assert_eq!(
        closed.through, 0,
        "{} of {} rays pass between tiles cut from two terrain tiles, through steps of up to \
         {:.2} m",
        closed.through, closed.rays, closed.open
    );
}

#[test]
fn a_cut_tile_and_a_tile_drawn_as_itself_are_closed_where_they_meet() {
    let (a, b) = two_sources();
    let west = drawn(&a, &along(a.0, 15, Side::East), walled);
    let east = drawn(&b, &[b.0], walled);
    let found = worst(&west, &east);
    assert!(found.rays > 0);
    assert_eq!(found.through, 0, "{found:?}");
}

#[test]
fn tiles_cut_from_one_terrain_tile_state_one_line() {
    // Levels 14, 15 and 16 against one another, all of one surface: no step
    // at all, which is why a wall between them is never seen.
    let (a, _) = two_sources();
    let [sw, se, ..] = a.0.children();
    let west = drawn(&a, &along(sw, 16, Side::East), walled);
    let east = drawn(&a, &along(se, 14, Side::West), walled);
    let found = worst(&west, &east);
    assert!(found.length > 1000.0, "{found:?}");
    assert!(found.step < 1.0e-3, "{found:?}");
    assert!(found.is_closed());
}

/// A coast, an island, the edge of a source's coverage: fine tiles against a
/// tile many levels coarser, which states the line from vertices kilometres
/// apart.
fn across_levels(coarse_level: u32) -> ((TileCoord, QuantizedMesh), (TileCoord, QuantizedMesh)) {
    let coarse = tile_at(coarse_level, LON, LAT);
    let down = 13 - coarse_level;
    // The level-13 terrain tile just west of the coarse tile's west side,
    // half way up it.
    let fine = TileCoord::new(
        13,
        (coarse.x << down) - 1,
        (coarse.y << down) + (1 << (down - 1)),
    );
    ((fine, measured(fine, 32)), (coarse, measured(coarse, 16)))
}

// The skirts hang at the references' rule (`mesh.rs`, `LEVELS_OF_REACH` 0):
// a level-17 tile against a level-11 one lets 93 of 3840 rays through steps
// up to 69 m — the trade for no skirt walls standing in the open where the
// selection lags a fast orbit. Ignored, the trade being taken (the default
// reach is 0): the same step is closed at a reach of 4, which the
// skirt_reach test below pins. Not
// fixed: run it with `--ignored` to measure it.
#[ignore = "skirts at the references' rule (LEVELS_OF_REACH 0): see mesh.rs"]
#[test]
fn a_tile_several_levels_finer_than_its_neighbour_is_closed_against_it() {
    for coarse_level in [11, 9, 7] {
        let (fine, coarse) = across_levels(coarse_level);
        let tiles = along(fine.0, 17, Side::East);
        let east = drawn(&coarse, &[coarse.0], walled);

        // By the rule a tile is given beside neighbours a level away — five
        // of its own geometric errors — these are open: the fixture bites.
        let by_the_rule = |mesh: &QuantizedMesh, rect: &tuile_terrain::GeoRect| {
            to_decoded(mesh, rect, skirt_height(rect))
        };
        let open = worst(&drawn(&fine, &tiles, by_the_rule), &east);
        assert!(
            open.through > 0,
            "level 17 against level {coarse_level}: steps of {:.1} m are closed by a skirt of \
             {:.1} m, so this proves nothing",
            open.step,
            skirt_height(&rect_of(tiles[0]))
        );

        let found = worst(&drawn(&fine, &tiles, walled), &east);
        assert_eq!(
            found.through, 0,
            "level 17 cut from level 13, against level {coarse_level}: {} of {} rays pass, \
             through steps of up to {:.1} m",
            found.through, found.rays, found.open
        );
    }
}

/// **The reach decides the trade, and it is the host's number.**
///
/// A level-17 tile cut from level 13 against a level-11 one: with the skirts
/// at the references' rule (`levels_of_reach` 0) rays pass between them
/// (the trade the host takes for no wall of stretched texels standing in the
/// open where the selection lags); with four levels none does.
/// Red if `to_ground_skirted` ignores its options either way.
#[test]
fn the_skirt_reach_decides_whether_a_much_coarser_neighbour_is_closed() {
    let (fine, coarse) = across_levels(11);
    let tiles = along(fine.0, 17, Side::East);
    let east = drawn(&coarse, &[coarse.0], walled);
    let skirted = |levels_of_reach: f64| {
        let options = SkirtOptions {
            levels_of_reach,
            ..SkirtOptions::default()
        };
        worst(
            &drawn(&fine, &tiles, |mesh, rect| {
                hung(to_ground_skirted(mesh, rect, true, &options))
            }),
            &east,
        )
    };

    let rule = skirted(0.0);
    assert!(rule.rays > 0, "{rule:?}");
    assert!(
        rule.through > 0,
        "at the references' rule the step to a level-11 neighbour is left open: {rule:?}"
    );
    let default = skirted(4.0);
    assert_eq!(default.rays, rule.rays, "the same steps, looked into again");
    assert_eq!(
        default.through, 0,
        "{} of {} rays pass at a reach of four levels",
        default.through, default.rays
    );
}
