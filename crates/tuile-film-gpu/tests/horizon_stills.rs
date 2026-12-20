// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Stills of the horizon over imaged relief: the made-up relief of
//! `apparent_sun.rs` (ridges west of the meridian, hills, a 3 000 m
//! summit), each tile imaged with made-up imagery worked out from where it
//! is — parcels of fields, woods, a river, rock and snow with height —
//! at the dark values of satellite imagery that the look's `reflectance`
//! is calibrated for. Seen from 10 km and from the summit, at noon and
//! under a low sun, and from 10 km looking 30° down: what the veil over
//! the ground does under the horizon and at it.
//!
//! Probes: run with `--ignored --nocapture`, `STILLS` the directory the
//! PNGs are written to.

use glam::DVec3;
use tuile_atmosphere::AtmosphereParams;
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};
use tuile_film::ground::{prepared, Prepare};
use tuile_film::smoothing::Smooth;
use tuile_film::{BakedView, FrameCamera, Look, Mesh, TileKey};
use tuile_film_gpu::{FilmGpu, Settings, TileMesh};
use tuile_terrain::{GeoRect, GeographicTilingScheme, HeightfieldSource, Heights, TileCoord};

const WIDTH: u32 = 960;
const HEIGHT: u32 = 540;

/// Kilometres a degree of longitude and of latitude at 45° north.
const KM_LON: f64 = 78.85;
const KM_LAT: f64 = 111.13;

/// The footprint of the relief, degrees: west, south, east, north.
const FOOTPRINT: [f64; 4] = [-1.6, 44.3, 0.4, 45.6];

/// Where the summit stands, degrees, and its height.
const SUMMIT: (f64, f64, f64) = (0.0, 44.85, 3_000.0);

/// The relief: ridges running north and south west of the meridian, lower
/// hills by the eye, the summit south of it, tapered to nought at the
/// footprint's edges.
struct Relief;

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Heights for Relief {
    fn height(&self, lon_deg: f64, lat_deg: f64) -> f64 {
        let [west, south, east, north] = FOOTPRINT;
        // Five kilometres of taper inside each edge.
        let taper = smoothstep(west, west + 5.0 / KM_LON, lon_deg)
            * smoothstep(east, east - 5.0 / KM_LON, lon_deg)
            * smoothstep(south, south + 5.0 / KM_LAT, lat_deg)
            * smoothstep(north, north - 5.0 / KM_LAT, lat_deg);
        if taper == 0.0 {
            return 0.0;
        }
        let x = lon_deg * KM_LON;
        let y = (lat_deg - 45.0) * KM_LAT;
        let gauss = |d: f64, s: f64| (-(d * d) / (2.0 * s * s)).exp();
        let mut h = 0.0;
        for (x0, height, sigma, wave) in [
            (-12.0, 300.0, 2.0, 5.0),
            (-25.0, 600.0, 2.5, 7.0),
            (-42.0, 1_200.0, 3.0, 9.0),
            (-65.0, 2_000.0, 4.0, 11.0),
            (-95.0, 1_500.0, 4.0, 13.0),
        ] {
            h += height * gauss(x - x0, sigma) * (0.75 + 0.25 * (y / wave).sin());
        }
        // Hills over the plain west of the eye.
        if x < -2.0 {
            h += 180.0 * ((x / 3.1).sin() * (y / 2.3).sin()).powi(2) * smoothstep(-2.0, -6.0, x);
        }
        let (sx, sy) = ((lon_deg - SUMMIT.0) * KM_LON, (lat_deg - SUMMIT.1) * KM_LAT);
        h += SUMMIT.2 * gauss((sx * sx + sy * sy).sqrt(), 4.0);
        h * taper
    }

    fn footprint(&self) -> GeoRect {
        let [west, south, east, north] = FOOTPRINT.map(f64::to_radians);
        GeoRect {
            west,
            south,
            east,
            north,
        }
    }
}

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("horizon stills"),
                ..Default::default()
            })
            .await
            .ok()
    })
}

fn le<T: Copy + bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    bytemuck::cast_slice(v).to_vec()
}

fn ground_at(lon_deg: f64, lat_deg: f64, height: f64) -> DVec3 {
    geodetic_to_ecef(Geodetic {
        lon: lon_deg.to_radians(),
        lat: lat_deg.to_radians(),
        height,
    })
}

