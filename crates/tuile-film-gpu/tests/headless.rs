// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The film pipeline on a real GPU, against numbers worked out by hand.
//!
//! A flat square of one colour, seen face-on with the sun straight behind the
//! camera: every pixel on it must come out as the look's formula says, every
//! pixel off it as the sky. Skipped when the machine has no adapter.

use glam::Vec3;
use tuile_film::{
    BakedView, Eye, FrameCamera, Haze, Imagery, Look, OverlayBlend, OverlayDepth, OverlayEyes,
    OverlayMesh, OverlayShadow, Stereo, TileKey,
};
use tuile_film_gpu::{FilmGpu, Settings, Shot, TileMesh};

/// The WGS84 equatorial radius: the square sits on the ground at null island.
const A: f64 = 6_378_137.0;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("film test"),
                ..Default::default()
            })
            .await
            .ok()
    })
}

fn le<T: Copy + bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    bytemuck::cast_slice(v).to_vec()
}

/// A square in the plane x = 0 of its tile, 400 m a side, facing +X.
fn square() -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let p = [
        0.0f32, -200.0, -200.0, 0.0, 200.0, -200.0, 0.0, 200.0, 200.0, 0.0, -200.0, 200.0,
    ];
    let n = [1.0f32, 0.0, 0.0].repeat(4);
    let uv = [0.0f32, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
    let i = [0u32, 1, 2, 0, 2, 3];
    (le(&p), le(&n), le(&uv), le(&i))
}

fn view() -> BakedView {
    BakedView {
        position: [A + 1000.0, 0.0, 0.0],
        direction: [-1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        viewport_px: [64.0, 48.0],
        fovy_rad: 0.8,
    }
}

fn read(
    film: &FilmGpu,
    buffer_of: impl FnOnce(&mut wgpu::CommandEncoder) -> (wgpu::Buffer, u64),
) -> Vec<u8> {
    let mut encoder = film.device().create_command_encoder(&Default::default());
    let (buffer, _) = buffer_of(&mut encoder);
    film.queue().submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    film.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    slice.get_mapped_range().expect("map range").to_vec()
}

fn oetf(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn eotf(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

struct Rendered {
    rgba: Vec<u8>,
    i420: Vec<u8>,
    width: u32,
}

fn render(look: Look, albedo_srgb: [u8; 4], supersample: u32) -> Option<Rendered> {
    render_squares(look, &[(0.0, albedo_srgb)], supersample)
}

/// Squares of one colour each, centred `y` metres east of the nadir.
fn render_squares(look: Look, squares: &[(f64, [u8; 4])], supersample: u32) -> Option<Rendered> {
    let (device, queue) = device()?;
    let (width, height) = (64, 48);
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width,
            height,
            supersample,
            look,
        },
    );
    let (p, n, uv, i) = square();
    let mut keys = Vec::new();
    for (at, (y, albedo_srgb)) in squares.iter().enumerate() {
        let texture = film.create_albedo(4, 4);
        film.write_rgba(&texture, &albedo_srgb.repeat(16));
        let key = TileKey {
            id: at as u64 + 1,
            drape: 0,
        };
        film.enter(
            key,
            &TileMesh {
                origin_ecef: [A, *y, 0.0],
                positions: &p,
                normals: &n,
                uvs: &uv,
                indices: &i,
                index_count: 6,
                base_color_factor: [1.0; 4],
            },
            Some(texture),
        )
        .expect("enter");
        keys.push(key);
    }
    let camera = FrameCamera::of(&view(), width as f32 / height as f32);
    let mut encoder = film.render(&camera, &keys).expect("render");
    film.encode_i420(&mut encoder).expect("i420");
    film.queue().submit([encoder.finish()]);

    let rgba = picture(&film);
    let i420 = read(&film, |e| {
        let size = film.i420_planes().size();
        let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        e.copy_buffer_to_buffer(film.i420_planes(), 0, &buffer, 0, size);
        (buffer, size)
    });
    Some(Rendered { rgba, i420, width })
}

/// The picture the last frame submitted left, tightly packed.
fn picture(film: &FilmGpu) -> Vec<u8> {
    let (width, height) = (film.settings().width, film.settings().height);
    let padded = (width * 4).div_ceil(256) * 256;
    let rgba = read(film, |e| {
        let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(padded * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        e.copy_texture_to_buffer(
            film.output().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            film.output().size(),
        );
        (buffer, 0)
    });
    rgba.chunks(padded as usize)
        .flat_map(|row| row[..(width * 4) as usize].to_vec())
        .collect()
}

fn pixel(r: &Rendered, x: u32, y: u32) -> [u8; 3] {
    let at = ((y * r.width + x) * 4) as usize;
    [r.rgba[at], r.rgba[at + 1], r.rgba[at + 2]]
}

fn close(found: [u8; 3], wanted: [f32; 3]) -> bool {
    found
        .iter()
        .zip(wanted)
        .all(|(f, w)| (f32::from(*f) - w * 255.0).abs() <= 2.0)
}

/// The sun straight down the camera's line of sight, so cos θ = 1, and
/// the picture left as the lights make it: its contrast and saturation are
/// tested apart.
fn look() -> Look {
    Look {
        to_sun: Vec3::X,
        imagery: Imagery::Decoded,
        contrast: 1.0,
        saturation: 1.0,
        ..Look::default()
    }
}

/// The picture's own contrast and saturation come after the lights and the
/// exposure: luminance to a power about middle grey, then what is not
/// luminance scaled.
#[test]
fn the_pictures_contrast_and_saturation_come_after_the_exposure() {
    let graded = Look {
        contrast: 1.5,
        saturation: 0.7,
        ..look()
    };
    let Some(r) = render(graded, [90, 60, 30, 255], 2) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let mut lit = [0.0f32; 3];
    for c in 0..3 {
        let a = eotf(f32::from([90u8, 60, 30][c]) / 255.0);
        lit[c] = a * (graded.world[c] + graded.sun[c]) * graded.exposure_scale();
    }
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let by = (luma(lit) / 0.18).powf(graded.contrast - 1.0);
    let lit = lit.map(|v| v * by);
    let y = luma(lit);
    let wanted = lit.map(|v| oetf(y + (v - y) * graded.saturation));
    let centre = pixel(&r, 32, 24);
    assert!(
        close(centre, wanted),
        "centre {centre:?}, wanted {:?}",
        wanted.map(|c| c * 255.0)
    );
    // And it is not what the lights alone give.
    let plain = render(look(), [90, 60, 30, 255], 2).expect("an adapter");
    assert_ne!(pixel(&plain, 32, 24), centre);
}

#[test]
fn the_square_is_shaded_by_the_look_and_the_rest_is_sky() {
    let Some(r) = render(look(), [90, 60, 30, 255], 2) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let look = look();
    let expected = |albedo: [u8; 3]| {
        let mut out = [0.0; 3];
        for c in 0..3 {
            let a = eotf(f32::from(albedo[c]) / 255.0);
            let radiance = a * (look.world[c] + look.sun[c]);
            out[c] = oetf(radiance * look.exposure_scale());
        }
        out
    };
    let centre = pixel(&r, 32, 24);
    let wanted = expected([90, 60, 30]);
    assert!(
        close(centre, wanted),
        "centre {centre:?}, wanted {:?}",
        wanted.map(|c| c * 255.0)
    );

    // The sky is brighter than white here, and is rolled off like any
    // highlight: its luminance bent towards white, its colour kept.
    let sky = look.world * look.exposure_scale();
    let lit = 0.2126 * sky.x + 0.7152 * sky.y + 0.0722 * sky.z;
    let knee = 0.5;
    let bent = if lit > knee {
        (knee + (1.0 - knee) * ((lit - knee) / (1.0 - knee)).tanh()) / lit
    } else {
        1.0
    };
    let sky = [oetf(sky.x * bent), oetf(sky.y * bent), oetf(sky.z * bent)];
    for (x, y) in [(0, 0), (63, 0), (0, 47), (63, 47)] {
        let corner = pixel(&r, x, y);
        assert!(
            close(corner, sky),
            "corner ({x},{y}) {corner:?} is not sky {:?}",
            sky.map(|c| c * 255.0)
        );
    }
}

#[test]
fn i420_luma_matches_the_picture() {
    let Some(r) = render(look(), [90, 60, 30, 255], 1) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let c = pixel(&r, 32, 24).map(|v| f32::from(v) / 255.0);
    let y = 16.0 + 219.0 * (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]);
    let found = r.i420[(24 * r.width + 32) as usize];
    assert!((f32::from(found) - y).abs() <= 1.0, "Y {found}, wanted {y}");
    assert_eq!(r.i420.len(), (64 * 48 * 3 / 2) as usize);
}

/// Two tiles, two colours: each tile's pixels must be shaded with its own
/// texture, which only holds if binning gives each tile its own run of the
/// pixel list.
#[test]
fn each_tile_resolves_its_own_pixels() {
    let squares = [(-250.0, [220, 30, 30, 255]), (250.0, [30, 30, 220, 255])];
    let Some(r) = render_squares(look(), &squares, 1) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    // Camera right is +Y: the west square is on the left.
    let left = pixel(&r, 18, 24);
    let right = pixel(&r, 46, 24);
    assert!(left[0] > 2 * left[2], "left {left:?} should be red");
    assert!(right[2] > 2 * right[0], "right {right:?} should be blue");
}

/// Lit as stored, the texture's sRGB values are taken for linear ones: the
/// square comes out at its stored value times the light, with no curve
/// undone first.
#[test]
fn imagery_lit_as_stored_skips_the_srgb_decode() {
    let look = Look {
        imagery: Imagery::AsStored,
        ..look()
    };
    let Some(r) = render(look, [30, 15, 5, 255], 1) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let mut wanted = [0.0; 3];
    for (c, v) in [30u8, 15, 5].into_iter().enumerate() {
        let radiance = f32::from(v) / 255.0 * (look.world[c] + look.sun[c]);
        wanted[c] = oetf(radiance * look.exposure_scale());
    }
    let centre = pixel(&r, 32, 24);
    assert!(
        close(centre, wanted),
        "centre {centre:?}, wanted {:?}",
        wanted.map(|c| c * 255.0)
    );
}

/// A texture of noise that is the same every run.
fn noise(side: u32, seed: u32) -> Vec<u8> {
    let mut state = seed | 1;
    (0..side * side * 4)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            // Opaque: an imagery tile is.
            if i % 4 == 3 {
                255
            } else {
                (state >> 8) as u8
            }
        })
        .collect()
}

