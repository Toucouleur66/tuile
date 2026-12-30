// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **The pump's revision moves when the picture may change, and only then.**
//!
//! A host that draws only when something changed reads
//! [`ContentPump::revision`]: equal at two frames, with the same camera, means
//! the same picture, so nothing is drawn. Two failures are possible and both
//! are tested here. A revision that stays still while a tile lands, leaves or
//! changes its texture leaves a stale picture on screen — the new ground is
//! never shown. A revision that moves on a still session, or for a tile loaded
//! ahead of the camera, draws the same picture again, which is the cost the host
//! was avoiding.

use super::support;

use support::{drape, exact, flat_drape, gpu, mesh, select, wearing, Scripted};
use tuile_core::budget::{FrameDeadline, LayerId, Micros, ResourceId, Underlay, UvTransform};
use tuile_core::content::DecodedTileContent;
use tuile_core::geo::{geodetic_to_ecef, Geodetic};
use tuile_core::protocol::ServerMessage;
use tuile_core::source::TileId;
use tuile_terrain::{fill_content, GeographicTilingScheme, TileCoord};
use tuile_wgpu::{ContentPump, GpuContext};

fn content(tile: TileId) -> DecodedTileContent {
    let (z, x, y) = tile.terrain_coord();
    let rect = GeographicTilingScheme::default().tile_rect(TileCoord::new(z, x, y));
    fill_content(&rect, [Some(0.0); 4], 0.0)
}

#[test]
fn the_revision_moves_with_what_is_drawn_and_holds_still_with_a_still_session() {
    let Some(gpu) = gpu() else { return };
    let tile = TileId::from_terrain(3, 4, 4);
    let other = TileId::from_terrain(3, 5, 4);
    let eye = geodetic_to_ecef(Geodetic {
        lon: 0.0,
        lat: 0.0,
        height: 1.0e6,
    });
    let mut pump = ContentPump::new(eye);
    let mut stream = Scripted::new([mesh(tile, 1, content(tile)), select(vec![exact(tile)], 1)]);
    pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
    let _ = pump.resolve(&gpu);
    let landed = pump.revision();
    assert!(landed > 0, "a tile landed and the revision did not move");

    // A still session: frames pumped and resolved, and the same selection
    // sent again, as the server does on every step — the same picture.
    for _ in 0..20 {
        pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
        let _ = pump.resolve(&gpu);
    }
    stream.inbox.push_back(select(vec![exact(tile)], 1));
    pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
    let _ = pump.resolve(&gpu);
    assert_eq!(
        pump.revision(),
        landed,
        "nothing changed, and the revision says the picture did"
    );

    // A tile delivered is not on screen, nor is one uploaded: only a draw set
    // puts it there.
    stream.inbox.push_back(mesh(other, 2, content(other)));
    pump.drain(&mut stream);
    assert_eq!(pump.revision(), landed, "a delivery is not a picture");
    pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
    assert!(pump.has(other), "it is on the GPU");
    assert_eq!(
        pump.revision(),
        landed,
        "what is not drawn is not a picture"
    );

    // Drawn: a new draw set.
    stream
        .inbox
        .push_back(select(vec![exact(tile), exact(other)], 2));
    pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
    let _ = pump.resolve(&gpu);
    let both = pump.revision();
    assert!(both > landed, "a new draw set did not move the revision");

    // A source hidden, and shown again.
    pump.hide_source(other.tag(), true);
    let hidden = pump.revision();
    assert!(hidden > both, "hiding a source did not move the revision");
    pump.hide_source(other.tag(), true);
    assert_eq!(pump.revision(), hidden, "hiding it twice is no change");
    pump.hide_source(other.tag(), false);
    let shown = pump.revision();
    assert!(shown > hidden);

    // Evicted: gone from the picture.
    stream.inbox.push_back(ServerMessage::Evict {
        resources: vec![ResourceId::Mesh(other)],
    });
    stream.inbox.push_back(select(vec![exact(tile)], 3));
    pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
    let _ = pump.resolve(&gpu);
    assert!(
        pump.revision() > shown,
        "an eviction did not move the revision"
    );

    // And still again.
    let settled = pump.revision();
    for _ in 0..5 {
        pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
        let _ = pump.resolve(&gpu);
    }
    assert_eq!(pump.revision(), settled);
}

const LEVEL: u32 = 3;
const WHITE: [u8; 3] = [255; 3];

fn tile() -> TileId {
    TileId::from_terrain(3, 4, 4)
}

/// Beside it.
fn other() -> TileId {
    TileId::from_terrain(3, 5, 4)
}

fn drape_of(tile: TileId, level: u32) -> ResourceId {
    ResourceId::drape(tile, LayerId(0), level)
}

fn dressed(tile: TileId, level: u32) -> tuile_core::budget::DrawItem {
    wearing(
        exact(tile),
        drape_of(tile, level),
        level,
        UvTransform::IDENTITY,
    )
}

fn step(pump: &mut ContentPump, stream: &mut Scripted, gpu: &GpuContext) {
    pump.pump(stream, gpu, FrameDeadline::UNBOUNDED);
}

