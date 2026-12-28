// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The sun's glare comes into a film's picture with the sun, over frames,
//! never in one.
//!
//! Seen on a film of a summit station at sunset, frame 746: the camera
//! panned onto the sun, about a quarter of a degree a frame, and the whole
//! glare came on between two frames. Its share of the picture was ramped
//! across the disc's own width, which a pan crosses in a frame or two.
//!
//! The ground is a globe of plain grey terrain; the camera at the Pic du
//! Midi an hour before sunset, at the sun's height, turned a quarter of a
//! degree a frame from 48° to 26° left of it (the picture's half-width is
//! 35°): the sun comes in by the right-hand edge.
//!
//! Not covered: a sun coming out from behind a ridge (the grey globe has
//! none); the share of the disc no tile hides is read the same way on
//! every frame, so it is continuous by construction.

use tuile_atmosphere::{AtmosphereParams, ReferenceIllumination, Sun};
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};
use tuile_film::{BakedView, FrameCamera, FrameLight, Look, TileKey};
use tuile_film_gpu::{FilmGpu, Settings, TileMesh};
use tuile_terrain::{fill_content, GeographicTilingScheme, TileCoord};

const WIDTH: u32 = 384;
const HEIGHT: u32 = 256;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .ok()
    })
}

fn le<T: Copy + bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    bytemuck::cast_slice(v).to_vec()
}

/// A film under the physical atmosphere, its ground every tile of level 3
/// over the Earth, grey.
fn film() -> Option<FilmGpu> {
    let (device, queue) = device()?;
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: WIDTH,
            height: HEIGHT,
            supersample: 1,
            look: Look {
                atmosphere: Some(AtmosphereParams::default()),
                ..Look::default()
            },
        },
    );
    let scheme = GeographicTilingScheme::default();
    let level = 3;
    let mut id = 1;
    for y in 0..(1u32 << level) {
        for x in 0..(2u32 << level) {
            let rect = scheme.tile_rect(TileCoord::new(level, u64::from(x), u64::from(y)));
            let content = fill_content(&rect, [Some(0.0); 4], 0.0);
            for mesh in &content.meshes {
                let texture = film.create_albedo(4, 4);
                film.write_rgba(&texture, &[52u8, 52, 52, 255].repeat(16));
                let normals = mesh.normals.clone().unwrap_or_default();
                let uvs = mesh
                    .uvs
                    .clone()
                    .unwrap_or_else(|| vec![[0.0; 2]; mesh.positions.len()]);
                film.enter(
                    TileKey { id, drape: 0 },
                    &TileMesh {
                        origin_ecef: content.local_origin_ecef.to_array(),
                        positions: &le(&mesh.positions),
                        normals: &le(&normals),
                        uvs: &le(&uvs),
                        indices: &le(&mesh.indices),
                        index_count: mesh.indices.len() as u32,
                        base_color_factor: [1.0; 4],
                    },
                    Some(texture),
                )
                .expect("enter");
                id += 1;
            }
        }
    }
    Some(film)
}

fn keys(film_tiles: u64) -> Vec<TileKey> {
    (1..=film_tiles)
        .map(|id| TileKey { id, drape: 0 })
        .collect()
}

/// One frame of `view` at `instant`: the picture, read back.
fn shoot(film: &mut FilmGpu, view: &BakedView, instant: f64, tiles: &[TileKey]) -> Vec<u8> {
    let sun = Sun::at_unix_seconds(instant).direction_ecef;
    let mut light = FrameLight::new(
        ReferenceIllumination::provisional(sun, [1.0; 3], [0.5; 3]),
        Default::default(),
    );
    light.instant = Some(instant);
    film.set_light(light);
    let camera = FrameCamera::of(view, WIDTH as f32 / HEIGHT as f32);
    let encoder = film.render(&camera, tiles).expect("render");
    film.queue().submit([encoder.finish()]);
    let output = film.output().clone();
    read(film, &output)
}

fn read(film: &FilmGpu, texture: &wgpu::Texture) -> Vec<u8> {
    let row = (WIDTH * 4).div_ceil(256) * 256;
    let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = film.device().create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(HEIGHT),
            },
        },
        texture.size(),
    );
    film.queue().submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    film.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped")
        .to_vec();
    let mut out = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT as usize {
        out.extend_from_slice(&data[y * row as usize..][..(WIDTH * 4) as usize]);
    }
    out
}

fn mean_luma(rgba: &[u8]) -> f64 {
    let sum: f64 = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| 0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2]))
        .sum();
    sum / f64::from(WIDTH * HEIGHT)
}

#[test]
fn the_suns_glare_comes_into_the_picture_over_frames() {
    let Some(mut film) = film() else {
        eprintln!("skipping GPU test: no usable adapter");
        return;
    };
    let tiles = keys(2 * 64);
    let pic = Geodetic {
        lon: 0.1418f64.to_radians(),
        lat: 42.9365f64.to_radians(),
        height: 2_877.0,
    };
    let sunset = Sun::next_sunset(1_782_043_200.0, Geodetic { height: 0.0, ..pic })
        .expect("the sun sets over the Pyrenees in June");
    let instant = sunset - 3_600.0;
    let enu = enu_frame(pic);
    let sun = Sun::at_unix_seconds(instant).direction_ecef;
    let (east, north, up) = (enu.x_axis, enu.y_axis, enu.z_axis);
    let elevation = sun.dot(up).asin();
    let azimuth = sun.dot(east).atan2(sun.dot(north));
    let mut lumas = Vec::new();
    for step in 0..=88 {
        let left = (48.0 - 0.25 * f64::from(step)).to_radians();
        let heading = azimuth - left;
        let flat = north * heading.cos() + east * heading.sin();
        let forward = flat * elevation.cos() + up * elevation.sin();
        let up_of = (up - forward * up.dot(forward)).normalize();
        let view = BakedView {
            position: geodetic_to_ecef(pic).to_array(),
            direction: forward.to_array(),
            up: up_of.to_array(),
            viewport_px: [f64::from(WIDTH), f64::from(HEIGHT)],
            fovy_rad: 50f64.to_radians(),
        };
        lumas.push(mean_luma(&shoot(&mut film, &view, instant, &tiles)));
    }
    let rise = lumas.iter().copied().fold(f64::MIN, f64::max) - lumas[0];
    assert!(rise > 2.0, "the glare brightens the picture: {lumas:?}");
    let jump = lumas
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f64::max);
    assert!(
        jump < 0.15 * rise,
        "a frame brings {jump:.2} of the glare's {rise:.2} at once: {lumas:?}"
    );
}