/// A drape composed on the GPU is the drape the bake composes: the same
/// layers, in the same order, at the same size, give the same texels — to
/// within one step of a byte, which is how far two machines' arithmetic may
/// part on a value that falls on a boundary.
#[test]
fn a_drape_composed_on_the_gpu_is_the_bakes() {
    use std::sync::Arc;
    use tuile_core::content::DecodedTexture;
    use tuile_core::raster::{bake_layers, ImageryCoord, ImageryLayer};
    use tuile_film_gpu::DrapeLayer;

    let Some((device, queue)) = device() else {
        eprintln!("no adapter: skipped");
        return;
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: 64,
            height: 48,
            supersample: 1,
            look: Look::default(),
        },
    );

    // A floor under everything, then three tiles of a finer level laid in
    // quarters, with a quarter the floor alone covers; placements that land
    // between texels, so the filtering is exercised and not only the masks.
    let side = 96u32;
    /// A layer: texels a side, noise seed, coverage, translation, scale.
    type Layer = (u32, u32, [f32; 4], [f32; 2], [f32; 2]);
    let stack: [Layer; 4] = [
        (16, 1, [0.0, 0.0, 1.0, 1.0], [0.21, 0.37], [0.4, 0.33]),
        (32, 2, [0.0, 0.0, 0.5, 0.5], [0.0, 0.0], [2.0, 2.0]),
        (32, 3, [0.5, 0.0, 1.0, 0.5], [-1.0, 0.0], [2.0, 2.0]),
        (24, 4, [0.0, 0.5, 0.5, 1.0], [0.013, -0.97], [1.93, 1.97]),
    ];
    let base = [0.2, 0.4, 0.6, 1.0];

    let mut cpu_layers = Vec::new();
    let mut gpu_layers = Vec::new();
    for (texels, seed, coverage, translation, scale) in stack {
        let rgba8 = noise(texels, seed);
        let texture = film.create_imagery(texels, texels);
        film.write_rgba(&texture, &rgba8);
        gpu_layers.push(DrapeLayer {
            texture,
            coverage,
            translation,
            scale,
            grade: Default::default(),
            field: None,
        });
        cpu_layers.push(ImageryLayer {
            source: 0,
            coord: ImageryCoord {
                level: 0,
                x: 0,
                y: 0,
            },
            texture: Arc::new(DecodedTexture::from_rgba8(texels, texels, rgba8)),
            coverage,
            translation,
            scale,
        });
    }
    let wanted = bake_layers(&cpu_layers, base, (side, side));

    let albedo = film.create_albedo(side, side);
    film.compose(&albedo, base, gpu_layers);
    let row = (side * 4).next_multiple_of(256);
    // The drape is recorded, and read back, in one submission.
    let mut pending = film.device().create_command_encoder(&Default::default());
    film.record_pending(&mut pending);
    film.queue().submit([pending.finish()]);
    let got = read(&film, |encoder| {
        let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row * side),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            albedo.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(side),
                },
            },
            albedo.size(),
        );
        (buffer, 0)
    });

    let (mut apart, mut worst) = (0usize, 0u8);
    for y in 0..side as usize {
        for x in 0..side as usize * 4 {
            let (g, c) = (
                got[y * row as usize + x],
                wanted.rgba8().unwrap()[y * side as usize * 4 + x],
            );
            let d = g.abs_diff(c);
            apart += usize::from(d > 0);
            worst = worst.max(d);
        }
    }
    let values = (side * side * 4) as usize;
    assert!(worst <= 1, "a texel is {worst} away from the bake's");
    assert!(
        apart * 100 <= values,
        "{apart} of {values} values differ from the bake's"
    );
    // And it is not the base colour everywhere: the layers were written.
    let base_only = wanted
        .rgba8()
        .unwrap()
        .chunks(4)
        .filter(|p| p[..3] == [51, 102, 153])
        .count();
    assert!(
        base_only < (side * side) as usize / 2,
        "{base_only} texels are bare"
    );
}

