// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Surfaces laid over the ground (a 3D Tiles tileset): they replace the
//! ground where they are drawn, whatever its depth, and the ground is
//! there where they are not; an unlit one is lit by the local vertical,
//! not by its facets.
//!
//! The camera is 1 000 m over null island looking straight down, the sun
//! straight behind it. Skipped when the machine has no adapter;
//! `TUILE_REQUIRE_GPU=1` turns the skip into a failure.

use glam::Vec3;
use tuile_film::{BakedView, FrameCamera, Imagery, Look, TileKey};
use tuile_film_gpu::{FilmGpu, Settings, Surface, TileMesh};

/// The WGS84 equatorial radius: the squares lie on the ground at null island.
const A: f64 = 6_378_137.0;
const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;
/// The ground's colour and the covering surface's, as stored.
const RED: [u8; 4] = [200, 20, 20, 255];
const BLUE: [u8; 4] = [20, 20, 200, 255];

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let found = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("covering test"),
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

/// The sun straight down the line of sight, the picture as the lights make
/// it.
fn look() -> Look {
    Look {
        to_sun: Vec3::X,
        imagery: Imagery::Decoded,
        contrast: 1.0,
        saturation: 1.0,
        ..Look::default()
    }
}

fn view() -> BakedView {
    BakedView {
        position: [A + 1000.0, 0.0, 0.0],
        direction: [-1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        viewport_px: [WIDTH as f64, HEIGHT as f64],
        fovy_rad: 0.8,
    }
}

/// One square to draw: its plane `tilt` from the ground about the Z axis
/// (0: the ground, facing up), its centre, its colour, what it is.
struct Square {
    origin: [f64; 3],
    /// Half its side, in metres.
    half: f32,
    tilt: f32,
    colour: [u8; 4],
    surface: Surface,
}

/// A square `2 × half` a side about its origin, its plane turned `tilt`
/// radians about Z from the ground's (x = 0, facing +X), with no normals:
/// its facets are what a lit material is shaded by.
fn mesh(half: f32, tilt: f32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let (sin, cos) = tilt.sin_cos();
    let corner = |y: f32, z: f32| [-y * sin, y * cos, z];
    let p: Vec<f32> = [
        corner(-half, -half),
        corner(half, -half),
        corner(half, half),
        corner(-half, half),
    ]
    .concat();
    let uv = [0.0f32, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
    let i = [0u32, 1, 2, 0, 2, 3];
    (le(&p), le(&uv), le(&i))
}

/// The picture of `squares`, tightly packed RGBA.
fn render(squares: &[Square]) -> Option<Vec<u8>> {
    let (device, queue) = device()?;
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: WIDTH,
            height: HEIGHT,
            supersample: 1,
            look: look(),
        },
    );
    let mut keys = Vec::new();
    for (at, square) in squares.iter().enumerate() {
        let (p, uv, i) = mesh(square.half, square.tilt);
        let texture = film.create_albedo(4, 4);
        film.write_rgba(&texture, &square.colour.repeat(16));
        let key = TileKey {
            id: at as u64 + 1,
            drape: 0,
        };
        let tile = TileMesh {
            origin_ecef: square.origin,
            positions: &p,
            normals: &[],
            lifts: &[],
            uvs: &uv,
            indices: &i,
            index_count: 6,
            base_color_factor: [1.0; 4],
        };
        film.enter_surface(key, &tile, Some(texture), square.surface)
            .expect("enter");
        keys.push(key);
    }
    let camera = FrameCamera::of(&view(), WIDTH as f32 / HEIGHT as f32);
    let encoder = film.render(&camera, &keys).expect("render");
    film.queue().submit([encoder.finish()]);
    Some(picture(&film))
}

fn picture(film: &FilmGpu) -> Vec<u8> {
    let padded = (WIDTH * 4).div_ceil(256) * 256;
    let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(padded * HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = film.device().create_command_encoder(&Default::default());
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
    let rows = slice.get_mapped_range().expect("map range").to_vec();
    rows.chunks(padded as usize)
        .flat_map(|row| row[..(WIDTH * 4) as usize].to_vec())
        .collect()
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
    let at = ((y * WIDTH + x) * 4) as usize;
    [rgba[at], rgba[at + 1], rgba[at + 2]]
}

fn bluer_than_red(p: [u8; 3]) -> bool {
    p[2] > p[0]
}

/// The ground fills the view; the covering surface lies 2 m *under* it,
/// the way a survey of the place and a terrain model disagree by a metre or
/// two, so that by depth the ground would win. It covers 100 m to 500 m
/// east only, the right of the picture.
fn ground_and_cover_beneath() -> [Square; 2] {
    [
        Square {
            origin: [A, 0.0, 0.0],
            half: 1500.0,
            tilt: 0.0,
            colour: RED,
            surface: Surface::Ground,
        },
        Square {
            origin: [A - 2.0, 300.0, 0.0],
            half: 200.0,
            tilt: 0.0,
            colour: BLUE,
            surface: Surface::Covering { unlit: true },
        },
    ]
}

/// Where the covering surface is drawn it replaces the ground, nearer or
/// not; where it has nothing, the ground is there.
#[test]
fn a_covering_surface_replaces_the_ground_where_it_is_drawn() {
    let Some(rgba) = render(&ground_and_cover_beneath()) else {
        return;
    };
    // East is +Y, to the right of the picture with up +Z.
    let covered = pixel(&rgba, WIDTH * 3 / 4, HEIGHT / 2);
    let bare = pixel(&rgba, WIDTH / 8, HEIGHT / 2);
    assert!(bluer_than_red(covered), "covered {covered:?}");
    assert!(
        !bluer_than_red(bare),
        "the ground where nothing covers it: {bare:?}"
    );
}

/// The same two squares, both ground: the nearer one is drawn, as always.
#[test]
fn without_a_covering_surface_the_nearer_ground_is_drawn() {
    let [ground, mut beneath] = ground_and_cover_beneath();
    beneath.surface = Surface::Ground;
    let Some(rgba) = render(&[ground, beneath]) else {
        return;
    };
    let p = pixel(&rgba, WIDTH * 3 / 4, HEIGHT / 2);
    assert!(!bluer_than_red(p), "{p:?}");
}

/// A face turned from the sun, unlit, comes out as the flat ground of the
/// same colour does: lit by the local vertical, not by its facet. Lit, it
/// is darker.
#[test]
fn an_unlit_surface_is_lit_by_the_vertical_not_by_its_facets() {
    let grey = [120, 120, 120, 255];
    let one = |tilt: f32, surface: Surface| {
        render(&[Square {
            origin: [A, 0.0, 0.0],
            half: 200.0,
            tilt,
            colour: grey,
            surface,
        }])
        .map(|rgba| pixel(&rgba, WIDTH / 2, HEIGHT / 2))
    };
    let turned = std::f32::consts::FRAC_PI_4;
    let Some(flat) = one(0.0, Surface::Ground) else {
        return;
    };
    let unlit = one(turned, Surface::Covering { unlit: true }).expect("an adapter");
    let lit = one(turned, Surface::Covering { unlit: false }).expect("an adapter");
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2);
    assert!(near(unlit, flat), "unlit {unlit:?}, flat {flat:?}");
    assert!(lit[0] + 8 < flat[0], "lit {lit:?}, flat {flat:?}");
}
