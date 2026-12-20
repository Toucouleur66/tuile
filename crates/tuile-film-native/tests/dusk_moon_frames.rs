// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The dusk Moon of 2026-06-17 as the film draws it: the film's own frame
//! path ([`FilmGpu`]) — its meter, its exposure, its present pass with the
//! lens's glare and its tone — with no ground loaded, from the eye and at
//! the instant of the time-lapse whose last frame showed the Moon as a
//! ball. Pictures and numbers only. Skipped when the machine has no
//! adapter.

use glam::DVec3;
use tuile_atmosphere::{AirTuning, Moon, Sun};
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};
use tuile_film::{BakedView, FrameCamera, FrameLight, Look};
use tuile_film_gpu::{FilmGpu, Settings};

/// 2026-06-17 20:56 UTC: the time-lapse's last frame.
const DUSK: f64 = 1_781_729_760.0;

fn eye() -> Geodetic {
    Geodetic {
        lon: (-1.214f64).to_radians(),
        lat: 44.586f64.to_radians(),
        height: 152.0,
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
                label: Some("dusk moon frames"),
                ..Default::default()
            })
            .await
            .ok()
    })
}

/// The look a render orders with `--atmosphere` and nothing else: the
/// default look, tuned by today's air, the air's own atmosphere; the lens's
/// glare as given.
fn look(glare: f32) -> Look {
    let air = AirTuning::default();
    let mut look = Look::default().tuned(&air);
    look.atmosphere = Some(air.params);
    look.glare = glare;
    look
}

/// A frame: where it looks, how wide, how big, how finely.
struct Lens {
    name: &'static str,
    direction: DVec3,
    fovy: f64,
    width: u32,
    height: u32,
    supersample: u32,
    crop: u32,
}

/// The film's picture through `lens`, sRGB, row by row: the dusk's.
fn shoot(lens: &Lens, glare: f32) -> Option<Vec<[u8; 4]>> {
    shoot_at(lens, glare, DUSK, eye())
}

/// The film's picture through `lens` at the instant `utc` from `at`.
fn shoot_at(lens: &Lens, glare: f32, utc: f64, at: Geodetic) -> Option<Vec<[u8; 4]>> {
    shoot_exposed(lens, glare, utc, at, 0.0).map(|(picture, _)| picture)
}

/// [`shoot_at`] with the look's exposure `stops` over the default look's,
/// the frame's meter working as ever; and how many stops more would put
/// the Moon's sunlit side at middle grey in that frame: its mean radiance
/// there — the Moon's light over its disc's solid angle and its lit share,
/// through the air along its line of sight — pre-exposed and balanced as
/// the frame draws it, against 0.18.
fn shoot_exposed(
    lens: &Lens,
    glare: f32,
    utc: f64,
    at: Geodetic,
    stops: f32,
) -> Option<(Vec<[u8; 4]>, f64)> {
    let (device, queue) = device()?;
    let mut look = look(glare);
    look.exposure_ev += stops;
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: lens.width,
            height: lens.height,
            supersample: lens.supersample,
            look,
        },
    );
    let mut light = FrameLight::of(&look);
    light.illumination.to_sun_ecef = Sun::at_unix_seconds(utc).direction_ecef;
    film.set_light(light.with_instant(utc));
    let position = geodetic_to_ecef(at);
    let zenith = enu_frame(at).z_axis;
    let up = (zenith - lens.direction * lens.direction.dot(zenith)).normalize();
    let view = BakedView {
        position: position.to_array(),
        direction: lens.direction.to_array(),
        up: up.to_array(),
        viewport_px: [f64::from(lens.width), f64::from(lens.height)],
        fovy_rad: lens.fovy,
    };
    let camera = FrameCamera::of(&view, lens.width as f32 / lens.height as f32);
    let encoder = film.render(&camera, &[]).expect("render");
    film.queue().submit([encoder.finish()]);
    let picture = read_rgba(&film);
    let to_moon_stops = film.sky_seen().map_or(0.0, |(u, model)| {
        let moon = Moon::seen_from(utc, at).expect("the Moon");
        let up = DVec3::new(f64::from(u.up[0]), f64::from(u.up[1]), f64::from(u.up[2]));
        let through = model.transmittance(
            tuile_atmosphere::hillaire::LUT_RADIUS + f64::from(u.sun[3]),
            up.dot(moon.direction_ecef),
        );
        let g = u.grade;
        let lit = f64::from(u.moon[3]) / f64::from(u.moon_shade[2]) / moon.illuminated_fraction;
        let shown = (0..3)
            .map(|c| {
                [0.2126, 0.7152, 0.0722][c]
                    * lit
                    * f64::from(u.moon_colour[c])
                    * through[c]
                    * f64::from(u.illuminance[c])
                    * f64::from(g[c])
            })
            .sum::<f64>();
        (0.18 / shown).log2()
    });
    Some((picture, to_moon_stops))
}

fn read_rgba(film: &FilmGpu) -> Vec<[u8; 4]> {
    let texture = film.output();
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
        .flat_map(|r| r[..row as usize].as_chunks::<4>().0.to_vec())
        .collect()
}