/// A level's grade is applied in linear light to every texel of the layer,
/// as the reference does it: black point, gain, contrast, saturation.
#[test]
fn a_layer_is_composed_at_its_levels_grade() {
    use tuile_film_gpu::{DrapeLayer, LayerGrade};

    let Some((device, queue)) = device() else {
        eprintln!("no adapter: skipped");
        return;
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: 64,
            height: 48,
            supersample: 1,
            look: Look::default(),
        },
    );
    // Flat tiles, so that the filtering has nothing to say and what comes
    // back is the grade alone; dark, middling, and bright enough to clip.
    let side = 32u32;
    let row = (side * 4).next_multiple_of(256);
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let grades = [
        // A gain alone, one channel left as it is.
        LayerGrade {
            gain: [2.0, 0.5, 1.0],
            ..LayerGrade::IDENTITY
        },
        // Everything at once.
        LayerGrade {
            black: [0.01, 0.004, -0.006],
            gain: [2.4, 2.1, 1.6],
            contrast: 1.2,
            pivot: 0.2,
            saturation: 1.3,
        },
    ];
    for (n, grade) in grades.into_iter().enumerate() {
        let (mut worst, mut moved) = (0u8, 0usize);
        for stored in [[12u8, 40, 7], [90, 130, 201], [230, 250, 66]] {
            let rgba8: Vec<u8> = (0..side * side)
                .flat_map(|_| [stored[0], stored[1], stored[2], 255])
                .collect();
            let texture = film.create_imagery(side, side);
            film.write_rgba(&texture, &rgba8);
            let albedo = film.create_albedo(side, side);
            film.compose(
                &albedo,
                [0.0, 0.0, 0.0, 1.0],
                vec![DrapeLayer {
                    texture,
                    coverage: [0.0, 0.0, 1.0, 1.0],
                    translation: [0.0, 0.0],
                    scale: [1.0, 1.0],
                    grade,
                    field: None,
                }],
            );
            let mut pending = film.device().create_command_encoder(&Default::default());
            film.record_pending(&mut pending);
            film.queue().submit([pending.finish()]);
            let got = read(&film, |encoder| {
                let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
                    label: Some("readback"),
                    size: u64::from(row * side),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                encoder.copy_texture_to_buffer(
                    albedo.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(row),
                            rows_per_image: Some(side),
                        },
                    },
                    albedo.size(),
                );
                (buffer, 0)
            });
            // The reference, as the grade is defined.
            let mut c = [0.0f32; 3];
            for i in 0..3 {
                c[i] =
                    (eotf(f32::from(stored[i]) / 255.0) - grade.black[i]).max(0.0) * grade.gain[i];
            }
            let by = (luma(c).max(1e-5) / grade.pivot).powf(grade.contrast - 1.0);
            c = c.map(|v| v * by);
            let y = luma(c);
            c = c.map(|v| (y + (v - y) * grade.saturation).max(0.0));
            let wanted = c.map(|v| (oetf(v.min(1.0)) * 255.0).round() as u8);
            for y in 0..side as usize {
                for x in 0..side as usize {
                    let out = &got[y * row as usize + x * 4..][..3];
                    for i in 0..3 {
                        worst = worst.max(out[i].abs_diff(wanted[i]));
                        moved += usize::from(out[i] != stored[i]);
                    }
                    if n == 0 {
                        // The channel whose gain is one is the stored byte.
                        assert_eq!(out[2], stored[2]);
                    }
                }
            }
        }
        assert!(
            worst <= 1,
            "grade {n}: worst channel {worst} from the reference"
        );
        assert!(moved > (side * side) as usize, "grade {n} did nothing");
    }
}

/// A field is blended across the imagery tile from its four corners: a
/// texel is given what its place in the tile says, and along an edge only
/// the two corners on it count.
#[test]
fn a_layer_is_composed_through_a_field_carried_by_its_corners() {
    use tuile_film_gpu::{DrapeLayer, LayerCorner, LayerField};

    let Some((device, queue)) = device() else {
        eprintln!("no adapter: skipped");
        return;
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: 64,
            height: 48,
            supersample: 1,
            look: Look::default(),
        },
    );
    let side = 32u32;
    let row = (side * 4).next_multiple_of(256);
    let linear = |v: f32| {
        let v = v / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let stored = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let s = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round()
    };
    // A flat grey tile. The field: nothing on the left, a stop of gain on
    // the right; and on the bottom corners, a transfer curve that lifts
    // the light this grey has by another stop.
    let grey = 60u8;
    let came = linear(f32::from(grey)).log2();
    let mut lifted = [[0.0f32; 8]; 3];
    // The same lift at every point: whatever the light, a stop.
    lifted.fill([1.0; 8]);
    assert!(
        (-8.0..=-1.0).contains(&came),
        "the grey is within the curve"
    );
    let corner = |gain: f32, curve: [[f32; 8]; 3]| LayerCorner {
        gain_stops: [gain; 3],
        curve,
        ..LayerCorner::IDENTITY
    };
    let field = LayerField {
        corners: [
            corner(0.0, [[0.0; 8]; 3]),
            corner(1.0, [[0.0; 8]; 3]),
            corner(0.0, lifted),
            corner(1.0, lifted),
        ],
        matrices: None,
    };
    let rgba8: Vec<u8> = (0..side * side)
        .flat_map(|_| [grey, grey, grey, 255])
        .collect();
    let texture = film.create_imagery(side, side);
    film.write_rgba(&texture, &rgba8);
    let albedo = film.create_albedo(side, side);
    film.compose(
        &albedo,
        [0.0, 0.0, 0.0, 1.0],
        vec![DrapeLayer {
            texture,
            coverage: [0.0, 0.0, 1.0, 1.0],
            translation: [0.0, 0.0],
            scale: [1.0, 1.0],
            grade: Default::default(),
            field: Some(field),
        }],
    );
    let mut pending = film.device().create_command_encoder(&Default::default());
    film.record_pending(&mut pending);
    film.queue().submit([pending.finish()]);
    let got = read(&film, |encoder| {
        let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row * side),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            albedo.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
        (buffer, 0)
    });
    let at = |x: u32, y: u32| f32::from(got[(y * row + x * 4) as usize]);
    // Where a texel lies in the tile, as the composition places it.
    let place = |i: u32| {
        let uv = (i as f32 + 0.5) / side as f32;
        (uv * (side - 1) as f32).floor().max(0.0) / (side - 1) as f32
            + ((uv * (side - 1) as f32).fract()) / (side - 1) as f32
    };
    let mut worst = 0.0f32;
    for (x, y) in [(0, 0), (31, 0), (0, 31), (31, 31), (16, 16), (7, 25)] {
        let (u, v) = (place(x), place(y));
        // A stop of gain across, a stop of curve down.
        let expected = stored(linear(f32::from(grey)) * (u + v).exp2());
        worst = worst.max((at(x, y) - expected).abs());
    }
    assert!(worst <= 1.0, "{worst} bytes from the field blended by hand");
    // Not a flat tile any more: the corners differ, and so do the texels.
    // Two stops at the far corner, one at each of the near ones.
    assert!(
        at(31, 31) > at(0, 0) + 50.0,
        "{} against {}",
        at(31, 31),
        at(0, 0)
    );
    assert!(at(31, 0) > at(0, 0) + 20.0 && at(0, 31) > at(0, 0) + 20.0);
    // Along the left edge only the two left corners count: no gain there,
    // whatever the right ones hold.
    assert!((at(0, 0) - f32::from(grey)).abs() <= 2.0, "{}", at(0, 0));
}

