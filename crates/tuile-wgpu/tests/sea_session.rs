// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The procedural sea end to end: a session over open water, through the
//! real server, the real traversal and budget, and a real pump on a GPU.
//! The host draws the sea: the budget orders the seas of the drapes the
//! watery tiles wear, the runtime answers each order at once, the pump
//! derives it, acknowledges its bytes and wears it; a hot device sheds
//! every sea, and a cool one brings them back.
//!
//! Hermetic: the loader answers at once from a generated surface, all
//! water, and a drape of one colour. Skips without a usable GPU adapter;
//! `TUILE_REQUIRE_GPU=1` turns the skip into a failure.

use crate::support;

use std::sync::Arc;

use glam::{DVec2, DVec3};

use support::{gpu, settle, whole_drape, Server};
use tuile_core::budget::{BudgetConfig, Bytes, LayerId, LayerReach, Thermal};
use tuile_core::content::{DecodedTexture, DrapeContent};
use tuile_core::geo::{geodetic_to_ecef, Geodetic};
use tuile_core::ground::WaterMask;
use tuile_core::protocol::{ClientMessage, GeometryStream};
use tuile_core::runtime::in_process_with;
use tuile_core::source::{DrapeReach, LoadError, Loaded, TileId, TileLoader, TileTree};
use tuile_core::traversal::{Config, ViewState};
use tuile_terrain::{fill_content, GeographicTilingScheme, LayerJson, TileCoord};
use tuile_wgpu::{ContentPump, GpuContext};

/// Deepest level the synthetic terrain and imagery serve.
const DEEPEST: u32 = 5;

/// A `layer.json` with every tile down to [`DEEPEST`].
fn everywhere() -> LayerJson {
    let ranges: Vec<String> = (0..=DEEPEST)
        .map(|level| {
            let (x, y) = (2u64 << level, 1u64 << level);
            format!(
                r#"[{{"startX":0,"startY":0,"endX":{},"endY":{}}}]"#,
                x - 1,
                y - 1
            )
        })
        .collect();
    let doc = format!(
        r#"{{"tilejson":"2.1.0","format":"quantized-mesh-1.0","scheme":"tms",
            "projection":"EPSG:4326","tiles":["{{z}}/{{x}}/{{y}}.terrain"],
            "bounds":[-180,-90,180,90],"available":[{}]}}"#,
        ranges.join(",")
    );
    LayerJson::from_slice(doc.as_bytes()).expect("layer.json")
}

/// The ocean: every tile a flat surface over its own rectangle, all
/// water, draped in one layer of deep blue.
struct Ocean;

fn rect_of(id: TileId) -> tuile_terrain::GeoRect {
    let (z, x, y) = id.terrain_coord();
    GeographicTilingScheme::default().tile_rect(TileCoord::new(z, x, y))
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl TileLoader for Ocean {
    async fn load(&self, id: TileId) -> Result<Loaded, LoadError> {
        let mut content = fill_content(&rect_of(id), [Some(0.0); 4], 0.0);
        content.water = Some(WaterMask::Uniform(WaterMask::WATER));
        Ok(Loaded::Content(content))
    }

    fn drapes(&self, id: TileId) -> Option<DrapeReach> {
        let r = rect_of(id);
        Some(DrapeReach {
            texel_l0_m: 78_271.5,
            rect: tuile_core::budget::GeoRect {
                west: r.west,
                south: r.south,
                east: r.east,
                north: r.north,
            },
            layers: vec![LayerReach {
                layer: LayerId(0),
                max_level: DEEPEST,
            }],
            substitutes: Vec::new(),
        })
    }

    async fn load_drape(
        &self,
        id: TileId,
        _layer: LayerId,
        level: u32,
    ) -> Result<DrapeContent, LoadError> {
        let pixels = [20u8, 60, 120, 255].repeat(64 * 64);
        let texture = DecodedTexture::from_rgba8(64, 64, pixels);
        Ok(whole_drape(id, level, texture))
    }
}

/// Looking straight down over the equator at `lon_deg`, low enough to
/// refine below the floor.
fn over(lon_deg: f64) -> ViewState {
    let ground = geodetic_to_ecef(Geodetic {
        lon: lon_deg.to_radians(),
        lat: 0.0,
        height: 0.0,
    });
    let up = ground.normalize();
    let eye = ground + up * 30_000.0;
    let screen_up = DVec3::Z.cross(up).normalize_or(DVec3::Y);
    ViewState::perspective(
        eye,
        -up,
        screen_up,
        DVec2::new(1024.0, 1024.0),
        45f64.to_radians(),
    )
}

/// How many tiles drawn wear a drape's sea.
fn wearing_seas(pump: &mut ContentPump, gpu: &GpuContext) -> usize {
    let (drawn, _) = pump.resolve(gpu);
    drawn
        .exact
        .iter()
        .filter(|t| t.sea_texture().is_some())
        .count()
}

/// **A host that draws the sea gets the seas of its watery tiles, derived
/// and worn, and a hot device sheds them**: the budget orders them, the
/// runtime answers, the pump derives them at their estimate; under
/// `Thermal::Serious` none is worn, and back at `Nominal` they are again.
#[test]
fn the_seas_of_a_watery_view_are_ordered_derived_worn_and_shed() {
    let Some(gpu) = gpu() else { return };
    let tree: Box<dyn TileTree> = tuile_planetary::terrain_tree(everywhere());
    let loader: Arc<dyn TileLoader> = Arc::new(Ocean);
    let mut budget = BudgetConfig::interactive(Bytes::mib(512));
    budget.pinned_level = Some(2);
    let (mut stream, server) =
        in_process_with(tree, loader, Config::default(), budget).expect("a valid budget");
    let mut server: Server = Box::pin(server.run());
    let view = over(-30.0);
    let origin = tuile_core::traversal::ViewStateParams::from(view).position;
    let mut pump = ContentPump::new(origin);
    pump.set_sea_drawn(&gpu, true);
    let mut settled = |pump: &mut ContentPump, stream: &mut _| {
        for _ in 0..4 {
            assert!(settle(&mut server, stream, pump, &gpu, &[view], origin));
        }
    };
    settled(&mut pump, &mut stream);
    assert!(pump.sea_bytes() > 0, "seas derived and acknowledged");
    assert!(wearing_seas(&mut pump, &gpu) > 0, "and worn");

    stream
        .send(ClientMessage::Thermal(Thermal::Serious))
        .expect("send");
    settled(&mut pump, &mut stream);
    assert_eq!(wearing_seas(&mut pump, &gpu), 0, "a hot device wears none");

    stream
        .send(ClientMessage::Thermal(Thermal::Nominal))
        .expect("send");
    settled(&mut pump, &mut stream);
    assert!(
        wearing_seas(&mut pump, &gpu) > 0,
        "a cool one wears them again"
    );
}
