// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A page's film made on workers: `film::start` cuts a scene's film into
//! packs and parts, bakes each pack on a bake worker and renders each part
//! on a render worker — two at once, as many as the host states — every worker running this very test
//! module, equipped by it with a made-up relief; the page joins the parts
//! into one MP4 of every frame. Asked for previews, each render worker
//! hands the page a picture of what it draws, at most one per interval;
//! not asked, none is made.
//!
//! A film left as a page that goes away leaves it (`Running::leave`) and
//! started again under its name resumes from its history in IndexedDB: it
//! renders only what was left, and its film is every frame.
//!
//! What it does not say: anything of imagery (the relief has none here), of
//! what the pictures look like (`part.rs` reads their luma), of a worker
//! whose GPU gives out (the crew's arithmetic is `crew`'s tests), or of a
//! real GPU (CI's is drawn in software).

#![cfg(target_arch = "wasm32")]

#[allow(dead_code)]
use tuile_terrain_fixtures as support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use support::{encoded, measured, LAT, LON};
use tuile_core::fetch::Fetched;
use tuile_film::artifacts::{Artifacts, Keys};
use tuile_film::parts::Stretch;
use tuile_film::Hosted;
use tuile_film_web::crew::{Count, Machine};
use tuile_film_web::film::{start, Cut, Ground, Job, Progress};
use tuile_film_web::opfs::Opfs;
use tuile_film_web::part::{Encoding, Preview};
use tuile_film_web::webcodecs::Video;
use tuile_film_web::work::{serve, Equipment, Workers};
use tuile_mp4::film::read_track;
use tuile_terrain::{LayerJson, TerrainSource, TerrainSourceError, TileCoord};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::{console_log, wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

const FRAMES: u32 = 12;
/// The finest terrain the made-up source has.
const DEEPEST: u32 = 14;
const GB: u64 = 1 << 30;
/// Two render workers and one bake worker.
const TWO: Count = Count {
    renders: 2,
    bakes: 1,
};

struct Relief;

#[async_trait::async_trait(?Send)]
impl TerrainSource for Relief {
    async fn fetch_tile(&self, coord: TileCoord) -> Result<Fetched<Vec<u8>>, TerrainSourceError> {
        if coord.level > DEEPEST {
            return Err(TerrainSourceError::no_such_tile(format!("{coord:?}")));
        }
        Ok(Fetched::undated(encoded(&measured(coord, 16))))
    }
}

/// A made-up relief, and no imagery.
struct MadeUp;

#[async_trait::async_trait(?Send)]
impl tuile_planetary::Sources for MadeUp {
    async fn terrain(&self, _asset: i64) -> Result<(LayerJson, Arc<dyn TerrainSource>), String> {
        let available: Vec<String> = (0..=DEEPEST)
            .map(|level| {
                format!(
                    r#"[{{"startX":0,"startY":0,"endX":{},"endY":{}}}]"#,
                    (2u64 << level) - 1,
                    (1u64 << level) - 1
                )
            })
            .collect();
        let layer = LayerJson::from_slice(
            format!(
                r#"{{"tilejson":"2.1.0","format":"quantized-mesh-1.0","scheme":"tms",
                    "projection":"EPSG:4326","tiles":["{{z}}/{{x}}/{{y}}.terrain"],
                    "bounds":[-180,-90,180,90],"available":[{}]}}"#,
                available.join(",")
            )
            .as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        Ok((layer, Arc::new(Relief)))
    }

    async fn imagery(
        &self,
        asset: i64,
    ) -> Result<Arc<dyn tuile_core::raster::ImageryProvider>, String> {
        Err(format!("asset {asset}: no imagery here"))
    }
}

fn ground() -> Ground {
    Ground {
        sources: Arc::new(MadeUp),
        terrain: 1,
        imagery: None,
        store: None,
    }
}

/// What this module's workers enter by: the film's worker side, equipped
/// with the made-up relief whatever the page's word.
#[wasm_bindgen]
pub fn film_test_worker() {
    serve(|context: serde_json::Value| async move {
        assert_eq!(context["test"], "workers", "the page's word, passed along");
        Ok(Equipment {
            hosted: Hosted::default(),
            ground: ground(),
            modules: Vec::new(),
        })
    });
}