#[test]
fn a_layer_is_composed_through_matrices_carried_by_its_corners() {
    use tuile_film_gpu::{DrapeLayer, LayerCorner, LayerField};

    let Some((device, queue)) = device() else {
        eprintln!("no adapter: skipped");
        return;
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: 64,
            height: 48,
            supersample: 1,
            look: Look::default(),
        },
    );
    let side = 32u32;
    let row = (side * 4).next_multiple_of(256);
    let linear = |v: f32| {
        let v = v / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let stored = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let s = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round()
    };
    // A tile of one colour. On its left corners nothing is done; on its
    // right ones red is given the blue and blue the red with a little
    // added — a matrix no gain a channel could be.
    let colour = [60u8, 120, 200];
    let same = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0f32],
    ];
    let turned = [
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.05f32],
    ];
    let field = LayerField {
        corners: [LayerCorner::IDENTITY; 4],
        matrices: Some([same, turned, same, turned]),
    };
    let rgba8: Vec<u8> = (0..side * side)
        .flat_map(|_| [colour[0], colour[1], colour[2], 255])
        .collect();
    let texture = film.create_imagery(side, side);
    film.write_rgba(&texture, &rgba8);
    let albedo = film.create_albedo(side, side);
    film.compose(
        &albedo,
        [0.0, 0.0, 0.0, 1.0],
        vec![DrapeLayer {
            texture,
            coverage: [0.0, 0.0, 1.0, 1.0],
            translation: [0.0, 0.0],
            scale: [1.0, 1.0],
            grade: Default::default(),
            field: Some(field),
        }],
    );
    let mut pending = film.device().create_command_encoder(&Default::default());
    film.record_pending(&mut pending);
    film.queue().submit([pending.finish()]);
    let got = read(&film, |encoder| {
        let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row * side),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            albedo.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
        (buffer, 0)
    });
    let at = |x: u32, y: u32, c: u32| f32::from(got[(y * row + x * 4 + c) as usize]);
    let place = |i: u32| {
        let uv = (i as f32 + 0.5) / side as f32;
        (uv * (side - 1) as f32).floor().max(0.0) / (side - 1) as f32
            + ((uv * (side - 1) as f32).fract()) / (side - 1) as f32
    };
    let lit = colour.map(|v| linear(f32::from(v)));
    let mut worst = 0.0f32;
    for (x, y) in [(0, 0), (31, 0), (0, 31), (31, 31), (16, 16), (7, 25)] {
        let u = place(x);
        for c in 0..3usize {
            // The two matrices blended across, then applied in linear light.
            let made: f32 = (0..3)
                .map(|i| (same[c][i] * (1.0 - u) + turned[c][i] * u) * lit[i])
                .sum::<f32>()
                + same[c][3] * (1.0 - u)
                + turned[c][3] * u;
            worst = worst.max((at(x, y, c as u32) - stored(made)).abs());
        }
    }
    assert!(
        worst <= 1.0,
        "{worst} bytes from the matrices blended by hand"
    );
    // On the left the colour nearly as it was — the first texel's middle
    // is a sixty-fourth of the way across — and on the right red and blue
    // turned.
    assert!((at(0, 5, 0) - 60.0).abs() <= 8.0 && (at(0, 5, 2) - 200.0).abs() <= 8.0);
    assert!(
        at(31, 5, 0) > 190.0 && at(31, 5, 2) < 110.0,
        "{} {}",
        at(31, 5, 0),
        at(31, 5, 2)
    );
}

/// A rectangle facing the camera, `height` metres over the ground at null
/// island: centred `at` metres east and north of the nadir, its half
/// extents `half`. The camera hangs at 1000 m and looks straight down, east
/// to its right and north up the picture.
#[derive(Clone, Copy)]
struct Panel {
    height: f64,
    at: [f64; 2],
    half: [f32; 2],
}

impl Panel {
    fn origin(&self) -> [f64; 3] {
        [A + self.height, self.at[0], self.at[1]]
    }

    fn corners(&self) -> [[f32; 3]; 4] {
        let [y, z] = self.half;
        [[0.0, -y, -z], [0.0, y, -z], [0.0, y, z], [0.0, -y, z]]
    }

    /// As an overlay of one colour, display-linear and premultiplied.
    fn overlay(&self, color: [f32; 4], depth: OverlayDepth) -> OverlayMesh {
        OverlayMesh {
            origin_ecef: self.origin(),
            positions: self.corners().to_vec(),
            colors: vec![color; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            depth,
            ..OverlayMesh::default()
        }
    }
}

/// The ground under the camera, and a ridge: a wall halfway up to it, a
/// band down the middle of the picture (columns 29 to 35).
const GROUND: Panel = Panel {
    height: 0.0,
    at: [0.0, 0.0],
    half: [200.0, 200.0],
};
const RIDGE: Panel = Panel {
    height: 500.0,
    at: [0.0, 0.0],
    half: [30.0, 200.0],
};
const GROUND_SRGB: [u8; 4] = [90, 60, 30, 255];
const RIDGE_SRGB: [u8; 4] = [30, 30, 220, 255];

/// A band across the whole picture, east to west, 250 m up: between the
/// ground and the ridge's top, so behind the ridge. `north` puts it on a
/// row: 0 is rows 23 and 24.
fn band_behind(north: f64) -> Panel {
    Panel {
        height: 250.0,
        at: [0.0, north],
        half: [400.0, 20.0],
    }
}

/// The ground and the ridge, then one frame after the other on the same
/// renderer, each with its overlays: the picture of each.
fn frames(look: Look, supersample: u32, frames: &[&[OverlayMesh]]) -> Option<Vec<Rendered>> {
    let shots: Vec<_> = frames.iter().map(|o| (None, *o)).collect();
    pictures(look, supersample, view(), &shots)
}

/// The ground and the ridge seen from `seen_from`, then one picture after
/// the other: of the film's only eye, or of one eye of a stereo pair, each
/// with its overlays.
fn pictures(
    look: Look,
    supersample: u32,
    seen_from: BakedView,
    shots: &[(Option<Eye>, &[OverlayMesh])],
) -> Option<Vec<Rendered>> {
    let (device, queue) = device()?;
    let (width, height) = (64, 48);
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width,
            height,
            supersample,
            look,
        },
    );
    let mut keys = Vec::new();
    for (at, (panel, srgb)) in [(GROUND, GROUND_SRGB), (RIDGE, RIDGE_SRGB)]
        .into_iter()
        .enumerate()
    {
        let texture = film.create_albedo(4, 4);
        film.write_rgba(&texture, &srgb.repeat(16));
        let key = TileKey {
            id: at as u64 + 1,
            drape: 0,
        };
        film.enter(
            key,
            &TileMesh {
                origin_ecef: panel.origin(),
                positions: &le(&panel.corners()),
                normals: &le(&[1.0f32, 0.0, 0.0].repeat(4)),
                uvs: &le(&[0.0f32, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0]),
                indices: &le(&[0u32, 1, 2, 0, 2, 3]),
                index_count: 6,
                base_color_factor: [1.0; 4],
            },
            Some(texture),
        )
        .expect("enter");
        keys.push(key);
    }
    let camera = FrameCamera::of(&seen_from, width as f32 / height as f32);
    let pair = Stereo::default().eyes(&camera);
    let mut out = Vec::new();
    for (eye, overlays) in shots {
        let shot = match eye {
            None => Shot::mono(camera),
            Some(eye) => Shot::eye(camera, &pair, *eye),
        };
        let encoder = film.render_shot(&shot, &keys, overlays).expect("render");
        film.queue().submit([encoder.finish()]);
        out.push(Rendered {
            rgba: picture(&film),
            i420: Vec::new(),
            width,
        });
    }
    Some(out)
}

const MAGENTA: [f32; 4] = [1.0, 0.0, 1.0, 1.0];
const CYAN: [f32; 4] = [0.0, 1.0, 1.0, 1.0];
const YELLOW: [f32; 4] = [1.0, 1.0, 0.0, 1.0];

/// An overlay is in the scene, not on the picture: a band that passes
/// behind the ridge shows before the sky and over the ground on one side,
/// is hidden by the ridge pixel for pixel, and shows again on the other
/// side; a band nearer than the ridge crosses it whole.
#[test]
fn a_band_behind_the_ridge_is_hidden_by_it_and_shows_again_past_it() {
    let behind = band_behind(0.0).overlay(MAGENTA, OverlayDepth::Terrain);
    // 700 m up, nearer than the ridge's 500, on rows 11 and 12.
    let before = Panel {
        height: 700.0,
        at: [0.0, 63.4],
        half: [100.0, 10.0],
    }
    .overlay(CYAN, OverlayDepth::Terrain);
    let Some(r) = frames(look(), 1, &[&[], &[behind, before]]) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let (bare, r) = (&r[0], &r[1]);
    for row in [23, 24] {
        // Before the sky, west of the ground…
        assert_eq!(pixel(r, 10, row), [255, 0, 255], "before the sky");
        // …over the ground, on either side of the ridge…
        assert_eq!(pixel(r, 24, row), [255, 0, 255], "west of the ridge");
        assert_eq!(pixel(r, 40, row), [255, 0, 255], "east of the ridge");
        // …and behind the ridge, every pixel of the ridge is the ridge's.
        for column in 30..=34 {
            assert_eq!(
                pixel(r, column, row),
                pixel(bare, column, row),
                "the ridge at column {column} does not hide the band behind it"
            );
        }
    }
    assert_ne!(pixel(bare, 32, 24), [255, 0, 255]);
    // The band nearer than the ridge is not hidden by it.
    for column in [20, 32, 44] {
        assert_eq!(pixel(r, column, 12), [0, 255, 255], "column {column}");
    }
}

