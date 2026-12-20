// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A headless run, whole, into the run's film: the viewer on a synthetic
//! world (a flat heightfield, one grey picture, served in process), a tape
//! flown, every drawn frame encoded, the film read back.

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use bytes::Bytes;
use tuile_bench_run::{agree, EncodeSettings, Encoder};
use tuile_core::fetch::Fetched;
use tuile_core::raster::{ImageryCoord, ImageryProvider, RasterError, TilingScheme};
use tuile_film_native::live::{LiveReport, Recorder};
use tuile_mp4::film::Period;
use tuile_terrain::{
    GeoRect, Grid, HeightfieldSource, LayerJson, TerrainSource, TerrainSourceError,
};
use tuile_viewer::control::{
    CaptureSettings, CaptureVerdict, FrameSink, Headless, Pace, Refused, SinkRole, Start,
};
use tuile_viewer::embed::{Identity, ImageryChoice, Sources, TerrainChoice, ViewerHost};

struct Flat;

#[async_trait::async_trait]
impl ViewerHost for Flat {
    fn identity(&self) -> Identity {
        Identity::default()
    }
    fn terrain(&self) -> TerrainChoice {
        TerrainChoice {
            asset: 1,
            cache: "flat".into(),
        }
    }
    fn imagery(&self) -> Vec<ImageryChoice> {
        vec![ImageryChoice::new("grey", "Grey", 2, "synthetic")]
    }
    async fn connect(&self) -> Result<Arc<dyn Sources>, String> {
        Ok(Arc::new(Flat))
    }
}

struct FlatTerrain(HeightfieldSource<Arc<Grid>>);

#[async_trait::async_trait]
impl TerrainSource for FlatTerrain {
    async fn fetch_tile(
        &self,
        coord: tuile_terrain::TileCoord,
    ) -> Result<Fetched<Vec<u8>>, TerrainSourceError> {
        self.0.tile(coord).map(Fetched::undated)
    }
}

struct Grey(Bytes);

#[async_trait::async_trait]
impl ImageryProvider for Grey {
    fn tiling_scheme(&self) -> TilingScheme {
        TilingScheme::web_mercator()
    }
    async fn fetch_tile_bytes(&self, _: ImageryCoord) -> Result<Fetched<Bytes>, RasterError> {
        Ok(Fetched::undated(self.0.clone()))
    }
}

#[async_trait::async_trait]
impl Sources for Flat {
    async fn terrain(&self, _: i64) -> Result<(LayerJson, Arc<dyn TerrainSource>), String> {
        let footprint = GeoRect {
            west: (-12.0_f64).to_radians(),
            south: 34.0_f64.to_radians(),
            east: 16.0_f64.to_radians(),
            north: 56.0_f64.to_radians(),
        };
        let grid = Grid::new(8, 8, vec![0.0; 64], footprint).map_err(|e| e.to_string())?;
        let inner = HeightfieldSource::new(Arc::new(grid), 8);
        let layer = inner.layer();
        Ok((layer, Arc::new(FlatTerrain(inner))))
    }
    async fn imagery(&self, _: i64) -> Result<Arc<dyn ImageryProvider>, String> {
        let mut picture = Vec::new();
        let grey = image::RgbImage::from_pixel(256, 256, image::Rgb([120, 130, 110]));
        image::codecs::jpeg::JpegEncoder::new(&mut picture)
            .encode(grey.as_raw(), 256, 256, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(Grey(picture.into())))
    }
}

/// The tape's period: 30 frames a second, stated on the tape.
const PER_SECOND: u32 = 30;
const SIZE: (u32, u32) = (160, 100);

/// `frames` poses 300 km over France, looking down; the first twenty still.
fn tape(dir: &Path, frames: u32) -> tuile_tape::Tape {
    let file = dir.join("flight.mcap");
    let mut tape = tuile_tape::Tape::recording(&file).expect("tape");
    tape.set_pace(tuile_tape::Pace::per_second(u64::from(PER_SECOND)).expect("pace"))
        .expect("stated");
    for k in 0..frames {
        let eye = tuile_core::geo::geodetic_to_ecef(tuile_core::geo::Geodetic {
            lon: (2.0 + f64::from(k.saturating_sub(20)) * 0.02_f64).to_radians(),
            lat: 46.0_f64.to_radians(),
            height: 300_000.0,
        });
        tape.push(tuile_tape::Frame {
            position: eye.to_array(),
            direction: (-eye).normalize().to_array(),
            up: [0.0, 0.0, 1.0],
            fovy: 0.8,
        });
    }
    tape.finish().expect("finish");
    tuile_tape::Tape::replaying(&file).expect("replay")
}

/// One headless viewer a process: the runs take turns.
static ALONE: Mutex<()> = Mutex::new(());

