// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The sea in a film, on a real GPU: a tile entered with its water is its
//! imagery until a frame states a sea; stated, the sea is drawn over the
//! water and is a pure function of the frame — two renderers drawing the
//! same frame draw the same bytes, the next frame draws others; a tile that
//! is all land is never touched.
//!
//! Skipped when the machine has no adapter; `TUILE_REQUIRE_GPU=1` turns the
//! skip into a failure.

use glam::DVec3;
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};
use tuile_core::ground::WaterMask;
use tuile_film::{BakedView, FrameCamera, Look, TileKey};
use tuile_film_gpu::{FilmGpu, SeaTileIn, Settings, TileMesh};
use tuile_sea::SeaField;

const A: f64 = tuile_core::geo::WGS84_A;
const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;
/// The tile's side, degrees: a few kilometres, wholly in the picture.
const SIDE_DEG: f64 = 0.03;
/// A lagoon's turquoise, display bytes.
const LAGOON: [u8; 3] = [62, 156, 135];

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let found = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("sea test"),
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
        eprintln!("SKIP: no adapter");
    }
    found
}

fn le<T: Copy + bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    bytemuck::cast_slice(v).to_vec()
}

fn film() -> Option<FilmGpu> {
    let (device, queue) = device()?;
    Some(FilmGpu::new(
        device,
        queue,
        Settings {
            width: WIDTH,
            height: HEIGHT,
            supersample: 1,
            look: Look::default(),
        },
    ))
}

/// Null island, ECEF: where the tile is and the sea is anchored.
fn null_island() -> DVec3 {
    geodetic_to_ecef(Geodetic {
        lon: 0.0,
        lat: 0.0,
        height: 0.0,
    })
}

/// A flat tile about null island, two triangles, one colour, entered with
/// `water` when given.
fn tile(film: &mut FilmGpu, water: Option<&WaterMask>) -> TileKey {
    let (key, _) = tile_and_mesh(film, water);
    key
}

/// The tile's mesh as it was entered: positions, normals, uvs, indices.
type Entered = (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);

fn tile_and_mesh(film: &mut FilmGpu, water: Option<&WaterMask>) -> (TileKey, Entered) {
    let origin = null_island();
    let (mut p, mut n, mut uv) = (Vec::new(), Vec::new(), Vec::new());
    for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let g = Geodetic {
            lon: (SIDE_DEG * (u - 0.5)).to_radians(),
            lat: (SIDE_DEG * (0.5 - v)).to_radians(),
            height: 0.0,
        };
        p.extend((geodetic_to_ecef(g) - origin).as_vec3().to_array());
        n.extend(enu_frame(g).z_axis.as_vec3().to_array());
        uv.extend([u as f32, v as f32]);
    }
    let texture = film.create_albedo(4, 4);
    film.write_rgba(&texture, &[LAGOON[0], LAGOON[1], LAGOON[2], 255].repeat(16));
    let key = TileKey { id: 7, drape: 0 };
    let i: Vec<u32> = vec![0, 2, 1, 1, 2, 3];
    let entered = (le(&p), le(&n), le(&uv), le(&i));
    film.enter_with_sea(
        key,
        &TileMesh {
            origin_ecef: origin.to_array(),
            positions: &entered.0,
            normals: &entered.1,
            lifts: &[],
            uvs: &entered.2,
            indices: &entered.3,
            index_count: i.len() as u32,
            base_color_factor: [1.0; 4],
        },
        Some(texture),
        water.map(|mask| SeaTileIn { mask, coord: None }),
    )
    .expect("enter");
    (key, entered)
}

