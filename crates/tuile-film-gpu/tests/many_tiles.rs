// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film holds as many tiles at once as a picture of 3840 by 2160 at a
//! screen error of half a pixel selects.
//!
//! Measured on a film of a summit station: at 0.7 px the frames near the
//! station selected 12 800 to 17 800 tiles, past the 16 384 the renderer
//! held; the selection grows as the inverse square of the screen error, so
//! about 35 000 at 0.5 px. The renderer holds 65 536.
//!
//! The check: 40 000 tiles out of sight entered first, then a grey globe
//! in the slots after them, drawn whole from the Pic du Midi at sunset.

use tuile_atmosphere::{AtmosphereParams, ReferenceIllumination, Sun};
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};
use tuile_film::{BakedView, FrameCamera, FrameLight, Look, TileKey};
use tuile_film_gpu::{FilmGpu, Settings, TileMesh};
use tuile_terrain::{fill_content, GeographicTilingScheme, TileCoord};

const WIDTH: u32 = 384;
const HEIGHT: u32 = 256;
const FILLER: u64 = 40_000;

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

/// A film under the physical atmosphere holding `filler` tiles of one
/// triangle out of sight first, then its ground: every tile of level 3 over
/// the Earth, grey, in the slots after them.
fn film(filler: u64) -> Option<FilmGpu> {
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
    // One small triangle on the far side of the Earth, from the camera.
    let positions = le(&[[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let normals = le(&[[0.0f32, 0.0, 1.0]; 3]);
    let uvs = le(&[[0.0f32; 2]; 3]);
    let indices = le(&[0u32, 1, 2]);
    for i in 0..filler {
        let entered = film.enter(
            TileKey {
                id: 1_000_000 + i,
                drape: 0,
            },
            &TileMesh {
                origin_ecef: [-6_378_137.0, 0.0, 0.0],
                positions: &positions,
                normals: &normals,
                uvs: &uvs,
                indices: &indices,
                index_count: 3,
                base_color_factor: [1.0; 4],
            },
            None,
        );
        assert!(entered.is_ok(), "tile {i} of {filler}: {entered:?}");
    }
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
                .expect("enter the ground");
                id += 1;
            }
        }
    }
    Some(film)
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

#[test]
fn a_film_holds_the_tiles_of_a_4k_picture_at_half_a_pixel() {
    let Some(mut film) = film(FILLER) else {
        eprintln!("skipping GPU test: no usable adapter");
        return;
    };
    let ground: Vec<TileKey> = (1..=2 * 64).map(|id| TileKey { id, drape: 0 }).collect();
    let pic = Geodetic {
        lon: 0.1418f64.to_radians(),
        lat: 42.9365f64.to_radians(),
        height: 2_877.0,
    };
    let sunset = Sun::next_sunset(1_782_043_200.0, Geodetic { height: 0.0, ..pic })
        .expect("the sun sets over the Pyrenees in June");
    let enu = enu_frame(pic);
    let pitch = (-20.0f64).to_radians();
    let forward = -enu.x_axis * pitch.cos() + enu.z_axis * pitch.sin();
    let up = (enu.z_axis - forward * enu.z_axis.dot(forward)).normalize();
    let view = BakedView {
        position: geodetic_to_ecef(pic).to_array(),
        direction: forward.to_array(),
        up: up.to_array(),
        viewport_px: [f64::from(WIDTH), f64::from(HEIGHT)],
        fovy_rad: 50f64.to_radians(),
    };
    let picture = shoot(&mut film, &view, sunset - 3_600.0, &ground);
    let black = picture
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0].max(p[1]).max(p[2]) < 2)
        .count();
    assert_eq!(black, 0, "the ground in the last slots is drawn");
}