/// What must stay readable is tested against nothing: of two bands behind
/// the ridge, the one never hidden crosses it.
#[test]
fn an_overlay_never_hidden_shows_through_the_ridge() {
    // Rows 35 and 36, and rows 23 and 24.
    let always = band_behind(-158.5).overlay(YELLOW, OverlayDepth::Always);
    let hidden = band_behind(0.0).overlay(MAGENTA, OverlayDepth::Terrain);
    let Some(r) = frames(look(), 1, &[&[hidden, always]]) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    for column in [10, 24, 32, 40] {
        assert_eq!(pixel(&r[0], column, 36), [255, 255, 0], "column {column}");
    }
    assert_ne!(pixel(&r[0], 32, 24), [255, 0, 255]);
}

/// Overlays are laid over the picture once its tone is done: a colour comes
/// out as given whatever the exposure, a translucent one lets through that
/// share of what the display would have shown, and an edge that crosses a
/// pixel is filtered like the ground's.
#[test]
fn an_overlay_is_laid_over_the_toned_picture_in_its_own_colour() {
    // Over the ground west of the ridge: opaque on rows 23 and 24, and a
    // translucent square further north, on rows 14 to 17.
    let opaque = band_behind(0.0).overlay([0.5, 0.25, 0.1, 1.0], OverlayDepth::Terrain);
    let veil = Panel {
        height: 250.0,
        at: [-110.0, 105.0],
        half: [30.0, 30.0],
    }
    .overlay([0.2, 0.1, 0.0, 0.5], OverlayDepth::Terrain);
    let shapes = [opaque, veil];
    let brighter = Look {
        exposure_ev: 3.0,
        ..look()
    };
    let (Some(r), Some(bright)) = (
        frames(look(), 1, &[&[], &shapes]),
        frames(brighter, 1, &[&shapes]),
    ) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let (bare, r) = (&r[0], &r[1]);
    let given = [oetf(0.5), oetf(0.25), oetf(0.1)];
    assert!(close(pixel(r, 24, 24), given), "{:?}", pixel(r, 24, 24));
    // Two stops more light on the ground, and the same colour.
    assert_eq!(pixel(&bright[0], 24, 24), pixel(r, 24, 24));
    assert_ne!(pixel(&bright[0], 24, 30), pixel(r, 24, 30));

    // Half of what the ground showed, plus the veil's own light.
    let under = pixel(bare, 24, 16).map(|v| eotf(f32::from(v) / 255.0));
    let wanted = [
        oetf(under[0] * 0.5 + 0.2),
        oetf(under[1] * 0.5 + 0.1),
        oetf(under[2] * 0.5),
    ];
    assert!(
        close(pixel(r, 24, 16), wanted),
        "{:?}, wanted {:?}",
        pixel(r, 24, 16),
        wanted.map(|c| c * 255.0)
    );
    // A pixel no overlay touches is the pixel it was.
    assert_eq!(pixel(r, 24, 30), pixel(bare, 24, 30));
    assert_eq!(pixel(r, 2, 2), pixel(bare, 2, 2));

    // The opaque band's edge falls across row 22, nearly half of it: one
    // sample a pixel takes it or leaves it, sixteen give a part.
    let Some(fine) = frames(look(), 4, &[&shapes]) else {
        return;
    };
    let (edge, full, sky) = (
        pixel(&fine[0], 10, 22),
        pixel(&fine[0], 10, 24),
        pixel(&fine[0], 10, 20),
    );
    assert!(close(full, given), "{full:?}");
    assert!(
        edge[2] > full[2] + 20 && edge[2] + 20 < sky[2],
        "the edge {edge:?} is not between the band {full:?} and the sky {sky:?}"
    );
}

/// A frame without overlays is the frame it always was, to the byte — on a
/// renderer that never drew one, and on one that has just drawn some.
#[test]
fn a_frame_without_overlays_is_the_frame_it_was() {
    let shapes = [
        band_behind(0.0).overlay(MAGENTA, OverlayDepth::Terrain),
        band_behind(-158.5).overlay(YELLOW, OverlayDepth::Always),
    ];
    for supersample in [1, 2] {
        let (Some(never), Some(after)) = (
            frames(look(), supersample, &[&[]]),
            frames(look(), supersample, &[&shapes, &[]]),
        ) else {
            eprintln!("no GPU adapter: skipped");
            return;
        };
        assert_ne!(after[0].rgba, never[0].rgba, "the overlays drew nothing");
        assert_eq!(
            after[1].rgba, never[0].rgba,
            "a frame without overlays kept something of the frame before"
        );
    }
}

/// A mesh that would be read past its end is refused, by name, before
/// anything is drawn.
#[test]
fn a_faulty_overlay_is_refused() {
    let mut past = band_behind(0.0).overlay(MAGENTA, OverlayDepth::Terrain);
    past.indices[5] = 4;
    // One this film would draw as something else is refused too.
    let lit_by_the_scene = band_behind(0.0).overlay(MAGENTA, OverlayDepth::Scene);
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: 64,
            height: 48,
            supersample: 1,
            look: look(),
        },
    );
    let camera = FrameCamera::of(&view(), 64.0 / 48.0);
    for mesh in [past, lit_by_the_scene] {
        assert!(matches!(
            film.render_with(&camera, &[], &[mesh]),
            Err(tuile_film_gpu::FilmGpuError::Overlay(_))
        ));
    }
}

/// What `present` makes of a radiance under a look with no contrast and no
/// saturation of its own: the exposure, the highlights' roll-off, the curve.
fn shown(look: &Look, radiance: Vec3) -> [f32; 3] {
    let mut linear = radiance * look.exposure_scale();
    let lit = linear.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    let knee = 0.5;
    if lit > knee {
        linear *= (knee + (1.0 - knee) * ((lit - knee) / (1.0 - knee)).tanh()) / lit;
    }
    linear.to_array().map(oetf)
}

fn albedo(srgb: [u8; 4]) -> Vec3 {
    Vec3::new(
        eotf(f32::from(srgb[0]) / 255.0),
        eotf(f32::from(srgb[1]) / 255.0),
        eotf(f32::from(srgb[2]) / 255.0),
    )
}

/// The sun a fifth off the camera's line of sight, to the east: the ridge,
/// 500 m over the ground, shades a band of it 100 m to the west — columns
/// 25 to 27, beside the ridge's own 29 to 35.
fn low_sun(shadow: f32) -> Look {
    Look {
        to_sun: Vec3::new(1.0, 0.2, 0.0).normalize(),
        shadow,
        ..look()
    }
}

/// A shadow takes the sun and only the sun: ground the ridge stands before
/// is lit by the dome alone — and so is never black — while the ground
/// beside it, and the ridge, keep the sun whole.
#[test]
fn a_shadow_takes_the_sun_and_never_the_dome() {
    let (Some(full), Some(half), Some(none)) = (
        frames(low_sun(1.0), 2, &[&[]]),
        frames(low_sun(0.5), 2, &[&[]]),
        frames(low_sun(0.0), 2, &[&[]]),
    ) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let look = low_sun(1.0);
    let ground = albedo(GROUND_SRGB);
    let cos = look.to_sun.x;
    let lit = shown(&look, ground * (look.world + look.sun * cos));
    let by_the_dome = shown(&look, ground * look.world);
    let by_half_the_sun = shown(&look, ground * (look.world + look.sun * cos * 0.5));
    for row in [14, 24, 34] {
        for column in 25..=27 {
            let shaded = pixel(&full[0], column, row);
            assert!(
                close(shaded, by_the_dome),
                "({column},{row}) {shaded:?}, wanted the dome's {:?}",
                by_the_dome.map(|c| c * 255.0)
            );
            // Never black: every channel the ground has, it keeps.
            assert!(shaded.iter().all(|c| *c >= 20), "{shaded:?}");
            assert!(close(pixel(&half[0], column, row), by_half_the_sun));
            // And with no shadow asked for, none.
            assert!(close(pixel(&none[0], column, row), lit));
        }
        // Ground the ridge does not stand before has the sun whole — to
        // the west of the shadow and to the east of the ridge — with not
        // a speck of its own shade on it.
        for column in [21, 22, 23, 37, 38, 40, 42] {
            let open = pixel(&full[0], column, row);
            assert!(
                close(open, lit),
                "({column},{row}) {open:?}, wanted {:?}",
                lit.map(|c| c * 255.0)
            );
        }
    }
    // The ridge shades the ground, not itself.
    let ridge = shown(&look, albedo(RIDGE_SRGB) * (look.world + look.sun * cos));
    for row in [6, 24, 42] {
        assert!(close(pixel(&full[0], 32, row), ridge), "row {row}");
    }
}

