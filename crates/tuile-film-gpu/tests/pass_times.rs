// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The card's own clock on each pass of a frame, where the device writes
//! timestamps; nothing where it does not. Skipped when the machine has no
//! adapter.

use tuile_film::{BakedView, FrameCamera, Look, TileKey};
use tuile_film_gpu::{FilmGpu, Settings, TileMesh};

/// The WGS84 equatorial radius: the square sits on the ground at null island.
const A: f64 = 6_378_137.0;

const FRAMES: u64 = 3;

/// A device, with timestamps when `timestamps` and the adapter has them;
/// and whether it was given them.
fn device(timestamps: bool) -> Option<(wgpu::Device, wgpu::Queue, bool)> {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        let features = if timestamps {
            adapter.features() & wgpu::Features::TIMESTAMP_QUERY
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("film pass times"),
                required_features: features,
                ..Default::default()
            })
            .await
            .ok()?;
        Some((device, queue, !features.is_empty()))
    })
}

fn le<T: Copy + bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    bytemuck::cast_slice(v).to_vec()
}

/// `FRAMES` frames of a square 400 m a side seen face-on, each with its
/// I420 planes, every one given to [`FilmGpu::submit`].
fn film_of_frames(timestamps: bool) -> Option<(FilmGpu, bool)> {
    let (device, queue, given) = device(timestamps)?;
    let (width, height) = (64, 48);
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width,
            height,
            supersample: 1,
            look: Look::default(),
        },
    );
    let p = [
        0.0f32, -200.0, -200.0, 0.0, 200.0, -200.0, 0.0, 200.0, 200.0, 0.0, -200.0, 200.0,
    ];
    let n = [1.0f32, 0.0, 0.0].repeat(4);
    let uv = [0.0f32, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
    let i = [0u32, 1, 2, 0, 2, 3];
    let texture = film.create_albedo(4, 4);
    film.write_rgba(&texture, &[120u8, 110, 90, 255].repeat(16));
    let key = TileKey { id: 1, drape: 0 };
    film.enter(
        key,
        &TileMesh {
            origin_ecef: [A, 0.0, 0.0],
            positions: &le(&p),
            normals: &le(&n),
            lifts: &[],
            uvs: &le(&uv),
            indices: &le(&i),
            index_count: 6,
            base_color_factor: [1.0; 4],
        },
        Some(texture),
    )
    .expect("enter");
    for f in 0..FRAMES {
        let view = BakedView {
            position: [A + 1000.0, f as f64, 0.0],
            direction: [-1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            viewport_px: [64.0, 48.0],
            fovy_rad: 0.8,
        };
        let camera = FrameCamera::of(&view, width as f32 / height as f32);
        let mut encoder = film.render(&camera, &[key]).expect("render");
        film.encode_i420(&mut encoder).expect("i420");
        film.submit(encoder);
    }
    Some((film, given))
}

/// Where the device writes timestamps, every frame's visibility, resolve
/// and I420 passes come back timed, once a frame each; the mips of the
/// texture entered, once.
#[test]
fn every_pass_of_every_frame_is_timed_by_the_cards_clock() {
    let Some((mut film, given)) = film_of_frames(true) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    assert_eq!(film.timestamps(), given);
    let times = film.pass_times().expect("pass times");
    if !given {
        eprintln!("the adapter writes no timestamps: nothing timed, as it should be");
        assert!(times.is_empty(), "{times:?}");
        return;
    }
    for pass in ["visibility", "resolve", "i420"] {
        let time = times
            .get(pass)
            .unwrap_or_else(|| panic!("{pass} untimed: {times:?}"));
        assert_eq!(time.count, FRAMES, "{pass}: {time:?}");
        assert!(time.seconds >= 0.0, "{pass}: {time:?}");
    }
    assert_eq!(times.get("mips").map(|t| t.count), Some(1), "{times:?}");
    let total: f64 = times.values().map(|t| t.seconds).sum();
    assert!(total > 0.0, "the card took no time at all: {times:?}");
}

/// A device without timestamps reserves no query: the same frames time
/// nothing, and are drawn all the same.
#[test]
fn a_device_without_timestamps_times_nothing() {
    let Some((mut film, given)) = film_of_frames(false) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    assert!(!given);
    assert!(!film.timestamps());
    assert!(film.pass_times().expect("pass times").is_empty());
}
