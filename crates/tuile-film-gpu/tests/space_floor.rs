// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The night floor is the air's own light: a line of sight from above the
//! air that leaves it shows none of it, one that crosses the air keeps it.

use glam::DVec3;
use tuile_atmosphere::AtmosphereParams;
use tuile_core::geo::{geodetic_to_ecef, Geodetic};
use tuile_film::ground::{prepared, Prepare};
use tuile_film::smoothing::Smooth;
use tuile_film::{BakedView, FrameCamera, Look, Mesh, TileKey};
use tuile_film_gpu::{FilmGpu, Settings, TileMesh};
use tuile_terrain::{Ellipsoid, GeographicTilingScheme, TileCoord};

/// The eye's height over the ground, in metres.
const EYE_HEIGHT_M: f64 = 30_000_000.0;

/// The Earth's equatorial radius, metres (WGS 84).
const EQUATOR_M: f64 = 6_378_137.0;

/// A dark sea, as the imagery has one.
const SEA: [u8; 3] = [14, 36, 52];

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let found = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("space floor test"),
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
fn draw(film: &mut FilmGpu, view: &BakedView, selection: &[TileKey]) -> image::RgbaImage {
    let aspect = (view.viewport_px[0] / view.viewport_px[1]) as f32;
    let camera = FrameCamera::of(view, aspect);
    let encoder = film.render(&camera, selection).expect("render");
    film.queue().submit([encoder.finish()]);
    let texture = film.output().clone();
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
    let rgba: Vec<u8> = bytes
        .chunks(padded as usize)
        .flat_map(|r| r[..row as usize].to_vec())
        .collect();
    image::RgbaImage::from_raw(size.width, size.height, rgba).expect("image")
}
fn save(picture: &image::RgbaImage, name: &str) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-renders");
    std::fs::create_dir_all(&dir).expect("create test-renders");
    let path = dir.join(name);
    picture.save(&path).expect("save png");
    eprintln!("written to {}", path.display());
}

fn le<T: Copy + bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    bytemuck::cast_slice(v).to_vec()
}

fn ellipsoid_mesh(coord: TileCoord) -> Mesh {
    let quantized = tuile_terrain::decode(&Ellipsoid::tile(coord)).expect("decode");
    let rect = GeographicTilingScheme::default().tile_rect(coord);
    let content = tuile_terrain::to_ground(&quantized, &rect);
    let built = content.meshes.first().expect("a mesh");
    let flat3 = |values: &[[f32; 3]]| le(&values.iter().flatten().copied().collect::<Vec<_>>());
    Mesh {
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
    }
}

/// The ellipsoid's two root tiles, a dark sea, entered into `film`.
fn enter_the_roots(film: &mut FilmGpu) -> Vec<TileKey> {
    let mut keys = Vec::new();
    for x in 0..2 {
        let (mesh, _) = prepared(
            ellipsoid_mesh(TileCoord::new(0, x, 0)),
            Prepare {
                skirts: true,
                smooth: Smooth::Off,
            },
        );
        let texture = film.create_albedo(4, 4);
        film.write_rgba(&texture, &[SEA[0], SEA[1], SEA[2], 255].repeat(16));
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

fn unit_towards(lon_deg: f64, lat_deg: f64) -> DVec3 {
    geodetic_to_ecef(Geodetic {
        lon: lon_deg.to_radians(),
        lat: lat_deg.to_radians(),
        height: 0.0,
    })
    .normalize()
}

fn luma(picture: &image::RgbaImage, x: u32, y: u32) -> f64 {
    let [r, g, b, _] = picture.get_pixel(x, y).0.map(f64::from);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// From 30 000 km over the equator at night, the sun behind the planet: a
/// long lens on the limb, east of the eye in the equator's plane, its
/// middle row 100 km over the ground. Along its middle column a line of
/// sight that leaves the air, 300 km over the limb, shows no night floor —
/// black; one through the air, grazing 25 km over the ground, keeps all of
/// it — as bright as the night side under it, 50 km under the limb.
#[test]
fn a_line_of_sight_leaving_the_air_shows_no_night_floor() {
    const WIDTH: u32 = 256;
    const HEIGHT: u32 = 384;
    // Some 1.9 km a pixel at the limb.
    const FOVY_RAD: f64 = 0.02;
    let eye_unit = unit_towards(10.0, 0.0);
    let eye = geodetic_to_ecef(Geodetic {
        lon: 10f64.to_radians(),
        lat: 0.0,
        height: EYE_HEIGHT_M,
    });
    let distance = eye.length();
    let east = DVec3::Z.cross(eye_unit).normalize();
    // The angle off the planet's centre a line grazing `a` metres over the
    // equator is at.
    let off = |a: f64| ((EQUATOR_M + a) / distance).asin();
    let middle = off(100_000.0);
    let direction = (-eye_unit * middle.cos() + east * middle.sin()).normalize();
    // Up on the picture: away from the planet's centre, in the equator's plane.
    let up = (east - direction * east.dot(direction)).normalize();
    let view = BakedView {
        position: eye.to_array(),
        direction: direction.to_array(),
        up: up.to_array(),
        viewport_px: [f64::from(WIDTH), f64::from(HEIGHT)],
        fovy_rad: FOVY_RAD,
    };
    let pixel = 2.0 * (FOVY_RAD / 2.0).tan() / f64::from(HEIGHT);
    // The row a line grazing `a` metres over the ground is drawn on: rows
    // run down the picture, the planet's centre is down.
    let row_of = |a: f64| -> u32 {
        let rows = (off(a) - middle).tan() / pixel;
        (f64::from(HEIGHT) / 2.0 - rows).round() as u32
    };
    let Some((device, queue)) = device() else {
        return;
    };
    let look = Look {
        to_sun: (-eye_unit).as_vec3(),
        atmosphere: Some(AtmosphereParams::default()),
        glare: 0.0,
        ..Look::default()
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: WIDTH,
            height: HEIGHT,
            supersample: 1,
            look,
        },
    );
    let keys = enter_the_roots(&mut film);
    let picture = draw(&mut film, &view, &keys);
    save(&picture, "space-floor-limb.png");
    let read = |a: f64| luma(&picture, WIDTH / 2, row_of(a));
    let (space, air, ground) = (read(300_000.0), read(25_000.0), read(-50_000.0));
    eprintln!(
        "300 km over the limb {space:.1}, 25 km {air:.1}, 50 km under it {ground:.1} \
         (rows {} {} {})",
        row_of(300_000.0),
        row_of(25_000.0),
        row_of(-50_000.0)
    );
    // The night floor shown is a sixty-fourth of what noon shows by
    // default (`CameraResponse::shown_floor`): about 4.5 of 255 here, where
    // black is nought.
    assert!(ground > 2.0, "the night side shows its floor: {ground:.1}");
    assert!(
        air >= ground - 1.0,
        "a line through the air keeps the night floor: {air:.1} against {ground:.1}"
    );
    assert!(
        space <= 0.5,
        "a line that leaves the air shows no night floor: {space:.1}"
    );
}
