// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A part of a film rendered in a browser, by the renderer every host makes
//! a film with, on the page's WebGPU device, encoded by WebCodecs: a pack
//! made of arithmetic in the private file system goes in, an MP4 of every
//! frame comes out, and none of its pictures is black.
//!
//! What it does not say: anything of a pack that refers to a tile store's
//! tiles (this one carries its own), of a real GPU (CI's is drawn in
//! software), or of what the film looks like beyond its mean luma.

#![cfg(target_arch = "wasm32")]

use std::sync::Arc;

use glam::DVec3;
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};
use tuile_film::artifacts::Artifacts;
use tuile_film::{BakedView, Look};
use tuile_film_render::source::Cache;
use tuile_film_render::{Film, Order, Sources, Tone};
use tuile_film_web::chunks::OpfsChunks;
use tuile_film_web::kept::{path_of, OpfsKept};
use tuile_film_web::opfs::Opfs;
use tuile_film_web::part::{render_part, webgpu, Encoding};
use tuile_film_web::webcodecs::Video;
use tuile_mp4::film::read_track;
use tuile_pack::{BakedTile, PackWriter, Spill, TextureFormat};
use tuile_repository::Objects;
use wasm_bindgen_test::{console_log, wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

const FRAMES: u32 = 6;
const KEY: &str = "packs/arithmetic/1-6.tuilepack";

/// A directory of its own per run: an origin's files outlive the test.
fn under(what: &str) -> String {
    format!("tuile-film-web/{what}-{}", js_sys::Date::now())
}

/// A pack's payload held in memory: a page has no file to spill into.
struct InMemory(Vec<u8>);

impl Spill for InMemory {
    fn push(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.extend_from_slice(bytes);
        Ok(())
    }

    fn drain_into(self: Box<Self>, out: &mut dyn std::io::Write) -> std::io::Result<u64> {
        out.write_all(&self.0)?;
        Ok(self.0.len() as u64)
    }
}

/// One flat tile 1 km a side, a grey-brown PNG, under a camera 600 m up
/// looking down at it and drifting east: the tile fills every picture.
fn pack() -> Vec<u8> {
    let at = Geodetic {
        lon: 0.5f64.to_radians(),
        lat: 42.8f64.to_radians(),
        height: 0.0,
    };
    let centre = geodetic_to_ecef(at);
    let enu = enu_frame(at);
    let mut p = Vec::new();
    for (x, y) in [
        (-500.0, -500.0),
        (500.0, -500.0),
        (500.0, 500.0),
        (-500.0, 500.0),
    ] {
        let q = enu.x_axis * x + enu.y_axis * y;
        p.extend([q.x as f32, q.y as f32, q.z as f32]);
    }
    let up = enu.z_axis.as_vec3();
    let n: Vec<f32> = (0..4).flat_map(|_| [up.x, up.y, up.z]).collect();
    let uv = [0.0f32, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
    let idx = [0u32, 1, 2, 0, 2, 3];
    let le = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([120, 110, 90, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("png");
    let tile = BakedTile {
        id: 1,
        drape: 0,
        origin_ecef: centre.to_array(),
        positions: le(&p),
        normals: le(&n),
        uvs: le(&uv),
        indices: idx.iter().flat_map(|v| v.to_le_bytes()).collect(),
        vertex_count: 4,
        index_count: 6,
        base_color_factor: [1.0; 4],
        texture: Some(png),
        texture_format: TextureFormat::Png,
        refs: None,
    };
    let mut writer = PackWriter::with_spill(
        "arithmetic",
        centre.to_array(),
        Box::new(InMemory(Vec::new())),
    );
    for f in 1..=FRAMES {
        let eye: DVec3 = centre + enu.z_axis * 600.0 + enu.x_axis * f64::from(f);
        let view = BakedView {
            position: eye.to_array(),
            direction: (-enu.z_axis).to_array(),
            up: enu.y_axis.to_array(),
            viewport_px: [64.0, 48.0],
            fovy_rad: 0.8,
        };
        let mut open = writer.begin_frame(f, view);
        if !open.push_known(1, 0) {
            open.push(tile.clone());
        }
        open.end();
    }
    let mut bytes = Vec::new();
    writer.finish_into(&mut bytes).expect("finished");
    bytes
}

#[wasm_bindgen_test]
async fn a_part_is_rendered_and_encoded_in_the_page() {
    let under = under("part");
    let files = Opfs::open(&format!("{under}/runs")).await.expect("opened");
    files.put(KEY, pack()).await.expect("the pack put");
    // A tile store of no layer: the pack carries its tiles.
    files
        .put("catalog.json", br#"{"layers": []}"#.to_vec())
        .await
        .expect("the catalog put");
    let objects: Arc<dyn Objects> = Arc::new(files);
    let packs = OpfsChunks::open(&format!("{under}/chunks/packs"))
        .await
        .expect("chunks");
    let tiles = OpfsChunks::open(&format!("{under}/chunks/tiles"))
        .await
        .expect("chunks");
    let packs = Cache::with(objects.clone(), packs);
    let archives = Cache::with(objects.clone(), tiles);
    let kept = OpfsKept::open(&format!("{under}/kept"))
        .await
        .expect("kept");
    let sources = Sources::over(objects.clone(), objects, packs, archives, Arc::new(kept))
        .await
        .expect("sources");
    let film = Film::of(sources.packs.objects.as_ref(), &[KEY])
        .await
        .expect("film");

    let gpu = webgpu().await.expect("a WebGPU device");
    console_log!("drawn on {} ({:?})", gpu.info.name, gpu.info.backend);
    let order = Order {
        supersample: 1,
        tone: Tone::Off,
        look: Look::default(),
        ..Order::default()
    };
    let encoding = Encoding {
        video: Video::Av1,
        bits_per_second: 500_000.0,
        key_every: 60,
    };
    let rendered = render_part(gpu, &sources, &film, &order, encoding, &mut (), &mut ())
        .await
        .expect("rendered");

    assert_eq!(rendered.done.frames, FRAMES);
    assert!(rendered.done.tiles_from_pack > 0, "no tile drawn");
    let track = read_track(&mut std::io::Cursor::new(&rendered.mp4))
        .expect("read")
        .expect("a video track");
    assert_eq!(track.samples.len(), FRAMES as usize);
    assert!(track.samples[0].key, "a part starts on a key frame");
    assert_eq!(rendered.luma.len(), FRAMES as usize);
    for (frame, luma) in rendered.luma.iter().enumerate() {
        // Limited range: black is 16. The tile is a mid grey-brown.
        assert!(*luma > 40.0, "frame {}: mean luma {luma}, black", frame + 1);
    }
    console_log!(
        "{} frames of {}×{}, {} bytes, mean luma {:?}",
        rendered.done.frames,
        rendered.done.width,
        rendered.done.height,
        rendered.mp4.len(),
        rendered.luma
    );
}

/// A key the origin gives — an address, a path with empty names — is a path
/// the private file system takes, and two keys are never one path.
#[wasm_bindgen_test]
async fn a_key_is_kept_under_a_path_of_its_own() {
    assert_eq!(path_of("terrain/14/8/3"), "terrain/14/8/3");
    assert_eq!(path_of("https://a.b/c?x=1"), "https%3A/~/a.b/c%3Fx%3D1");
    assert_ne!(path_of("a/./b"), path_of("a/~./b"));
    assert_ne!(path_of("a//b"), path_of("a/~/b"));

    let kept = OpfsKept::open(&under("kept")).await.expect("kept");
    use tuile_core::storage::ContentStore;
    assert_eq!(kept.get("https://a.b/c?x=1").await, None);
    kept.put(
        "https://a.b/c?x=1",
        bytes::Bytes::from_static(b"tile"),
        None,
    )
    .await;
    assert_eq!(
        kept.get("https://a.b/c?x=1").await.as_deref(),
        Some(&b"tile"[..])
    );
}