/// Towards azimuth `az` (from north, east positive) and elevation `el`,
/// degrees, at a point.
fn towards(lon_deg: f64, lat_deg: f64, az: f64, el: f64) -> DVec3 {
    let enu = enu_frame(Geodetic {
        lon: lon_deg.to_radians(),
        lat: lat_deg.to_radians(),
        height: 0.0,
    });
    let (a, e) = (az.to_radians(), el.to_radians());
    enu.x_axis * a.sin() * e.cos() + enu.y_axis * a.cos() * e.cos() + enu.z_axis * e.sin()
}

/// The tiles of the quadtree a camera at `eye` draws: each split while it
/// is near the eye for its size, down to `max_level`.
fn cut(eye: DVec3, max_level: u32) -> Vec<TileCoord> {
    let scheme = GeographicTilingScheme::default();
    let mut out = Vec::new();
    let mut todo = vec![TileCoord::new(0, 0, 0), TileCoord::new(0, 1, 0)];
    while let Some(c) = todo.pop() {
        let rect = scheme.tile_rect(c);
        let (lon, lat) = rect.center();
        let centre = geodetic_to_ecef(Geodetic {
            lon,
            lat,
            height: 0.0,
        });
        let size = 6.371e6 * ((rect.east - rect.west) * lat.cos()).hypot(rect.north - rect.south);
        if c.level < max_level && eye.distance(centre) < 2.5 * size {
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                todo.push(TileCoord::new(c.level + 1, 2 * c.x + dx, 2 * c.y + dy));
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn mesh_of(source: &HeightfieldSource<Relief>, coord: TileCoord) -> Mesh {
    let bytes = source.tile(coord).expect("a tile");
    let quantized = tuile_terrain::decode(&bytes).expect("decode");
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

/// The side of each tile's made-up imagery, texels.
const IMAGERY: u32 = 128;

/// A hash of two integers to [0, 1).
fn hash(x: i64, y: i64) -> f64 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// The made-up imagery's colour at a place, display bytes: parcels about
/// a kilometre across, fields of four crops and woods, a river winding
/// north to south, rock over 1 800 m and snow over 2 600 m.
fn imaged(lon_deg: f64, lat_deg: f64) -> [u8; 3] {
    const FIELDS: [[u8; 3]; 5] = [
        [62, 55, 35],
        [35, 48, 25],
        [45, 36, 27],
        [52, 54, 30],
        [18, 26, 15],
    ];
    let h = Relief.height(lon_deg, lat_deg);
    if h > 2_600.0 {
        return [150, 150, 155];
    }
    if h > 1_800.0 {
        return [52, 50, 48];
    }
    let (x, y) = (lon_deg * KM_LON, (lat_deg - 45.0) * KM_LAT);
    let river = 0.6 * (y / 7.0).sin() + 0.3 * (y / 2.3).sin() - 6.0 - x;
    if river.abs() < 0.08 {
        return [12, 18, 25];
    }
    // Parcels: a jittered grid of about 1.1 km by 0.8 km.
    let (gx, gy) = ((x / 1.1).floor() as i64, (y / 0.8).floor() as i64);
    let pick = hash(gx, gy);
    let wood = hash(gx / 4, gy / 4) > 0.7;
    let c = if wood {
        FIELDS[4]
    } else {
        FIELDS[(pick * 4.0) as usize % 4]
    };
    // A little texture inside each parcel: rows of a field.
    let rows = 0.92 + 0.08 * ((x * 40.0 + pick * 10.0).sin());
    c.map(|v| (f64::from(v) * rows).round().clamp(0.0, 255.0) as u8)
}

fn imagery_of(coord: TileCoord) -> Vec<u8> {
    let rect = GeographicTilingScheme::default().tile_rect(coord);
    let mut rgba = Vec::with_capacity((IMAGERY * IMAGERY * 4) as usize);
    for j in 0..IMAGERY {
        for i in 0..IMAGERY {
            let u = (f64::from(i) + 0.5) / f64::from(IMAGERY);
            let v = (f64::from(j) + 0.5) / f64::from(IMAGERY);
            let lon = (rect.west + (rect.east - rect.west) * u).to_degrees();
            let lat = (rect.north - (rect.north - rect.south) * v).to_degrees();
            let c = imaged(lon, lat);
            rgba.extend([c[0], c[1], c[2], 255]);
        }
    }
    rgba
}

/// A still: where the eye is and where it looks, and the sun.
struct Still {
    name: &'static str,
    eye: DVec3,
    direction: DVec3,
    fovy_deg: f64,
    to_sun: DVec3,
}

/// The tangent's elevation from `height` over a sphere of the Earth's
/// mean radius, degrees: the horizon's dip.
fn dip(height: f64) -> f64 {
    -(6.371e6 / (6.371e6 + height)).acos().to_degrees()
}

fn stills() -> Vec<Still> {
    let high = ground_at(0.3, 45.0, 10_000.0);
    // Two hundred metres over the summit: a camera's near plane is a
    // twentieth of its height (`NEAR_FRACTION`), and from 2 m a frame
    // looking down cut the summit's own top away and showed its slopes
    // from inside.
    let summit = ground_at(SUMMIT.0, SUMMIT.1, SUMMIT.2 + 200.0);
    let noon = |lon: f64, lat: f64| towards(lon, lat, 180.0, 60.0);
    let low = |lon: f64, lat: f64| towards(lon, lat, 220.0, 5.0);
    // From 10 km the horizon a fifth of the frame from its top.
    let level = dip(10_000.0) - 12.0;
    let from_summit = dip(SUMMIT.2) - 8.0;
    vec![
        Still {
            name: "high-10km-noon",
            eye: high,
            direction: towards(0.3, 45.0, 270.0, level),
            fovy_deg: 40.0,
            to_sun: noon(0.3, 45.0),
        },
        Still {
            name: "high-10km-low-sun",
            eye: high,
            direction: towards(0.3, 45.0, 270.0, level),
            fovy_deg: 40.0,
            to_sun: low(0.3, 45.0),
        },
        Still {
            name: "summit-noon",
            eye: summit,
            direction: towards(SUMMIT.0, SUMMIT.1, 280.0, from_summit),
            fovy_deg: 40.0,
            to_sun: noon(SUMMIT.0, SUMMIT.1),
        },
        Still {
            name: "summit-low-sun",
            eye: summit,
            direction: towards(SUMMIT.0, SUMMIT.1, 280.0, from_summit),
            fovy_deg: 40.0,
            to_sun: low(SUMMIT.0, SUMMIT.1),
        },
        Still {
            name: "high-10km-30-down-low-sun",
            eye: high,
            direction: towards(0.3, 45.0, 270.0, -30.0),
            fovy_deg: 40.0,
            to_sun: low(0.3, 45.0),
        },
    ]
}

fn draw(still: &Still, source: &HeightfieldSource<Relief>) -> Option<image::RgbaImage> {
    let (device, queue) = device()?;
    let look = Look {
        to_sun: still.to_sun.as_vec3(),
        atmosphere: Some(AtmosphereParams::default()),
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
    let mut keys = Vec::new();
    for (id, coord) in cut(still.eye, 11).into_iter().enumerate() {
        let (mesh, _) = prepared(
            mesh_of(source, coord),
            Prepare {
                skirts: true,
                smooth: Smooth::Off,
            },
        );
        let texture = film.create_albedo(IMAGERY, IMAGERY);
        film.write_rgba(&texture, &imagery_of(coord));
        let key = TileKey {
            id: id as u64,
            drape: 0,
        };
        film.enter(
            key,
            &TileMesh {
                origin_ecef: mesh.origin_ecef,
                positions: &mesh.positions,
                normals: &mesh.normals,
                lifts: &[],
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
    let zenith = still.eye.normalize();
    let f = still.direction.normalize();
    let up = (zenith - f * f.dot(zenith)).normalize();
    let view = BakedView {
        position: still.eye.to_array(),
        direction: f.to_array(),
        up: up.to_array(),
        viewport_px: [f64::from(WIDTH), f64::from(HEIGHT)],
        fovy_rad: still.fovy_deg.to_radians(),
    };
    let camera = FrameCamera::of(&view, WIDTH as f32 / HEIGHT as f32);
    let encoder = film.render(&camera, &keys).expect("render");
    film.queue().submit([encoder.finish()]);
    Some(read(&film))
}

fn read(film: &FilmGpu) -> image::RgbaImage {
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

#[test]
#[ignore = "stills: the horizon over imaged relief, PNGs, a minute or two on a GPU"]
fn stills_of_the_horizon_over_imaged_relief() {
    let dir = std::env::var_os("STILLS").map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/test-renders/horizon-stills")
        },
        std::path::PathBuf::from,
    );
    std::fs::create_dir_all(&dir).expect("create the stills' directory");
    let source = HeightfieldSource::new(Relief, 11);
    for still in stills() {
        let Some(picture) = draw(&still, &source) else {
            eprintln!("SKIP: no adapter");
            return;
        };
        let path = dir.join(format!("{}.png", still.name));
        picture.save(&path).expect("save png");
        println!("wrote {}", path.display());
    }
}