/// Shadows with nothing standing before the sun, and air that takes
/// nothing, leave the picture the default look makes — to the byte, on the
/// ground and in the sky.
#[test]
fn shadows_and_air_with_nothing_to_do_change_no_byte() {
    // The sun straight down the line of sight: what the ridge shades is
    // behind it.
    let idle = Look {
        shadow: 1.0,
        haze: Some(Haze {
            density: 0.0,
            scale_height: 1500.0,
            horizon: look().world,
            zenith: look().world,
        }),
        ..look()
    };
    for supersample in [1, 2] {
        let (Some(plain), Some(idle)) = (
            frames(look(), supersample, &[&[]]),
            frames(idle, supersample, &[&[]]),
        ) else {
            eprintln!("no GPU adapter: skipped");
            return;
        };
        assert_eq!(plain[0].rgba, idle[0].rgba);
    }
}

/// The air takes from a ray what its closed form says — more from the
/// ground a kilometre down than from the ridge halfway — and puts the
/// horizon's colour in its place.
#[test]
fn the_air_fades_the_ground_by_what_the_ray_crosses() {
    let haze = Haze {
        density: 4.0e-4,
        scale_height: 1000.0,
        horizon: Vec3::new(0.3, 0.4, 0.5),
        zenith: Vec3::new(0.05, 0.1, 0.4),
    };
    let hazy = Look {
        haze: Some(haze),
        ..look()
    };
    let Some(r) = frames(hazy, 1, &[&[]]) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let through = |srgb, left: f32| {
        let clear = albedo(srgb) * (hazy.world + hazy.sun);
        shown(&hazy, clear * left + haze.horizon * (1.0 - left))
    };
    // Column 24, row 24: the ground 132 m west of the nadir, a kilometre
    // under the eye.
    let ground = haze.transmittance(1000.0, 0.0, (1000.0f32.powi(2) + 132.0f32.powi(2)).sqrt());
    assert!((0.7..0.85).contains(&ground), "{ground}");
    let found = pixel(&r[0], 24, 24);
    assert!(
        close(found, through(GROUND_SRGB, ground)),
        "{found:?}, wanted {:?}",
        through(GROUND_SRGB, ground).map(|c| c * 255.0)
    );
    // The ridge, 500 m under the eye: half the way, through the thinner
    // half of the air.
    let ridge = haze.transmittance(1000.0, 500.0, 500.0);
    assert!(ridge > ground + 0.1);
    let found = pixel(&r[0], 32, 24);
    assert!(
        close(found, through(RIDGE_SRGB, ridge)),
        "{found:?}, wanted {:?}",
        through(RIDGE_SRGB, ridge).map(|c| c * 255.0)
    );
    // Past the ground the camera looks down at no tile: under the horizon
    // the air has no end, and shows its own colour.
    assert!(close(pixel(&r[0], 2, 2), shown(&hazy, haze.horizon)));
}

/// The sky of a look that has air runs from the horizon's colour, at the
/// horizon and under it, towards the zenith's, by the air a ray crosses.
#[test]
fn the_sky_runs_from_the_horizon_to_the_zenith() {
    let haze = Haze {
        density: 1.0e-5,
        scale_height: 1000.0,
        horizon: Vec3::new(0.4, 0.42, 0.45),
        zenith: Vec3::new(0.05, 0.15, 0.45),
    };
    let airy = Look {
        haze: Some(haze),
        ..look()
    };
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: 64,
            height: 48,
            supersample: 1,
            look: airy,
        },
    );
    // A kilometre up, looking north at the horizon, with nothing drawn.
    let level = BakedView {
        direction: [0.0, 0.0, 1.0],
        up: [1.0, 0.0, 0.0],
        ..view()
    };
    let camera = FrameCamera::of(&level, 64.0 / 48.0);
    let encoder = film.render(&camera, &[]).expect("render");
    film.queue().submit([encoder.finish()]);
    let r = Rendered {
        rgba: picture(&film),
        i420: Vec::new(),
        width: 64,
    };
    // Under the horizon, the horizon's colour.
    let horizon = shown(&airy, haze.horizon);
    for row in [24, 30, 47] {
        assert!(close(pixel(&r, 32, row), horizon), "row {row}");
    }
    // At the top of the picture, what the closed form says: the air
    // overhead, at the eye's density, as slanted as the ray, forty deep.
    let rise = (0.4f32).tan() * (1.0 - 0.5 / 24.0);
    let sine = rise / (1.0 + rise * rise).sqrt();
    let overhead = haze.density * (-1.0f32).exp() * haze.scale_height;
    let through = (-40.0 * overhead / sine).exp();
    assert!((0.6..0.9).contains(&through), "{through}");
    let top = shown(
        &airy,
        haze.zenith * through + haze.horizon * (1.0 - through),
    );
    assert!(
        close(pixel(&r, 32, 0), top),
        "{:?}, wanted {:?}",
        pixel(&r, 32, 0),
        top.map(|c| c * 255.0)
    );
    // And between the two, never back towards the horizon on the way up.
    for row in 1..24 {
        let (above, below) = (pixel(&r, 32, row - 1), pixel(&r, 32, row));
        assert!(above[0] <= below[0], "row {row}: {above:?} over {below:?}");
    }
    assert!(pixel(&r, 32, 0)[0] + 30 < pixel(&r, 32, 23)[0]);
}

/// One level of a texture, tightly packed.
fn level_of(film: &FilmGpu, texture: &wgpu::Texture, level: u32) -> Vec<u8> {
    let (w, h) = (
        (texture.width() >> level).max(1),
        (texture.height() >> level).max(1),
    );
    let row = (w * 4).next_multiple_of(256);
    let padded = read(film, |encoder| {
        let buffer = film.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                mip_level: level,
                ..texture.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        (buffer, 0)
    });
    padded
        .chunks(row as usize)
        .flat_map(|r| r[..(w * 4) as usize].to_vec())
        .collect()
}

/// A drape kept from one of its levels down is the end of the whole drape's
/// mip chain, byte for byte: a tile entered with it is sampled as it would
/// have been with the whole one, wherever it is read at that level or under.
#[test]
fn the_tail_of_a_drape_is_the_end_of_its_mip_chain() {
    let Some((device, queue)) = device() else {
        eprintln!("no adapter: skipped");
        return;
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: 64,
            height: 48,
            supersample: 1,
            look: Look::default(),
        },
    );
    let whole = film.create_albedo(64, 64);
    film.write_rgba(&whole, &noise(64, 7));
    let kept = film.tail(&whole, 2);
    assert_eq!((kept.width(), kept.height()), (16, 16));
    assert_eq!(kept.mip_level_count(), 5);
    // Entered as a tile's drape, so that its own levels are made.
    let (p, n, uv, i) = square();
    film.enter(
        TileKey { id: 1, drape: 0 },
        &TileMesh {
            origin_ecef: [A, 0.0, 0.0],
            positions: &p,
            normals: &n,
            uvs: &uv,
            indices: &i,
            index_count: 6,
            base_color_factor: [1.0; 4],
        },
        Some(kept.clone()),
    )
    .expect("enter");
    let mut pending = film.device().create_command_encoder(&Default::default());
    film.record_pending(&mut pending);
    film.queue().submit([pending.finish()]);

    let mut seen = std::collections::HashSet::new();
    for level in 0..kept.mip_level_count() {
        let (of_kept, of_whole) = (
            level_of(&film, &kept, level),
            level_of(&film, &whole, level + 2),
        );
        assert_eq!(of_kept.len() as u32, (16 >> level) * (16 >> level) * 4);
        assert_eq!(of_kept, of_whole, "level {level} of the tail");
        seen.insert(of_kept);
    }
    // And they are pictures, not five blanks that agree.
    assert_eq!(seen.len(), 5);
    assert!(level_of(&film, &kept, 0)
        .chunks(4)
        .any(|p| p[..3] != [0, 0, 0]));
    // A level past the chain is its last.
    assert_eq!(film.tail(&whole, 40).width(), 1);
}

