// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A part of a film rendered in a browser, by the renderer every host makes
//! a film with, on the page's WebGPU device, encoded by WebCodecs: a pack
//! made of arithmetic in the private file system goes in, an MP4 of every
//! frame comes out, and none of its pictures is black. The air, the
//! shadows and the night's depth a host asks of a page's film
//! (`film::look_of`) each change that picture.
//!
//! What it does not say: anything of a pack that refers to a tile store's
//! tiles (this one carries its own), of a real GPU (CI's is drawn in
//! software), or of what the film looks like beyond its mean luma.

#![cfg(target_arch = "wasm32")]

use std::sync::Arc;

use glam::DVec3;
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};
use tuile_film::artifacts::Artifacts;
use tuile_film::{BakedView, Look, Overlays, SceneFilm};
use tuile_film_render::source::Cache;
use tuile_film_render::{Film, Order, Sources, Tone};
use tuile_film_web::chunks::OpfsChunks;
use tuile_film_web::film::look_of;
use tuile_film_web::kept::{path_of, OpfsKept};
use tuile_film_web::opfs::Opfs;
use tuile_film_web::part::{render_part, webgpu, Encoding, Rendered};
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
    pack_of(false)
}

/// [`pack`], and with `caster` a white roof 150 m a side held 150 m over
/// the ground west of the picture's middle: under a low western sun, its
/// shadow falls east of it, on the ground in view.
fn pack_of(caster: bool) -> Vec<u8> {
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
    let roof = caster.then(|| {
        let mut p = Vec::new();
        for (x, y) in [
            (-225.0, -75.0),
            (-75.0, -75.0),
            (-75.0, 75.0),
            (-225.0, 75.0),
        ] {
            let q = enu.x_axis * x + enu.y_axis * y + enu.z_axis * 150.0;
            p.extend([q.x as f32, q.y as f32, q.z as f32]);
        }
        let mut white = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([230, 230, 230, 255]))
            .write_to(
                &mut std::io::Cursor::new(&mut white),
                image::ImageFormat::Png,
            )
            .expect("png");
        BakedTile {
            id: 2,
            positions: le(&p),
            texture: Some(white),
            ..tile.clone()
        }
    });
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
        for tile in std::iter::once(&tile).chain(roof.as_ref()) {
            if !open.push_known(tile.id, 0) {
                open.push(tile.clone());
            }
        }
        open.end();
    }
    let mut bytes = Vec::new();
    writer.finish_into(&mut bytes).expect("finished");
    bytes
}

const ENCODING: Encoding = Encoding {
    video: Video::Av1,
    bits_per_second: 500_000.0,
    key_every: 60,
};

/// `pack` rendered as `order` says, with `overlays`, in a directory of its
/// own.
async fn rendered(pack: Vec<u8>, order: &Order, overlays: &mut dyn Overlays) -> Rendered {
    let under = under("part");
    let files = Opfs::open(&format!("{under}/runs")).await.expect("opened");
    files.put(KEY, pack).await.expect("the pack put");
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
    render_part(gpu, &sources, &film, order, ENCODING, overlays, &mut ())
        .await
        .expect("rendered")
}

fn mean(luma: &[f32]) -> f32 {
    luma.iter().sum::<f32>() / luma.len().max(1) as f32
}

#[wasm_bindgen_test]
async fn a_part_is_rendered_and_encoded_in_the_page() {
    let order = Order {
        supersample: 1,
        tone: Tone::Off,
        look: Look::default(),
        ..Order::default()
    };
    let rendered = rendered(pack(), &order, &mut ()).await;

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

/// A dated scene over the pack's ground, at `at`: what lights its frames.
fn dated(at: &str) -> SceneFilm {
    let document = tuile_scene::from_yaml(&format!(
        "scene: 0\n\
         time: {{ at: \"{at}\", chapters: {{ end: 0.2 }} }}\n\
         camera: {{ then: [ {{ pose: {{ eye: {{ lon: 0.5, lat: 42.8, height_m: 600 }}, heading_deg: 0, pitch_deg: -60 }}, until: end }} ] }}\n"
    ))
    .expect("a scene");
    SceneFilm::of(&document, 30.0).expect("a film")
}

/// The pack rendered under the look a page's film is given for `film`,
/// as `film::start` orders it: lit by each frame's instant.
async fn lit(caster: bool, film: &SceneFilm, look: Look) -> f32 {
    let order = Order {
        supersample: 1,
        tone: Tone::Off,
        look,
        clock: film.instant(1).map(|start_utc| tuile_tape::Clock {
            start_utc,
            seconds_per_frame: 0.0,
        }),
        ..Order::default()
    };
    let mut overlays = film.overlays(look);
    let luma = mean(&rendered(pack_of(caster), &order, &mut overlays).await.luma);
    console_log!(
        "air {} shadow {} night {} ev: mean luma {luma}",
        look.atmosphere.is_some(),
        look.shadow,
        look.camera.night_depth_ev
    );
    luma
}

/// What a host asks of a page's film — the physical air, the relief's
/// shadows, the night's depth — is in its look, and each changes the
/// picture: the air over the plain look, the roof's shadow over the air
/// alone, a shallower night over a deeper one at dusk.
#[wasm_bindgen_test]
#[ignore = "never ends on the CI browser's software GPU: the frame under the air outlasts the driver's wait"]
async fn the_air_the_shadows_and_the_night_a_host_asks_change_the_picture() {
    // Late afternoon in June: the sun low in the west.
    let afternoon = dated("2026-06-21T16:58:00Z");
    let plain = look_of(&afternoon, false, None, None).expect("a look");
    assert!(plain.atmosphere.is_none(), "the scene asks for no air");
    let air = look_of(&afternoon, true, None, None).expect("a look");
    assert!(air.atmosphere.is_some());
    // The tuning's night depth, before `air` names a luma.
    let tuned_night = air.camera.night_depth_ev;
    let shadowed = look_of(&afternoon, true, Some(2.0), None).expect("a look");
    assert_eq!(shadowed.shadow, 1.0, "held to all of the sun");

    let (plain, air, shadowed) = (
        lit(true, &afternoon, plain).await,
        lit(true, &afternoon, air).await,
        lit(true, &afternoon, shadowed).await,
    );
    assert!((air - plain).abs() > 1.0, "the air: {plain} → {air}");
    assert!(
        shadowed < air - 0.5,
        "the roof's shadow: {air} → {shadowed}"
    );

    // Dusk: the sun some degrees under the horizon, a dim light.
    let dusk = dated("2026-06-21T20:20:00Z");
    let shallow = look_of(&dusk, true, None, Some(1.0)).expect("a look");
    let deep = look_of(&dusk, true, None, Some(8.0)).expect("a look");
    assert_eq!(
        (shallow.camera.night_depth_ev, deep.camera.night_depth_ev),
        (1.0, 8.0)
    );
    let nothing = look_of(&dusk, true, None, Some(-1.0)).expect("a look");
    assert_eq!(
        nothing.camera.night_depth_ev, tuned_night,
        "no depth of none: the tuning's"
    );
    let (shallow, deep) = (
        lit(false, &dusk, shallow).await,
        lit(false, &dusk, deep).await,
    );
    assert!(
        shallow > deep + 0.5,
        "the night's depth: {shallow} → {deep}"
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
