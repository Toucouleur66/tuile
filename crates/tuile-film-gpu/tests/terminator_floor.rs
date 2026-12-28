// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **The night ground is dark, never black, whatever shown floor a host
//! states** (`CameraResponse::shown_floor`). From space across the
//! terminator the frame is exposed for its day: the night half is lit by
//! the least light, which the floor sets: a higher floor shows it brighter,
//! and at the default it is not black. Near the ground on a moonless night
//! the frame is exposed for the night: its darkest ground is printed, and
//! is not black.
//!
//! The stills are written to `target/test-renders/terminator-floor-*.png`
//! (an artifact of the `gpu-tests` run), one pair a floor: 1/16 (an engine
//! before it), 1/64 (the default) and 1/256.

use glam::{DVec3, Vec3};
use tuile_atmosphere::AtmosphereParams;
use tuile_core::geo::{geodetic_to_ecef, Geodetic};
use tuile_film::ground::{prepared, Prepare};
use tuile_film::smoothing::Smooth;
use tuile_film::{BakedView, FrameCamera, Look, Mesh, TileKey};
use tuile_film_gpu::{FilmGpu, Settings, TileMesh};
use tuile_terrain::{Ellipsoid, GeographicTilingScheme, TileCoord};

const A: f64 = 6_378_137.0;
const WIDTH: u32 = 512;
const HEIGHT: u32 = 384;
/// Land, as imagery shows it: a muted green.
const LAND: [u8; 3] = [92, 104, 72];
const FLOORS: [(f32, &str); 3] = [
    (1.0 / 16.0, "1-16"),
    (1.0 / 64.0, "1-64"),
    (1.0 / 256.0, "1-256"),
];

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let found = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("terminator floor test"),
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

fn le<T: Copy + bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    bytemuck::cast_slice(v).to_vec()
}

fn draw(film: &mut FilmGpu, view: &BakedView, keys: &[TileKey]) -> image::RgbaImage {
    let camera = FrameCamera::of(view, WIDTH as f32 / HEIGHT as f32);
    let mut encoder = film.render(&camera, keys).expect("render");
    let row = WIDTH * 4;
    let padded = row.div_ceil(256) * 256;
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
    let bytes = slice.get_mapped_range().expect("map range").to_vec();
    let rgba: Vec<u8> = bytes
        .chunks(padded as usize)
        .flat_map(|r| r[..row as usize].to_vec())
        .collect();
    image::RgbaImage::from_raw(WIDTH, HEIGHT, rgba).expect("image")
}

fn save(picture: &image::RgbaImage, name: &str) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-renders");
    std::fs::create_dir_all(&dir).expect("create test-renders");
    let path = dir.join(name);
    picture.save(&path).expect("save png");
    eprintln!("written to {}", path.display());
}