/// Where a point `height` metres over the ground at null island, `east` and
/// `north` of the nadir, lands in the picture `seen_from` makes: its pixel.
fn pixel_of(seen_from: &BakedView, height: f64, east: f64, north: f64) -> (u32, u32) {
    let camera = FrameCamera::of(seen_from, 64.0 / 48.0);
    let at = camera.offset([A + height, east, north]);
    let clip = camera.view_projection() * at.extend(1.0);
    let (x, y) = (clip.x / clip.w, clip.y / clip.w);
    (
        ((x + 1.0) / 2.0 * 64.0).floor() as u32,
        ((1.0 - y) / 2.0 * 48.0).floor() as u32,
    )
}

fn at(r: &Rendered, (x, y): (u32, u32)) -> [u8; 3] {
    pixel(r, x, y)
}

/// A level plate `height` metres up, `half` metres a side, centred `east`
/// and `north` of the nadir, in one colour: in the scene above the ridge's
/// 500 m it hides nothing of the ground the tests look at.
fn plate(height: f64, east: f64, north: f64, half: f32, color: [f32; 4]) -> OverlayMesh {
    Panel {
        height,
        at: [east, north],
        half: [half, half],
    }
    .overlay(color, OverlayDepth::Terrain)
}

const GREY: [f32; 4] = [0.6, 0.6, 0.6, 1.0];

/// A shape with normals is lit by a light that goes with the camera — a
/// face turned to it brighter than one turned away, a highlight on the
/// first — so that relief shows; a shape without is drawn in its colour.
#[test]
fn a_shape_with_normals_is_lit_and_one_without_is_flat() {
    let flat = plate(700.0, -150.0, 0.0, 25.0, GREY);
    // Facing the camera, which looks straight down: its normal is up.
    let facing = OverlayMesh {
        normals: vec![[1.0, 0.0, 0.0]; 4],
        ..plate(700.0, 0.0, 0.0, 25.0, GREY)
    };
    // Turned south and a little up: towards the eye, away from a light
    // that comes from the north.
    let turned = OverlayMesh {
        normals: vec![[0.3, 0.0, -1.0]; 4],
        ..plate(700.0, 150.0, 0.0, 25.0, GREY)
    };
    let Some(r) = frames(look(), 1, &[&[flat, facing, turned]]) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let seen = view();
    let (flat, facing, turned) = (
        at(&r[0], pixel_of(&seen, 700.0, -150.0, 0.0)),
        at(&r[0], pixel_of(&seen, 700.0, 0.0, 0.0)),
        at(&r[0], pixel_of(&seen, 700.0, 150.0, 0.0)),
    );
    assert!(close(flat, [oetf(0.6); 3]), "flat {flat:?}");
    // The light's share a face takes: its ambient and its diffuse, then
    // the highlight, worked out from the shader's light for the nadir.
    let light = Vec3::new(0.75, 0.35, 0.55).normalize();
    let diffuse = light.x;
    let half_way = (light + Vec3::X).normalize();
    let shine = 0.2 * half_way.x.powf(24.0);
    let wanted = oetf(0.6 * (0.45 + 0.55 * diffuse) + shine);
    assert!(
        close(facing, [wanted; 3]),
        "facing {facing:?}, wanted {}",
        wanted * 255.0
    );
    assert!(close(turned, [oetf(0.6 * 0.45); 3]), "turned {turned:?}");
}

/// An opaque shape hides the overlays behind it, whatever their order; a
/// translucent one hides nothing, and what is drawn after it is laid over
/// it.
#[test]
fn an_opaque_overlay_writes_its_depth_and_a_translucent_one_does_not() {
    let near = |blend| OverlayMesh {
        blend,
        ..plate(800.0, 0.0, 0.0, 20.0, MAGENTA)
    };
    let far = |blend| OverlayMesh {
        blend,
        ..plate(700.0, 0.0, 0.0, 60.0, CYAN)
    };
    let opaque = [near(OverlayBlend::Opaque), far(OverlayBlend::Opaque)];
    let translucent = [
        near(OverlayBlend::Translucent),
        far(OverlayBlend::Translucent),
    ];
    // Opaque meshes come first: a translucent one given before an opaque
    // one is still laid over it.
    let mixed = [near(OverlayBlend::Translucent), far(OverlayBlend::Opaque)];
    let Some(r) = frames(look(), 1, &[&opaque, &translucent, &mixed]) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let seen = view();
    let (middle, rim) = (
        pixel_of(&seen, 800.0, 0.0, 0.0),
        pixel_of(&seen, 700.0, 50.0, 0.0),
    );
    assert_eq!(
        at(&r[0], middle),
        [255, 0, 255],
        "the far shape was drawn over the near"
    );
    assert_eq!(
        at(&r[1], middle),
        [0, 255, 255],
        "a translucent shape hid what came after it"
    );
    assert_eq!(
        at(&r[2], middle),
        [255, 0, 255],
        "translucent before opaque"
    );
    for picture in &r {
        assert_eq!(at(picture, rim), [0, 255, 255]);
    }
}

/// A shape tested against overlays only crosses the ridge that would hide a
/// shape in the landscape, and is hidden by an opaque overlay nearer than
/// it.
#[test]
fn a_shape_tested_against_overlays_only_ignores_the_ground_and_not_overlays() {
    let band = OverlayMesh {
        blend: OverlayBlend::Opaque,
        ..band_behind(0.0).overlay(MAGENTA, OverlayDepth::OverlaysOnly)
    };
    // Behind the ridge too, nearer than the band, west of the ridge.
    let card = OverlayMesh {
        blend: OverlayBlend::Opaque,
        ..Panel {
            height: 400.0,
            at: [-150.0, 0.0],
            half: [20.0, 40.0],
        }
        .overlay(CYAN, OverlayDepth::OverlaysOnly)
    };
    let Some(r) = frames(look(), 1, &[&[], &[card, band]]) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let (bare, r) = (&r[0], &r[1]);
    assert_ne!(pixel(bare, 32, 24), [255, 0, 255]);
    for column in [10, 32, 34, 50] {
        assert_eq!(pixel(r, column, 24), [255, 0, 255], "column {column}");
    }
    let card = pixel_of(&view(), 400.0, -150.0, 0.0);
    assert_eq!(
        at(r, card),
        [0, 255, 255],
        "the band crossed the nearer card"
    );
}

/// A shape for the left eye is drawn in the left eye's picture and not in
/// the right's, which is the right eye's picture without it.
#[test]
fn a_shape_for_the_left_eye_is_absent_from_the_right_eye() {
    let left = OverlayMesh {
        eyes: OverlayEyes::Left,
        ..plate(700.0, 0.0, 0.0, 60.0, MAGENTA)
    };
    let shapes = [left];
    let Some(r) = pictures(
        look(),
        1,
        view(),
        &[
            (Some(Eye::Left), &[]),
            (Some(Eye::Right), &[]),
            (Some(Eye::Left), &shapes),
            (Some(Eye::Right), &shapes),
        ],
    ) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    assert_ne!(r[2].rgba, r[0].rgba, "the left eye drew nothing");
    assert_eq!(pixel(&r[2], 32, 24), [255, 0, 255]);
    assert_eq!(
        r[3].rgba, r[1].rgba,
        "the right eye drew the left eye's shape"
    );
}