/// Two kilometres over null island, looking straight down, the tile
/// filling the picture.
fn overhead() -> BakedView {
    BakedView {
        position: [A + 2_000.0, 0.0, 0.0],
        direction: [-1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        viewport_px: [f64::from(WIDTH), f64::from(HEIGHT)],
        fovy_rad: 1.2,
    }
}

fn sea_at(time: f64) -> SeaField {
    SeaField {
        anchor: null_island(),
        swell: 2.0,
        wind_bearing_deg: 90.0,
        lips: true,
        time,
        deep: SeaField::DEEP,
        gusts: SeaField::GUSTS,
    }
}

fn draw(film: &mut FilmGpu, key: TileKey) -> Vec<u8> {
    let view = overhead();
    let camera = FrameCamera::of(&view, WIDTH as f32 / HEIGHT as f32);
    let encoder = film.render(&camera, &[key]).expect("render");
    film.queue().submit([encoder.finish()]);
    let output = film.output().clone();
    read_texture(film, &output)
}

fn read_texture(film: &FilmGpu, texture: &wgpu::Texture) -> Vec<u8> {
    let size = texture.size();
    let row = size.width * 4;
    let padded = row.div_ceil(256) * 256;
    let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(padded * size.height),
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
                bytes_per_row: Some(padded),
                rows_per_image: Some(size.height),
            },
        },
        size,
    );
    film.queue().submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    film.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let bytes = slice.get_mapped_range().expect("map range").to_vec();
    bytes
        .chunks(padded as usize)
        .flat_map(|r| r[..row as usize].to_vec())
        .collect()
}

/// The picture of one tile, under `water` and `sea`.
fn picture(water: Option<&WaterMask>, sea: Option<SeaField>) -> Option<Vec<u8>> {
    let mut film = film()?;
    let key = tile(&mut film, water);
    film.set_sea(sea);
    Some(draw(&mut film, key))
}

/// The pixel in the middle of the picture, RGB.
fn middle(rgba: &[u8]) -> [u8; 3] {
    let i = ((HEIGHT / 2) * WIDTH + WIDTH / 2) as usize * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

#[test]
fn a_tile_with_water_is_its_imagery_until_a_frame_states_a_sea() {
    let Some(plain) = picture(None, None) else {
        return;
    };
    let water = picture(Some(&WaterMask::Uniform(WaterMask::WATER)), None).expect("a device");
    assert_eq!(
        plain, water,
        "the mask alone changes nothing: no frame stated a sea"
    );
}

#[test]
fn a_stated_sea_is_drawn_over_the_water_and_is_the_frames_own() {
    let Some(plain) = picture(None, None) else {
        return;
    };
    let water = WaterMask::Uniform(WaterMask::WATER);
    let at_one = picture(Some(&water), Some(sea_at(1.0))).expect("a device");
    assert_ne!(
        middle(&plain),
        middle(&at_one),
        "the sea is drawn: {:?}",
        middle(&at_one)
    );
    // Two renderers drawing the same frame: the same bytes, every pixel.
    let again = picture(Some(&water), Some(sea_at(1.0))).expect("a device");
    assert_eq!(
        at_one, again,
        "a frame's sea is a pure function of its field"
    );
    // The next frame: another sea.
    let later = picture(Some(&water), Some(sea_at(1.5))).expect("a device");
    assert_ne!(at_one, later, "the sea moves with the frame");
}

#[test]
fn a_stated_sea_leaves_a_tile_that_is_all_land_as_it_was() {
    let Some(plain) = picture(None, None) else {
        return;
    };
    let land = picture(
        Some(&WaterMask::Uniform(WaterMask::LAND)),
        Some(sea_at(1.0)),
    )
    .expect("a device");
    assert_eq!(plain, land);
}

#[test]
fn a_tile_entered_without_its_water_ignores_a_stated_sea() {
    let Some(plain) = picture(None, None) else {
        return;
    };
    let stated = picture(None, Some(sea_at(1.0))).expect("a device");
    assert_eq!(plain, stated);
}

#[test]
fn a_tile_stitched_with_its_mesh_made_again_keeps_its_sea() {
    let Some(mut film) = film() else { return };
    let water = WaterMask::Uniform(WaterMask::WATER);
    let (key, mesh) = tile_and_mesh(&mut film, Some(&water));
    film.set_sea(Some(sea_at(1.0)));
    let before = draw(&mut film, key);
    // Stitched with a mesh of its own again, as a tile given vertices by the
    // plan is: the sea it was derived is kept with its texture.
    film.stitch(
        &key,
        Some(&TileMesh {
            origin_ecef: null_island().to_array(),
            positions: &mesh.0,
            normals: &mesh.1,
            lifts: &[],
            uvs: &mesh.2,
            indices: &mesh.3,
            index_count: 6,
            base_color_factor: [1.0; 4],
        }),
        &[],
        0.0,
    )
    .expect("stitch");
    let after = draw(&mut film, key);
    assert_eq!(before, after, "the same sea after the stitch");
}