fn luma(picture: &image::RgbaImage, x: u32, y: u32) -> f64 {
    let [r, g, b, _] = picture.get_pixel(x, y).0.map(f64::from);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn film(floor: f32, to_sun: DVec3) -> Option<FilmGpu> {
    let (device, queue) = device()?;
    let mut look = Look {
        to_sun: to_sun.normalize().as_vec3(),
        atmosphere: Some(AtmosphereParams::default()),
        glare: 0.0,
        ..Look::default()
    };
    look.camera.shown_floor = floor;
    Some(FilmGpu::new(
        device,
        queue,
        Settings {
            width: WIDTH,
            height: HEIGHT,
            supersample: 1,
            look,
        },
    ))
}

fn land(film: &mut FilmGpu) -> wgpu::Texture {
    let texture = film.create_albedo(4, 4);
    film.write_rgba(&texture, &[LAND[0], LAND[1], LAND[2], 255].repeat(16));
    texture
}

/// The ellipsoid's two root tiles, land all over.
fn the_globe(film: &mut FilmGpu) -> Vec<TileKey> {
    let mut keys = Vec::new();
    for x in 0..2 {
        let coord = TileCoord::new(0, x, 0);
        let quantized = tuile_terrain::decode(&Ellipsoid::tile(coord)).expect("decode");
        let rect = GeographicTilingScheme::default().tile_rect(coord);
        let content = tuile_terrain::to_ground(&quantized, &rect);
        let built = content.meshes.first().expect("a mesh");
        let flat3 = |v: &[[f32; 3]]| le(&v.iter().flatten().copied().collect::<Vec<_>>());
        let mesh = Mesh {
            origin_ecef: content.local_origin_ecef.to_array(),
            positions: flat3(&built.positions),
            normals: built.normals.as_deref().map(flat3).unwrap_or_default(),
            uvs: built
                .uvs
                .as_deref()
                .map(|uvs| le(&uvs.iter().flatten().copied().collect::<Vec<_>>()))
                .unwrap_or_default(),
            indices: le(&built.indices),
            index_count: built.indices.len() as u32,
            base_color_factor: [1.0; 4],
            water: None,
        };
        let (mesh, _) = prepared(
            mesh,
            Prepare {
                skirts: true,
                smooth: Smooth::Off,
            },
        );
        let texture = land(film);
        let key = TileKey { id: x, drape: 0 };
        film.enter(
            key,
            &TileMesh {
                origin_ecef: mesh.origin_ecef,
                positions: &mesh.positions,
                normals: &mesh.normals,
                uvs: &mesh.uvs,
                indices: &mesh.indices,
                index_count: mesh.index_count,
                base_color_factor: mesh.base_color_factor,
            },
            Some(texture),
        )
        .expect("enter");
        keys.push(key);
    }
    keys
}

/// From 20 000 km over the equator at 0°, the sun over 90° E: the
/// terminator down the middle of the disc, its night to the west. The
/// darkest and the mean luma of the night ground along the equator, from
/// 15° to 60° W.
fn across_the_terminator(floor: f32, name: &str) -> Option<(f64, f64)> {
    let mut film = film(floor, DVec3::new(0.0, 1.0, 0.0))?;
    let keys = the_globe(&mut film);
    let eye = DVec3::new(A + 20_000_000.0, 0.0, 0.0);
    let view = BakedView {
        position: eye.to_array(),
        direction: [-1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        viewport_px: [f64::from(WIDTH), f64::from(HEIGHT)],
        fovy_rad: 0.6,
    };
    let picture = draw(&mut film, &view, &keys);
    save(&picture, &format!("terminator-floor-{name}-space.png"));
    let camera = FrameCamera::of(&view, WIDTH as f32 / HEIGHT as f32);
    let clip = camera.view_projection();
    let mut seen = Vec::new();
    for lon in 15..=60 {
        let ground = geodetic_to_ecef(Geodetic {
            lon: -f64::from(lon).to_radians(),
            lat: 0.0,
            height: 0.0,
        });
        let at = clip * ((ground - eye).as_vec3()).extend(1.0);
        let ndc = Vec3::new(at.x / at.w, at.y / at.w, 0.0);
        let x = ((ndc.x * 0.5 + 0.5) * WIDTH as f32) as u32;
        let y = ((0.5 - ndc.y * 0.5) * HEIGHT as f32) as u32;
        seen.push(luma(&picture, x.min(WIDTH - 1), y.min(HEIGHT - 1)));
    }
    let darkest = seen.iter().copied().fold(f64::INFINITY, f64::min);
    let mean = seen.iter().sum::<f64>() / seen.len() as f64;
    Some((darkest, mean))
}

/// From 300 m over flat land, looking 30° down, the sun under the far side
/// of the Earth and no Moon: the darkest luma in the picture.
fn a_moonless_night_near_the_ground(floor: f32, name: &str) -> Option<f64> {
    let mut film = film(floor, DVec3::new(-1.0, 0.0, 0.0))?;
    // A square 40 km wide on the ground under the eye.
    let h = 20_000.0f32;
    let p = [0.0f32, -h, -h, 0.0, h, -h, 0.0, h, h, 0.0, -h, h];
    let n = [1.0f32, 0.0, 0.0].repeat(4);
    let uv = [0.0f32, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
    let i = [0u32, 1, 2, 0, 2, 3];
    let texture = land(&mut film);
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
    let (s, c) = 30f64.to_radians().sin_cos();
    let view = BakedView {
        position: [A + 300.0, 0.0, 0.0],
        direction: [-s, 0.0, c],
        up: [c, 0.0, s],
        viewport_px: [f64::from(WIDTH), f64::from(HEIGHT)],
        fovy_rad: 0.8,
    };
    let picture = draw(&mut film, &view, &[key]);
    save(&picture, &format!("terminator-floor-{name}-night.png"));
    let mut darkest = f64::INFINITY;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            darkest = darkest.min(luma(&picture, x, y));
        }
    }
    Some(darkest)
}

#[test]
#[ignore = "slow: gpu: six stills of the night ground under three shown floors, lavapipe"]
fn the_night_ground_is_dark_and_never_black_under_any_shown_floor() {
    let mut space = Vec::new();
    for (floor, name) in FLOORS {
        let Some((darkest, mean)) = across_the_terminator(floor, name) else {
            return;
        };
        let Some(night) = a_moonless_night_near_the_ground(floor, name) else {
            return;
        };
        eprintln!(
            "shown floor {name}: night side from space darkest {darkest:.1}, mean {mean:.1}; \
             moonless night near the ground darkest {night:.1} (8-bit luma)"
        );
        let figures = format!(
            "shown floor {name}: space darkest {darkest:.1} mean {mean:.1}; night darkest {night:.1}\n"
        );
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-renders");
        let mut text =
            std::fs::read_to_string(dir.join("terminator-floor.txt")).unwrap_or_default();
        if floor == FLOORS[0].0 {
            text.clear();
        }
        text += &figures;
        std::fs::write(dir.join("terminator-floor.txt"), text).expect("figures written");
        space.push((floor, darkest, mean));
        // Not black: at the default and above, the night side and the
        // moonless ground keep a level a display shows.
        if floor >= 1.0 / 64.0 {
            assert!(
                darkest >= 1.0,
                "{name}: the night side is black ({darkest})"
            );
            assert!(
                night >= 1.0,
                "{name}: the moonless ground is black ({night})"
            );
        }
    }
    // A higher floor lends the night side more light.
    for pair in space.windows(2) {
        assert!(
            pair[0].2 > pair[1].2,
            "the night side under {} ({}) is not brighter than under {} ({})",
            pair[0].0,
            pair[0].2,
            pair[1].0,
            pair[1].2
        );
    }
}