/// The sun low in the east, out of the camera's line of sight: what stands
/// `h` metres over something shades it 0.6·h metres west of it.
fn eastern_sun() -> Look {
    Look {
        to_sun: Vec3::new(1.0, 0.6, 0.0).normalize(),
        shadow: 1.0,
        ..look()
    }
}

/// A casting shape is in the sun's map with the ground: the ground under it
/// along the sun loses the sun, as it does under the ridge — while one that
/// does not cast leaves the ground as it was.
#[test]
fn a_casting_shape_shades_the_ground_along_the_sun_and_one_that_does_not_never() {
    // 250 m up, under the ridge: its shadow 150 m west, on open ground.
    let caster = |shadow| OverlayMesh {
        shadow,
        ..plate(250.0, 0.0, 100.0, 20.0, YELLOW)
    };
    let Some(r) = frames(
        eastern_sun(),
        2,
        &[
            &[],
            &[caster(OverlayShadow::Cast)],
            &[caster(OverlayShadow::None)],
            &[caster(OverlayShadow::Receive)],
            &[caster(OverlayShadow::CastAndReceive)],
        ],
    ) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let look = eastern_sun();
    let ground = albedo(GROUND_SRGB);
    let by_the_dome = shown(&look, ground * look.world);
    let seen = view();
    let shaded = pixel_of(&seen, 0.0, -150.0, 100.0);
    // As far from the plate, across the sun rather than along it.
    let beside = pixel_of(&seen, 0.0, -150.0, -60.0);
    let bare = &r[0];
    for (cast, picture) in [(true, &r[1]), (false, &r[2]), (false, &r[3]), (true, &r[4])] {
        if cast {
            assert!(
                close(at(picture, shaded), by_the_dome),
                "{:?}, wanted the dome's {:?}",
                at(picture, shaded),
                by_the_dome.map(|c| c * 255.0)
            );
        } else {
            assert_eq!(
                at(picture, shaded),
                at(bare, shaded),
                "a shape out of the map shaded the ground"
            );
        }
        assert_eq!(at(picture, beside), at(bare, beside));
    }
    assert_ne!(at(bare, shaded), at(&r[1], shaded));
}

/// A receiving shape loses the sun where a casting one stands between it
/// and the sun — to the dome's share of the light, as ground does — and
/// keeps it whole once the caster is gone, or casts nothing.
#[test]
fn a_receiving_shape_is_shaded_by_a_caster_between_it_and_the_sun() {
    let receiver = OverlayMesh {
        shadow: OverlayShadow::Receive,
        ..plate(250.0, 100.0, -100.0, 30.0, GREY)
    };
    // 150 m over it, towards the sun: 90 m east.
    let caster = |shadow| OverlayMesh {
        shadow,
        ..plate(400.0, 190.0, -100.0, 20.0, YELLOW)
    };
    let Some(r) = frames(
        eastern_sun(),
        2,
        &[
            &[receiver.clone(), caster(OverlayShadow::Cast)],
            std::slice::from_ref(&receiver),
            &[receiver.clone(), caster(OverlayShadow::None)],
        ],
    ) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let look = eastern_sun();
    let luma = Vec3::new(0.2126, 0.7152, 0.0722);
    let left = look.world.dot(luma) / (look.world + look.sun).dot(luma);
    let middle = pixel_of(&view(), 250.0, 100.0, -100.0);
    assert!(
        close(at(&r[0], middle), [oetf(0.6 * left); 3]),
        "{:?}",
        at(&r[0], middle)
    );
    for (picture, why) in [(&r[1], "no caster"), (&r[2], "a caster out of the map")] {
        assert!(
            close(at(picture, middle), [oetf(0.6); 3]),
            "{why}: {:?}",
            at(picture, middle)
        );
    }
}

/// A caster far thinner than a texel of the sun's map still leaves an
/// unbroken line of shadow: its edges are drawn into the map as well as its
/// triangles, which cover the centre of almost no texel.
#[test]
fn a_caster_thinner_than_a_texel_leaves_an_unbroken_line_of_shadow() {
    // Close in on the ground west of the ridge: 0.4 m a pixel.
    let close_in = BakedView {
        fovy_rad: 0.02,
        position: [A + 1000.0, -150.0, 0.0],
        ..view()
    };
    // A thread 2 cm wide running north, 250 m up and 150 m east of where
    // its shadow falls, diagonal to anything.
    let thread = OverlayMesh {
        shadow: OverlayShadow::Cast,
        ..Panel {
            height: 250.0,
            at: [0.0, 0.0],
            half: [0.01, 300.0],
        }
        .overlay(YELLOW, OverlayDepth::Terrain)
    };
    let Some(r) = pictures(
        eastern_sun(),
        2,
        close_in,
        &[(None, &[]), (None, &[thread])],
    ) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let (bare, threaded) = (&r[0], &r[1]);
    // Along the line, down the picture: every row darker somewhere.
    let mut rows = 0;
    for y in 4..44 {
        let darkest = (0..64)
            .map(|x| {
                let (b, t) = (pixel(bare, x, y), pixel(threaded, x, y));
                i32::from(b[1]) - i32::from(t[1])
            })
            .max()
            .unwrap_or(0);
        rows += u32::from(darkest >= 3);
    }
    assert_eq!(rows, 40, "only {rows} of 40 rows show the thread's shadow");
}

/// A shape that casts and receives does not shade itself, even with the sun
/// grazing it: its faces and its edges go into the sun's map pushed back by
/// their slope to the sun, and it comes out as one that only receives.
#[test]
fn a_shape_that_casts_does_not_shade_itself_under_a_grazing_sun() {
    // Ten degrees over the eastern horizon: the level plate below is seen
    // by the sun at a slope of nearly six.
    let grazing = Look {
        to_sun: Vec3::new(0.17, 0.985, 0.0).normalize(),
        shadow: 1.0,
        ..look()
    };
    // Level, 700 m up, cut in an 8 × 8 grid: diagonals all across it.
    let grid = |shadow| {
        let mut mesh = OverlayMesh {
            origin_ecef: [A + 700.0, 0.0, 0.0],
            blend: OverlayBlend::Opaque,
            shadow,
            ..OverlayMesh::default()
        };
        let (n, half) = (8u32, 120.0f32);
        for j in 0..=n {
            for i in 0..=n {
                let (y, z) = (
                    -half + 2.0 * half * i as f32 / n as f32,
                    -half + 2.0 * half * j as f32 / n as f32,
                );
                mesh.positions.push([0.0, y, z]);
                mesh.colors.push(GREY);
            }
        }
        for j in 0..n {
            for i in 0..n {
                let k = j * (n + 1) + i;
                mesh.indices
                    .extend_from_slice(&[k, k + 1, k + n + 2, k, k + n + 2, k + n + 1]);
            }
        }
        mesh
    };
    let Some(r) = frames(
        grazing,
        2,
        &[
            &[grid(OverlayShadow::Receive)],
            &[grid(OverlayShadow::CastAndReceive)],
        ],
    ) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let seen = view();
    let (low, high) = (
        pixel_of(&seen, 700.0, -100.0, 100.0),
        pixel_of(&seen, 700.0, 100.0, -100.0),
    );
    let mut worst = 0;
    for y in low.1..=high.1 {
        for x in low.0..=high.0 {
            let (a, b) = (pixel(&r[0], x, y), pixel(&r[1], x, y));
            worst = worst.max(i32::from(a[1]).abs_diff(i32::from(b[1])));
        }
    }
    assert!(close(pixel(&r[0], 32, 24), [oetf(0.6); 3]));
    assert!(worst <= 2, "the plate shaded itself by {worst} levels");
}