/// Makes a worker that loads this test module, as the runner serves it,
/// and enters it.
///
/// The module is named: `init()` with nothing falls back on a path next to
/// the script that imports it, and in a worker made from a blob there is no
/// such path, so the harness's own module reaches `WebAssembly.instantiate`
/// as nothing at all — `Argument 0 must be a buffer source or a
/// WebAssembly.Module object`, and every worker died as it started.
fn worker_maker() -> js_sys::Function {
    js_sys::Function::new_no_args(
        "const at = location.origin;\n\
         const script = `import init, { film_test_worker } from \"${at}/wasm-bindgen-test.js\";\n\
         await init({ module_or_path: \"${at}/wasm-bindgen-test_bg.wasm\" });\n\
         film_test_worker();`;\n\
         const url = URL.createObjectURL(new Blob([script], { type: \"text/javascript\" }));\n\
         return new Worker(url, { type: \"module\" });",
    )
}

/// A camera 900 m over the made-up relief, looking ahead and down, for
/// twelve frames.
fn document() -> tuile_scene::Document {
    tuile_scene::from_yaml(&format!(
        "scene: 0\n\
         time: {{ at: \"2026-06-21T12:00:00Z\", chapters: {{ end: 0.4 }} }}\n\
         camera: {{ then: [ {{ pose: {{ eye: {{ lon: {LON}, lat: {LAT}, height_m: 900 }}, heading_deg: 0, pitch_deg: -45 }}, until: end }} ] }}\n"
    ))
    .expect("a scene")
}

/// A film of twelve frames named `name`: two packs of six frames, each
/// rendered in two parts, on as many workers as `count` says, its previews
/// as `preview` says.
fn job(name: &str, count: Count, preview: Option<Preview>) -> Job {
    Job {
        document: document(),
        fps: 30.0,
        size: [64, 48],
        supersample: 1,
        encoding: Encoding {
            video: Video::Av1,
            bits_per_second: 500_000.0,
            key_every: 60,
        },
        name: name.to_string(),
        modules: Vec::new(),
        atmosphere: false,
        shadow: None,
        night_ev: None,
        preview,
        workers: Workers {
            make: worker_maker(),
            context: serde_json::json!({ "test": "workers" }),
            machine: Some(Machine {
                cores: 1,
                gpu_budget: 100 * GB,
                memory: 4 * GB,
            }),
            count: Some(count),
        },
        // Two packs of six frames, each rendered in two parts.
        cut: Cut {
            pack_frames: 6,
            part_frames: 3,
        },
    }
}

/// `job`'s film, made, and every word heard of it.
async fn made(job: Job) -> (Vec<u8>, Vec<Progress>) {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let running = {
        let heard = heard.clone();
        start(job, Hosted::default(), ground(), move |p: Progress| {
            heard.borrow_mut().push(p)
        })
    };
    let mp4 = running.done().await.expect("a film");
    let heard = heard.take();
    console_log!("{} bytes, heard {:?}", mp4.len(), heard);
    (mp4, heard)
}

#[wasm_bindgen_test]
async fn a_film_is_baked_and_rendered_on_workers_and_joined_in_the_page() {
    let name = format!("workers-{}", js_sys::Date::now());
    // Two render workers and one bake worker, as the host states, though a
    // machine of one core would be given one of each.
    let (mp4, heard) = made(job(&name, TWO, None)).await;

    let track = read_track(&mut std::io::Cursor::new(&mp4))
        .expect("read")
        .expect("a video track");
    assert_eq!(track.samples.len(), FRAMES as usize, "every frame, once");
    assert!(track.samples[0].key, "a film starts on a key frame");

    assert_eq!(heard.first(), Some(&Progress::Planned { frames: FRAMES }));
    assert!(
        heard.contains(&Progress::Baking {
            bakes: 1,
            renders: 2
        }),
        "{heard:?}"
    );
    let baked = heard
        .iter()
        .filter(|p| matches!(p, Progress::Baked { .. }))
        .count();
    assert_eq!(baked, 2, "each pack baked once");
    assert!(
        heard.contains(&Progress::Rendered {
            frame: FRAMES,
            of: FRAMES
        }),
        "{heard:?}"
    );
    assert!(matches!(heard.last(), Some(Progress::Done { .. })));
    assert!(
        !heard.iter().any(|p| matches!(p, Progress::Preview { .. })),
        "no preview made unasked: {heard:?}"
    );

    // Every part kept under a farm's key, read back by the page.
    let files = Opfs::open(&format!("tuile-film/{name}"))
        .await
        .expect("opened");
    let keys = Keys::new("packs", "film");
    for (first, last) in [(1, 3), (4, 6), (7, 9), (10, 12)] {
        let key = keys.segment(Stretch { first, last });
        assert!(files.exists(&key).await.expect("read"), "no part {key}");
    }
    assert_eq!(
        files.get(&keys.film()).await.expect("read").as_deref(),
        Some(mp4.as_slice())
    );
}