/// Where `d` falls on `lens`'s picture, in pixels from its top left.
fn pixel_of(lens: &Lens, d: DVec3) -> (f64, f64) {
    pixel_from(lens, d, eye())
}

/// [`pixel_of`] for a picture taken from `at`.
fn pixel_from(lens: &Lens, d: DVec3, at: Geodetic) -> (f64, f64) {
    let zenith = enu_frame(at).z_axis;
    let f = lens.direction;
    let up = (zenith - f * f.dot(zenith)).normalize();
    let right = f.cross(up);
    let t = (lens.fovy / 2.0).tan();
    let aspect = f64::from(lens.width) / f64::from(lens.height);
    let x = d.dot(right) / d.dot(f) / (t * aspect);
    let y = d.dot(up) / d.dot(f) / t;
    (
        (x + 1.0) / 2.0 * f64::from(lens.width),
        (1.0 - y) / 2.0 * f64::from(lens.height),
    )
}

fn linear(v: u8) -> f64 {
    let x = f64::from(v) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn luma(p: [u8; 4]) -> f64 {
    0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2])
}

fn save(lens: &Lens, picture: &[[u8; 4]], centre: (f64, f64), name: &str) {
    let dir = std::env::var_os("TUILE_MOON_PICTURES")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
    std::fs::create_dir_all(&dir).expect("the pictures' directory");
    let c = lens.crop;
    let (x0, y0) = (
        (centre.0 as i64 - i64::from(c / 2)).clamp(0, i64::from(lens.width - c)) as u32,
        (centre.1 as i64 - i64::from(c / 2)).clamp(0, i64::from(lens.height - c)) as u32,
    );
    let img = image::RgbImage::from_fn(c, c, |x, y| {
        let p = picture[((y0 + y) * lens.width + x0 + x) as usize];
        image::Rgb([p[0], p[1], p[2]])
    });
    let path = dir.join(format!("film-{}-{name}.png", lens.name));
    img.save(&path).expect("the picture written");
    println!("wrote {}", path.display());
}

/// The time-lapse's own frame (60° on 720 rows, one sample a pixel, the
/// camera's heading 310° and pitch −4°), and the Moon centred through a
/// 5.9° and a 2° field on 2160 rows and a 20° wide one on 3840 columns:
/// each with the lens's glare as the film draws it and without. Prints
/// the sky beside the Moon (to check against the film's own frame, where
/// it is 0.100 linear) and how far from the Moon the glare changes the
/// picture. Run with `--ignored --nocapture`.
#[test]
#[ignore = "pictures only: four frames up to 4K, twice"]
fn the_dusk_moon_through_the_film() {
    let moon = Moon::seen_from(DUSK, eye()).expect("the Moon");
    let to_moon = moon.direction_ecef;
    let enu = enu_frame(eye());
    let (heading, pitch) = (310f64.to_radians(), (-4f64).to_radians());
    let timelapse = enu.x_axis * heading.sin() * pitch.cos()
        + enu.y_axis * heading.cos() * pitch.cos()
        + enu.z_axis * pitch.sin();
    let rho = moon.angular_radius;
    let lenses = [
        Lens {
            name: "timelapse-60deg-720",
            direction: timelapse,
            fovy: 60f64.to_radians(),
            width: 1280,
            height: 720,
            supersample: 1,
            crop: 40,
        },
        Lens {
            name: "moon-5p9deg-2160",
            direction: to_moon,
            fovy: 5.9f64.to_radians(),
            width: 3840,
            height: 2160,
            supersample: 1,
            crop: 320,
        },
        Lens {
            name: "moon-20deg-wide-3840-ss2",
            direction: to_moon,
            fovy: 2.0 * ((10f64.to_radians().tan()) * 2160.0 / 3840.0).atan(),
            width: 3840,
            height: 2160,
            supersample: 2,
            crop: 160,
        },
        Lens {
            name: "moon-2deg-2160",
            direction: to_moon,
            fovy: 2f64.to_radians(),
            width: 3840,
            height: 2160,
            supersample: 1,
            crop: 720,
        },
    ];
    for lens in &lenses {
        let (Some(with), Some(without)) = (shoot(lens, 1.0), shoot(lens, 0.0)) else {
            eprintln!("skipping GPU test: no usable adapter");
            return;
        };
        let centre = pixel_of(lens, to_moon);
        let per_px = lens.fovy / f64::from(lens.height);
        let rho_px = rho / per_px;
        // The sky beside the Moon: the box the film's frame was measured
        // in, scaled to the lens's Moon, right of and above it.
        let off = (2.5 * rho_px).max(20.0);
        let half = (0.85 * rho_px).max(5.0);
        let mut sum = (0.0, 0.0, 0usize);
        for y in (centre.1 - off - half) as i64..(centre.1 - off + half) as i64 {
            for x in (centre.0 + off - half) as i64..(centre.0 + off + half) as i64 {
                let k = (y as u32 * lens.width + x as u32) as usize;
                sum.0 += luma(with[k]);
                sum.1 += luma(without[k]);
                sum.2 += 1;
            }
        }
        let mut reach = 0.0f64;
        for (k, (a, b)) in with.iter().zip(&without).enumerate() {
            if (0..3).any(|c| a[c].abs_diff(b[c]) >= 1) {
                let x = (k as u32 % lens.width) as f64 + 0.5 - centre.0;
                let y = (k as u32 / lens.width) as f64 + 0.5 - centre.1;
                reach = reach.max(x.hypot(y));
            }
        }
        println!(
            "{}: Moon at ({:.1}, {:.1}), radius {:.2} px; sky beside it {:.4} linear with the glare, {:.4} without; the glare changes the picture out to {:.1} px from the Moon's centre ({:.1} radii)",
            lens.name,
            centre.0,
            centre.1,
            rho_px,
            sum.0 / sum.2 as f64,
            sum.1 / sum.2 as f64,
            reach,
            reach / rho_px
        );
        save(lens, &with, centre, "glare");
        save(lens, &without, centre, "no-glare");
    }
}

