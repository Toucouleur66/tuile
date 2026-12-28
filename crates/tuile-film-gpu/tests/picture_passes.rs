// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **A host's pass over the picture runs in the film.** A pass written
//! against `tuile_extension` alone, given to
//! [`FilmGpu::set_picture_passes`], is called in `present` for every pixel:
//! handed the distance to what the frame drew there — the visibility
//! raster's depth, read as metres along the pixel's line of sight — or
//! `TUILE_FAR` where it drew nothing, and composed over the scene before the
//! exposure. A frame a pass is not ready for is not drawn: it fails, naming
//! the extension.
//!
//! A machine without a usable adapter skips, with a printed reason. Set
//! `TUILE_REQUIRE_GPU=1` to turn that skip into a failure.

use std::sync::Arc;

use glam::Vec3;
use tuile_extension::{
    Clock, Extension, FrameContext, FrameOut, Instance, Manifest, Params, PassDecl, Readiness,
    Refusal, Registry, Setup, Span, Used, Version,
};
use tuile_film::{BakedView, FrameCamera, Imagery, Look, TileKey};
use tuile_film_gpu::{FilmGpu, FilmGpuError, Settings, TileMesh};

const A: f64 = 6_378_137.0;
const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let found = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("film passes test"),
                ..Default::default()
            })
            .await
            .ok()
    });
    if found.is_none() {
        assert!(
            std::env::var("TUILE_REQUIRE_GPU").is_err(),
            "TUILE_REQUIRE_GPU is set and there is no usable adapter"
        );
        eprintln!("no GPU adapter: skipped");
    }
    found
}

/// Hides whatever stands between 900 and 1 100 m along the line of sight:
/// black over it, nothing elsewhere.
struct Band {
    manifest: Manifest,
    ready: bool,
}

struct BandNow(bool);

impl Instance for BandNow {
    fn frame(&mut self, _: &FrameContext<'_>, _: &mut FrameOut<'_>) -> Readiness {
        if self.0 {
            Readiness::Ready
        } else {
            Readiness::Waiting("its band is not read")
        }
    }
}

impl Extension for Band {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn instance(&self, _: &mut Setup<'_>) -> Result<Box<dyn Instance>, Refusal> {
        Ok(Box::new(BandNow(self.ready)))
    }
}

fn band(ready: bool) -> Registry {
    let manifest = Manifest {
        id: "example.band".into(),
        version: Version(1, 0, 0),
        prefix: "band".into(),
        params: Vec::new().into(),
        geometry: false,
        pass: Some(PassDecl {
            wgsl: "fn band_over(coord: vec2u, ray: vec3f, distance: f32) -> vec4f {\n    if (distance > 900.0 && distance < 1100.0) { return vec4f(0.0, 0.0, 0.0, 1.0); }\n    return vec4f(0.0);\n}\n".into(),
            function: "band_over".into(),
            distance: true,
            uniform: Vec::new().into(),
            textures: Vec::new().into(),
        }),
        scales: false,
    };
    let used = Used {
        extension: Arc::new(Band { manifest, ready }),
        with: Params::default(),
    };
    let span = Span {
        first: Clock::default(),
        last: None,
    };
    Registry::of(vec![used], &span).expect("registered")
}

fn le<T: Copy + bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    bytemuck::cast_slice(v).to_vec()
}

/// A film of one square of ground 400 m wide, 1 000 m under the eye, which
/// looks straight down at it: the square fills the middle of the picture,
/// sky the corners.
fn film() -> Option<(FilmGpu, FrameCamera, Vec<TileKey>)> {
    let (device, queue) = device()?;
    let look = Look {
        to_sun: Vec3::X,
        imagery: Imagery::Decoded,
        contrast: 1.0,
        saturation: 1.0,
        ..Look::default()
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: WIDTH,
            height: HEIGHT,
            supersample: 2,
            look,
        },
    );
    let p = [
        0.0f32, -200.0, -200.0, 0.0, 200.0, -200.0, 0.0, 200.0, 200.0, 0.0, -200.0, 200.0,
    ];
    let n = [1.0f32, 0.0, 0.0].repeat(4);
    let uv = [0.0f32, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
    let i = [0u32, 1, 2, 0, 2, 3];
    let texture = film.create_albedo(4, 4);
    film.write_rgba(&texture, &[90, 60, 30, 255].repeat(16));
    let key = TileKey { id: 1, drape: 0 };
    film.enter(
        key,
        &TileMesh {
            origin_ecef: [A, 0.0, 0.0],
            positions: &le(&p),
            normals: &le(&n),
            uvs: &le(&uv),
            indices: &le(&i),
            index_count: 6,
            base_color_factor: [1.0; 4],
        },
        Some(texture),
    )
    .expect("enter");
    let view = BakedView {
        position: [A + 1000.0, 0.0, 0.0],
        direction: [-1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        viewport_px: [WIDTH as f64, HEIGHT as f64],
        fovy_rad: 0.8,
    };
    let camera = FrameCamera::of(&view, WIDTH as f32 / HEIGHT as f32);
    Some((film, camera, vec![key]))
}

/// The picture of the frame drawn, tightly packed.
fn picture(film: &mut FilmGpu, camera: &FrameCamera, keys: &[TileKey]) -> Vec<u8> {
    let mut encoder = film.render(camera, keys).expect("render");
    let padded = (WIDTH * 4).div_ceil(256) * 256;
    let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(padded * HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        film.output().as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(HEIGHT),
            },
        },
        film.output().size(),
    );
    film.queue().submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    film.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let rgba = slice.get_mapped_range().expect("map range").to_vec();
    rgba.chunks(padded as usize)
        .flat_map(|row| row[..(WIDTH * 4) as usize].to_vec())
        .collect()
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
    let at = ((y * WIDTH + x) * 4) as usize;
    [rgba[at], rgba[at + 1], rgba[at + 2]]
}

#[test]
fn a_hosts_pass_reads_the_distance_and_is_composed_in_present() {
    let Some((mut film, camera, keys)) = film() else {
        return;
    };
    let before = picture(&mut film, &camera, &keys);
    film.set_picture_passes(&band(true))
        .expect("a pass the film runs");
    let after = picture(&mut film, &camera, &keys);
    // The ground in the middle stands 1 000 m along its line of sight: the
    // band hides it whole.
    assert_ne!(pixel(&before, 32, 24), [0, 0, 0], "the ground is drawn");
    assert_eq!(
        pixel(&after, 32, 24),
        [0, 0, 0],
        "the band hides the ground"
    );
    // The sky in the corners is at no distance the band takes: untouched.
    for (x, y) in [(0, 0), (63, 0), (0, 47), (63, 47)] {
        assert_eq!(pixel(&after, x, y), pixel(&before, x, y), "({x}, {y})");
    }
    // An empty registry takes the pass away.
    film.set_picture_passes(&Registry::default())
        .expect("no pass");
    let again = picture(&mut film, &camera, &keys);
    assert_eq!(pixel(&again, 32, 24), pixel(&before, 32, 24));
}

#[test]
fn a_frame_a_pass_is_not_ready_for_fails_naming_it() {
    let Some((mut film, camera, keys)) = film() else {
        return;
    };
    film.set_picture_passes(&band(false))
        .expect("a pass the film runs");
    film.set_clock(Clock {
        frame: 7,
        ..Clock::default()
    });
    let Err(FilmGpuError::Pass(why)) = film.render(&camera, &keys) else {
        panic!("a frame drawn without its pass");
    };
    for part in ["example.band", "frame 7", "its band is not read"] {
        assert!(why.contains(part), "{why}");
    }
}