/// A pump that draws one tile and the drape it wears.
fn drawing(gpu: &GpuContext) -> (ContentPump, Scripted) {
    let eye = geodetic_to_ecef(Geodetic {
        lon: 0.0,
        lat: 0.0,
        height: 1.0e6,
    });
    let mut pump = ContentPump::new(eye);
    let mut stream = Scripted::new([
        mesh(tile(), 1, content(tile())),
        drape(tile(), 1, flat_drape(gpu, tile(), LEVEL, WHITE)),
        select(vec![dressed(tile(), LEVEL)], 1),
    ]);
    step(&mut pump, &mut stream, gpu);
    let _ = pump.resolve(gpu);
    (pump, stream)
}

/// Loaded ahead of the camera and let go of again, beside a picture that stays.
#[test]
fn what_is_not_drawn_leaves_the_revision() {
    let Some(gpu) = gpu() else { return };
    let (mut pump, mut stream) = drawing(&gpu);
    let drawn = pump.revision();
    stream.inbox.extend([
        mesh(other(), 1, content(other())),
        drape(other(), 1, flat_drape(&gpu, other(), LEVEL, WHITE)),
    ]);
    step(&mut pump, &mut stream, &gpu);
    assert!(pump.has(other()) && pump.has_drape(drape_of(other(), LEVEL)));
    assert_eq!(pump.revision(), drawn, "uploaded, not drawn");

    stream.inbox.push_back(ServerMessage::Evict {
        resources: vec![drape_of(other(), LEVEL), ResourceId::Mesh(other())],
    });
    step(&mut pump, &mut stream, &gpu);
    assert!(!pump.has(other()) && !pump.has_drape(drape_of(other(), LEVEL)));
    assert_eq!(pump.revision(), drawn, "evicted, never drawn");
}

/// Under the same draw set.
#[test]
fn a_drawn_drape_delivered_again_moves_the_revision() {
    let Some(gpu) = gpu() else { return };
    let (mut pump, mut stream) = drawing(&gpu);
    let before = pump.revision();
    let again = flat_drape(&gpu, tile(), LEVEL, [0; 3]);
    stream.inbox.push_back(drape(tile(), 2, again));
    step(&mut pump, &mut stream, &gpu);
    assert!(pump.revision() > before);
}

#[test]
fn a_drape_under_a_fade_counts_as_drawn() {
    let Some(gpu) = gpu() else { return };
    let (mut pump, mut stream) = drawing(&gpu);
    let finer = LEVEL + 1;
    let mut fading = select(vec![dressed(tile(), finer)], 2);
    if let ServerMessage::Select { draw, .. } = &mut fading {
        draw.fade = Micros(250_000);
        draw.under = vec![Underlay {
            mesh: ResourceId::Mesh(tile()),
            layer: LayerId(0),
            resource: drape_of(tile(), LEVEL),
            level: LEVEL,
            uv: UvTransform::IDENTITY,
            sea: false,
            since: Micros(7),
            over: false,
            landed: false,
            ratio: 0.0,
        }];
    }
    stream.inbox.extend([
        drape(tile(), 1, flat_drape(&gpu, tile(), finer, WHITE)),
        fading,
    ]);
    step(&mut pump, &mut stream, &gpu);
    let _ = pump.resolve(&gpu);
    let before = pump.revision();
    let again = flat_drape(&gpu, tile(), LEVEL, [0; 3]);
    stream.inbox.push_back(drape(tile(), 2, again));
    step(&mut pump, &mut stream, &gpu);
    assert!(pump.revision() > before);
}

/// It is drawn from what is held, not from the draw set.
#[test]
fn with_a_backdrop_every_upload_moves_the_revision() {
    let Some(gpu) = gpu() else { return };
    let (mut pump, mut stream) = drawing(&gpu);
    pump.set_backdrop_level(Some(LEVEL));
    let before = pump.revision();
    stream.inbox.push_back(mesh(other(), 1, content(other())));
    step(&mut pump, &mut stream, &gpu);
    assert!(pump.revision() > before);
}

/// For a host that resolves without drawing, so that the memory comes back.
#[test]
fn resolve_lets_go_of_an_evicted_drape() {
    let Some(gpu) = gpu() else { return };
    let (mut pump, mut stream) = drawing(&gpu);
    let gone = drape_of(other(), LEVEL);
    stream.inbox.extend([
        mesh(other(), 1, content(other())),
        drape(other(), 1, flat_drape(&gpu, other(), LEVEL, WHITE)),
        select(vec![dressed(tile(), LEVEL), dressed(other(), LEVEL)], 2),
    ]);
    step(&mut pump, &mut stream, &gpu);
    let _ = pump.resolve(&gpu);
    assert!(pump.prepared(other()).expect("held").wears(gone));

    stream.inbox.extend([
        select(vec![dressed(tile(), LEVEL)], 3),
        ServerMessage::Evict {
            resources: vec![gone],
        },
    ]);
    step(&mut pump, &mut stream, &gpu);
    let _ = pump.resolve(&gpu);
    assert!(!pump.prepared(other()).expect("held").wears(gone));
}