/// The dune over the Cap Ferret spit, where the young Moon of 16 June 2026
/// set over the sea.
fn dune() -> Geodetic {
    Geodetic {
        lon: (-1.2070f64).to_radians(),
        lat: 44.5975f64.to_radians(),
        height: 143.0,
    }
}

/// The Moon with its surface laid on (`tuile_atmosphere::moon_surface`),
/// through the film: the young Moon of 16 June 2026 setting over the spit
/// at 21:23, 21:35 and 21:39 UTC through the 5.9° lens it was measured
/// with (heading 307°, pitch −0.6°, 2160 rows; at 21:23 raised to +1°, the
/// Moon some 2.5° up then and whole in the frame) — whether the maria show
/// under the earthshine — and close views, the Moon centred in a 2° field
/// on 2160 rows: a first quarter (22 June 2026, 21:00 UTC) and a full Moon
/// (30 June 2026, 00:00 UTC) from the same dune. The lens's glare as the
/// film draws it. Each as the film's meter exposes it — what a film gets
/// today, the sky's exposure, the sunlit Moon clipped white — and the two
/// close views again with the look's exposure raised (lowered) by the
/// stops that put the sunlit Moon at middle grey, printed. Prints each
/// Moon's phase, height and size. Run with `--ignored --nocapture`.
#[test]
#[ignore = "pictures only: five frames at 4K"]
fn the_moons_surface_through_the_film() {
    let at = dune();
    let enu = enu_frame(at);
    let heading = 307f64.to_radians();
    let toward = |pitch_deg: f64| {
        let pitch = pitch_deg.to_radians();
        enu.x_axis * heading.sin() * pitch.cos()
            + enu.y_axis * heading.cos() * pitch.cos()
            + enu.z_axis * pitch.sin()
    };
    let spit = toward(-0.6);
    let shots = [
        (
            "spit-2123",
            1_781_644_980.0,
            Some(toward(1.0)),
            5.9f64,
            480u32,
        ),
        ("spit-2135", 1_781_645_700.0, Some(spit), 5.9, 480),
        ("spit-2139", 1_781_645_940.0, Some(spit), 5.9, 480),
        ("first-quarter-2deg", 1_782_162_000.0, None, 2.0, 1440),
        ("full-2deg", 1_782_777_600.0, None, 2.0, 1440),
    ];
    for (name, utc, direction, fovy_deg, crop) in shots {
        let moon = Moon::seen_from(utc, at).expect("the Moon");
        let lens = Lens {
            name,
            direction: direction.unwrap_or(moon.direction_ecef),
            fovy: fovy_deg.to_radians(),
            width: 3840,
            height: 2160,
            supersample: 1,
            crop,
        };
        let Some((picture, to_moon)) = shoot_exposed(&lens, 1.0, utc, at, 0.0) else {
            eprintln!("skipping GPU test: no usable adapter");
            return;
        };
        let centre = pixel_from(&lens, moon.direction_ecef, at);
        let rho_px = moon.angular_radius / (lens.fovy / f64::from(lens.height));
        println!(
            "{name}: phase {:.1}°, lit {:.3}, {:.2}° up, sub-Earth point {:.2}° {:.2}°; Moon at ({:.1}, {:.1}), radius {:.1} px; the sunlit Moon at middle grey {to_moon:+.2} stops from the metered exposure",
            moon.phase_angle.to_degrees(),
            moon.illuminated_fraction,
            moon.elevation_deg,
            moon.sub_observer[0].to_degrees(),
            moon.sub_observer[1].to_degrees(),
            centre.0,
            centre.1,
            rho_px,
        );
        save(&lens, &picture, centre, "surface");
        save(
            &Lens {
                crop: lens.height,
                ..lens
            },
            &picture,
            (f64::from(lens.width) / 2.0, f64::from(lens.height) / 2.0),
            "surface-frame",
        );
        if direction.is_none() {
            let Some((exposed, left)) = shoot_exposed(&lens, 1.0, utc, at, to_moon as f32) else {
                return;
            };
            println!("{name}: exposed {to_moon:+.2} stops for the Moon ({left:+.2} left)");
            save(&lens, &exposed, centre, "surface-for-the-moon");
        }
    }
}