/// What a run left: its verdict, the encoder's report, the film's track.
struct Ran {
    verdict: CaptureVerdict,
    report: LiveReport,
    track: Option<tuile_mp4::film::Track>,
}

/// One run into `settings`' film, its capture made by `capture` from the
/// film's own settings. `None` where the machine has no adapter.
#[allow(clippy::panic, reason = "a test helper failing its test by panicking")]
fn run(
    dir: &Path,
    settings: &EncodeSettings,
    hold: Option<Hold>,
    capture: impl FnOnce(CaptureSettings) -> CaptureSettings + Send + 'static,
) -> Option<Ran> {
    let _alone = ALONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = dir.to_path_buf();
    let settings = settings.clone();
    // The application is drawn from a thread with a main thread's stack.
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let (made, reports) = settings.capture();
            let mut start = Start::new(Arc::new(Flat), dir.join("store"));
            start.size = SIZE;
            start.scale = 1.0;
            start.capture = Some(capture(made));
            let mut run = match Headless::start(start) {
                Ok(run) => run,
                Err(Refused::NoGpu(why)) => {
                    assert!(
                        std::env::var("TUILE_REQUIRE_GPU").is_err(),
                        "TUILE_REQUIRE_GPU is set and there is no usable adapter: {why}"
                    );
                    eprintln!("SKIP: {why}");
                    return None;
                }
                Err(e) => panic!("{e}"),
            };
            run.fly(tape(&dir, 66), Pace::Frame).expect("flies");
            let mut steps = 0;
            while run.flying() && steps < 600 {
                run.step();
                steps += 1;
            }
            // Every frame of the flight is drawn: a held sink may go on.
            if let Some(hold) = &hold {
                hold.open();
            }
            let verdict = run.capture_verdict().expect("a verdict");
            let report = reports
                .run()
                .expect("the sink was finished before the verdict");
            run.finish().expect("closes");
            let track = std::fs::File::open(&settings.film)
                .ok()
                .and_then(|mut file| tuile_mp4::film::read_track(&mut file).expect("reads"));
            Some(Ran {
                verdict,
                report,
                track,
            })
        })
        .expect("thread")
        .join()
        .expect("the run")
}

fn settings(dir: &Path, encoder: Encoder) -> EncodeSettings {
    let mut settings = EncodeSettings::new(
        dir.join("frames.mp4"),
        SIZE,
        Period::new(1, PER_SECOND).expect("period"),
        tuile_wgpu::ReadbackRing::slot_bytes(SIZE) * 64,
    );
    settings.encoder = encoder;
    settings
}

/// **The film holds one sample per drawn frame**, by the software encoder
/// (what a machine with no card has, the checks' runner among them): the
/// track's samples are the frames drawn, none reordered, the key frames
/// where the GOP says, and the encoder's counts are the verdict's.
#[test]
fn the_software_film_holds_one_sample_per_drawn_frame() {
    let dir = tempfile::tempdir().expect("dir");
    let settings = settings(dir.path(), Encoder::Software);
    let Some(ran) = run(dir.path(), &settings, None, |c| c) else {
        return;
    };
    let verdict = &ran.verdict;
    assert!(verdict.frames_drawn > 10, "{verdict:?}");
    assert_eq!(agree(&ran.report, verdict), Vec::<String>::new());
    assert_eq!(ran.report.codec, "av1");
    let track = ran.track.expect("a film");
    assert_eq!(track.samples.len() as u64, verdict.frames_drawn);
    assert_eq!(track.start, 0);
    assert!(track.samples.iter().all(|s| s.composition == 0));
    let gop = u64::from(ran.report.gop);
    assert_eq!(gop, u64::from(PER_SECOND));
    for (n, sample) in track.samples.iter().enumerate() {
        assert_eq!(sample.key, (n as u64).is_multiple_of(gop), "sample {n}");
    }
}

/// **The Mac's hardware encoder holds one sample per drawn frame**, H.264,
/// nothing reordered, the probes encoded by a session of their own.
#[cfg(target_os = "macos")]
#[test]
fn the_hardware_film_holds_one_sample_per_drawn_frame() {
    let dir = tempfile::tempdir().expect("dir");
    let settings = settings(dir.path(), Encoder::Hardware);
    let Some(ran) = run(dir.path(), &settings, None, |c| c) else {
        return;
    };
    let verdict = &ran.verdict;
    assert_eq!(agree(&ran.report, verdict), Vec::<String>::new());
    assert_eq!(
        (ran.report.codec, ran.report.backend),
        ("h264", "videotoolbox")
    );
    let track = ran.track.expect("a film");
    assert_eq!(track.samples.len() as u64, verdict.frames_drawn);
    assert!(track.samples.iter().all(|s| s.composition == 0) && track.start == 0);
}