async fn sleep(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        web_sys::window()
            .expect("a window")
            .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
            .expect("a timer");
    });
    wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .expect("slept");
}

fn frames_rendered(heard: &[Progress]) -> u32 {
    heard
        .iter()
        .filter_map(|p| match p {
            Progress::Rendered { frame, .. } => Some(*frame),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

#[wasm_bindgen_test]
async fn a_film_left_resumes_from_its_history_doing_only_what_is_left() {
    let name = format!("resumed-{}", js_sys::Date::now());
    // One render worker: the parts one after the other.
    let one = Count {
        renders: 1,
        bakes: 1,
    };
    let heard = Rc::new(RefCell::new(Vec::new()));
    let running = {
        let heard = heard.clone();
        start(
            job(&name, one, None),
            Hosted::default(),
            ground(),
            move |p| heard.borrow_mut().push(p),
        )
    };
    // The first part rendered, and written to the history.
    while frames_rendered(&heard.borrow()) < 3 {
        sleep(20).await;
    }
    sleep(500).await;
    running.leave();
    let before = frames_rendered(&heard.borrow());
    console_log!("left after {before} frames: {:?}", heard.borrow());
    assert!(
        before < FRAMES,
        "the whole film rendered before it was left"
    );

    let again = Rc::new(RefCell::new(Vec::new()));
    let resumed = {
        let again = again.clone();
        start(
            job(&name, one, None),
            Hosted::default(),
            ground(),
            move |p| again.borrow_mut().push(p),
        )
    };
    let mp4 = resumed.done().await.expect("the film resumed");
    let again = again.borrow();
    console_log!("resumed: {again:?}");
    let track = read_track(&mut std::io::Cursor::new(&mp4))
        .expect("read")
        .expect("a video track");
    assert_eq!(track.samples.len(), FRAMES as usize, "every frame, once");
    let after = frames_rendered(&again);
    assert!(
        (1..=FRAMES - 3).contains(&after),
        "{after} frames rendered again: the first part was not done again"
    );
}

#[wasm_bindgen_test]
async fn each_render_worker_shows_what_it_draws_at_most_once_an_interval() {
    let name = format!("previews-{}", js_sys::Date::now());
    // An interval longer than the film: each part shows its first frame,
    // and nothing more.
    let preview = Preview {
        every: std::time::Duration::from_secs(3600),
        width: 32,
    };
    let (mp4, heard) = made(job(&name, TWO, Some(preview))).await;
    assert!(!mp4.is_empty());

    let mut shown: Vec<(usize, u32, u32, u32)> = heard
        .iter()
        .filter_map(|p| match p {
            Progress::Preview {
                worker,
                frame,
                picture,
            } => Some((*worker, *frame, picture.width(), picture.height())),
            _ => None,
        })
        .collect();
    shown.sort_by_key(|&(_, frame, ..)| frame);
    let frames: Vec<u32> = shown.iter().map(|&(_, frame, ..)| frame).collect();
    assert_eq!(frames, [1, 4, 7, 10], "each part's first frame, once");
    for &(worker, _, width, height) in &shown {
        assert!(worker < 2, "one of the two render workers, not {worker}");
        assert_eq!(
            (width, height),
            (32, 24),
            "as wide as asked, the film's aspect"
        );
    }
    // Every preview is heard before the film is.
    let last_preview = heard
        .iter()
        .rposition(|p| matches!(p, Progress::Preview { .. }));
    let done = heard
        .iter()
        .position(|p| matches!(p, Progress::Done { .. }));
    assert!(last_preview < done, "{heard:?}");
}