/// **Every drawn frame is handed to the encoder at its own index**, through
/// the whole run: an encoder that records what it is handed.
#[test]
fn every_drawn_frame_reaches_the_encoder_at_its_index() {
    let dir = tempfile::tempdir().expect("dir");
    let recorder = Recorder::default();
    let handed = Arc::clone(&recorder.handed);
    let settings = settings(dir.path(), Encoder::Recorder(recorder));
    let Some(ran) = run(dir.path(), &settings, None, |c| c) else {
        return;
    };
    assert_eq!(agree(&ran.report, &ran.verdict), Vec::<String>::new());
    // The probes' recorder is the same one: the run's are the last handed,
    // counted from 0 again.
    let handed = handed.lock().expect("handed").clone();
    let last = handed.len() - ran.verdict.frames_drawn as usize;
    assert_eq!(
        handed[last..].iter().map(|h| h.0).collect::<Vec<_>>(),
        (0..ran.verdict.frames_drawn).collect::<Vec<_>>()
    );
}

/// A hold a run's sink waits on until the run has drawn its last frame.
/// The wait has a deadline so that a render that waits for the sink fails
/// the test instead of hanging it; the deadline is not what is measured.
#[derive(Clone, Default)]
struct Hold(Arc<(Mutex<Held>, Condvar)>);

#[derive(Default)]
struct Held {
    open: bool,
    expired: bool,
}

/// Far beyond any run of these tests.
const HOLD_DEADLINE: Duration = Duration::from_secs(120);

impl Hold {
    fn wait(&self) {
        let (held, opened) = &*self.0;
        let guard = held.lock().expect("hold");
        let (mut guard, waited) = opened
            .wait_timeout_while(guard, HOLD_DEADLINE, |h| !h.open)
            .expect("hold");
        if waited.timed_out() {
            guard.expired = true;
        }
    }

    fn open(&self) {
        let (held, opened) = &*self.0;
        held.lock().expect("hold").open = true;
        opened.notify_all();
    }

    fn expired(&self) -> bool {
        self.0 .0.lock().expect("hold").expired
    }
}

/// A sink held up on one frame until the run has drawn its last: the
/// frames behind it find no slot, however fast or slow the render is.
struct Stall {
    inner: Box<dyn FrameSink>,
    hold: Option<Hold>,
}

impl FrameSink for Stall {
    fn accept(&mut self, frame: u64, rgba: &[u8], size: (u32, u32)) {
        if frame >= 25 {
            if let Some(hold) = self.hold.take() {
                hold.wait();
            }
        }
        self.inner.accept(frame, rgba, size);
    }
    fn missed(&mut self, frame: u64) {
        self.inner.missed(frame);
    }
    fn finish(&mut self) {
        self.inner.finish();
    }
}

/// **A frame not captured is a placeholder at its own index**: with the
/// buffer unable to grow and the sink held from frame 25 until the run's
/// last frame is drawn, the frames behind it are refused; the film still
/// has one sample per drawn frame, and one placeholder per frame refused or
/// lost. The hold is counted in frames, not timed: a sleep of fixed length
/// forced nothing on a machine whose render drew fewer frames during it
/// than the buffer has slots.
#[test]
fn a_frame_not_captured_keeps_its_place_in_the_film() {
    let dir = tempfile::tempdir().expect("dir");
    let mut settings = settings(dir.path(), Encoder::Software);
    // No room to grow beyond the depth the pre-roll derives.
    settings.readback_bytes_max = 0;
    let hold = Hold::default();
    let held = hold.clone();
    let Some(ran) = run(dir.path(), &settings, Some(hold.clone()), move |made| {
        let inner = Arc::clone(&made.sink);
        CaptureSettings::new(made.readback_bytes_max, move |role| match role {
            SinkRole::Probe => inner(role),
            SinkRole::Run => Box::new(Stall {
                inner: inner(role),
                hold: Some(held.clone()),
            }),
        })
    }) else {
        return;
    };
    assert!(
        !hold.expired(),
        "the render waited for the held sink: the hold ran to its deadline"
    );
    let verdict = &ran.verdict;
    assert!(
        verdict.frames_refused + verdict.frames_lost > 0,
        "nothing was refused: the test forces nothing ({verdict:?})"
    );
    assert!(verdict.reasons.contains(&"frame_missed"), "{verdict:?}");
    assert_eq!(agree(&ran.report, verdict), Vec::<String>::new());
    assert!(!ran.report.placeholders.is_empty());
    let track = ran.track.expect("a film");
    assert_eq!(track.samples.len() as u64, verdict.frames_drawn);
}
