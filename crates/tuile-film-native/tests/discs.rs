// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The discs' instrument on a real GPU: the sun's and the Moon's light, as
//! the film's frames draw it, measured against what the air lets through
//! ([`tuile_film_native::discs`]). Skipped when the machine has no adapter.

use glam::DVec3;
use tuile_atmosphere::refraction::RefractionTable;
use tuile_atmosphere::{AtmosphereParams, Moonlight};
use tuile_film::{BakedView, FrameCamera, FrameLight, Look};
use tuile_film_gpu::{FilmGpu, Settings};
use tuile_film_native::discs::{measure, Body, DiscLight};
use tuile_film_native::SkyOut;

const A: f64 = 6_378_137.0;
const W: u32 = 96;
const H: u32 = 64;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("discs test"),
                ..Default::default()
            })
            .await
            .ok()
    })
}

/// Up at null island, 1 000 m over it, is +X; north +Z. A body
/// `elevation` degrees up, due south.
fn south_at(elevation: f64) -> DVec3 {
    let e = elevation.to_radians();
    DVec3::new(e.sin(), 0.0, -e.cos())
}

/// The air's refraction from an eye `height` metres over null island
/// (`tuile_atmosphere::refraction`): the film's own medium, the default.
fn refraction_from(height: f64) -> RefractionTable {
    RefractionTable::new(&AtmosphereParams::default(), height)
}

/// Where a body truly along `t` is seen from 1 000 m over null island:
/// lifted in its vertical plane by the air's refraction — where a picture
/// of it is aimed.
fn aim_at(t: DVec3) -> DVec3 {
    let a = refraction_from(1000.0).apparent_of(t.x.clamp(-1.0, 1.0).asin());
    let flat = DVec3::new(0.0, t.y, t.z).normalize();
    flat * a.cos() + DVec3::X * a.sin()
}

/// What a film draws of the sky about `at`, `across` disc diameters high,
/// under the sun along `sun` and the Moon, if any: its light, and the
/// discs measured in it.
fn shoot_light(
    sun: DVec3,
    moon: Option<Moonlight>,
    at: DVec3,
    fovy: f64,
    supersample: u32,
) -> Option<(Vec<f32>, Vec<DiscLight>)> {
    shoot_light_from(1000.0, sun, moon, at, fovy, supersample)
}

/// [`shoot_light`] from an eye `height` metres over null island.
fn shoot_light_from(
    height: f64,
    sun: DVec3,
    moon: Option<Moonlight>,
    at: DVec3,
    fovy: f64,
    supersample: u32,
) -> Option<(Vec<f32>, Vec<DiscLight>)> {
    let (device, queue) = device()?;
    let look = Look {
        to_sun: sun.as_vec3(),
        atmosphere: Some(AtmosphereParams::default()),
        ..Look::default()
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: W,
            height: H,
            supersample,
            look,
        },
    );
    if moon.is_some() {
        let mut light = FrameLight::of(&look);
        light.illumination.moon = moon;
        film.set_light(light);
    }
    let position = DVec3::new(A + height, 0.0, 0.0);
    let up = (DVec3::X - at * at.x).normalize();
    let view = BakedView {
        position: position.to_array(),
        direction: at.to_array(),
        up: up.to_array(),
        viewport_px: [f64::from(W), f64::from(H)],
        fovy_rad: fovy,
    };
    let camera = FrameCamera::of(&view, W as f32 / H as f32);
    let mut encoder = film.render(&camera, &[]).expect("render");
    let texture = film.write_linear(&mut encoder).clone();
    film.queue().submit([encoder.finish()]);
    let linear = read_floats(&film, &texture);
    let (uniform, model) = film.sky_seen().expect("an atmosphere");
    let rows = measure(
        0,
        &linear,
        W,
        H,
        &camera,
        SkyOut {
            uniform: &uniform,
            model,
        },
    );
    Some((linear, rows))
}

/// What a film draws of the sky about `at`: the discs measured in it.
fn shoot(
    sun: DVec3,
    moon: Option<Moonlight>,
    at: DVec3,
    fovy: f64,
    supersample: u32,
) -> Option<Vec<DiscLight>> {
    shoot_light(sun, moon, at, fovy, supersample).map(|(_, rows)| rows)
}

fn read_floats(film: &FilmGpu, texture: &wgpu::Texture) -> Vec<f32> {
    let size = texture.size();
    let row = size.width * 16;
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
        .flat_map(|r| {
            r[..row as usize]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The field of view that draws the sun `across` pixels wide on the
/// test's picture.
fn fovy_for(across: f64) -> f64 {
    let rho = tuile_atmosphere::hillaire::SUN_ANGULAR_RADIUS;
    2.0 * ((2.0 * rho / across) * f64::from(H) / 2.0).atan()
}

fn of(rows: &[DiscLight], body: Body) -> DiscLight {
    *rows
        .iter()
        .find(|r| r.body == body)
        .expect("the body measured")
}

/// A disc carries the light the ground is lit by, whatever its size on the
/// picture: a high sun three, eight and fifty pixels across sends, within
/// a hundredth, its irradiance through the air — its limb law normalised
/// over the disc, its edge an area the pixel covers. Today's limb law was
/// not normalised (its mean, 0.8: defect 2 of the study), and a sun a few
/// pixels across was a step at each pixel.
#[test]
#[ignore = "slow: gpu: a sun's light at any size, ~22 s in debug"]
fn a_sun_carries_the_light_that_lights_the_ground_at_any_size() {
    let sun = south_at(30.0);
    for across in [3.0, 8.0, 50.0] {
        let Some(rows) = shoot(sun, None, aim_at(sun), fovy_for(across), 2) else {
            return;
        };
        let disc = of(&rows, Body::Sun);
        println!("{across} px: {disc:?} ratio {}", disc.ratio());
        assert!(!disc.cut);
        assert!((disc.across_px - across).abs() < 0.1, "{}", disc.across_px);
        assert!(
            (disc.ratio() - 1.0).abs() < 0.01,
            "a sun {across} px across carries {} of its light",
            disc.ratio()
        );
    }
}

/// A sun half set on the planet's horizon shows its upper half, each of
/// its pixels as bright as the air along it lets it be: the half of its
/// light the upper half sends, the image as squeezed as the refraction
/// flattens it. Today the half left by the horizon was dimmed again by the
/// share of the disc over it (defect 1 of the study): a quarter of the
/// light, not a half.
#[test]
fn a_half_set_sun_shows_its_upper_half_at_its_own_brightness() {
    // From 1 000 m the horizon of the air's sphere lies 1.016° under the
    // eye's horizontal; a sun seen there, its centre on the horizon, is
    // truly lower by the air's refraction along that line.
    let horizon = (-1.016f64).to_radians();
    let truly = refraction_from(1000.0).true_of(horizon).to_degrees();
    let sun = south_at(truly);
    let Some(rows) = shoot(sun, None, south_at(-1.016), fovy_for(50.0), 2) else {
        return;
    };
    let disc = of(&rows, Body::Sun);
    println!("{disc:?} ratio {}", disc.ratio());
    assert!(!disc.cut);
    assert!(
        (disc.ratio() - 1.0).abs() < 0.02,
        "a half-set sun carries {} of what its upper half sends",
        disc.ratio()
    );
}

/// The Moon too, normalised already, carries its light at any size: its
/// edge no longer a smoothstep over the outer 4 % of its radius, which took
/// 4 % of it.
#[test]
#[ignore = "slow: gpu: a full moon's light at any size, ~24 s in debug"]
fn a_full_moon_carries_its_light_at_any_size() {
    let sun = south_at(-30.0);
    let to_moon = DVec3::new(0.5f64.sqrt(), 0.5f64.sqrt(), 0.0);
    let moon = Moonlight {
        to_moon_ecef: to_moon,
        phase_angle: 0.05,
        angular_radius: 0.0045,
        moon_rgb: [0.0; 3],
        ecef_to_moon: None,
    };
    for across in [3.0, 8.0, 50.0] {
        let Some(rows) = shoot(sun, Some(moon), aim_at(to_moon), fovy_for(across), 2) else {
            return;
        };
        let disc = of(&rows, Body::Moon);
        println!("{across} px: {disc:?} ratio {}", disc.ratio());
        assert!(!disc.cut);
        assert!(
            (disc.ratio() - 1.0).abs() < 0.01,
            "a full Moon about {across} px across carries {} of its light",
            disc.ratio()
        );
    }
}

/// The nearer body hides the farther: a Moon wider than the sun, over it,
/// leaves nothing of the sun's disc. Today both were added — the sun shone
/// through the Moon in a total eclipse (defect 6).
#[test]
fn the_moon_hides_the_sun_behind_it() {
    let sun = south_at(30.0);
    let moon = Moonlight {
        to_moon_ecef: sun,
        phase_angle: std::f32::consts::PI,
        angular_radius: 0.0050,
        moon_rgb: [0.0; 3],
        ecef_to_moon: None,
    };
    let Some(rows) = shoot(sun, Some(moon), sun, fovy_for(50.0), 2) else {
        return;
    };
    let disc = of(&rows, Body::Sun);
    println!("{disc:?} ratio {}", disc.ratio());
    assert!(
        disc.ratio().abs() < 0.01,
        "the sun behind the Moon shows {} of its light",
        disc.ratio()
    );
}

/// The sun's limb darkens by colour: towards the limb the blue falls
/// faster than the red, as Hestroffer & Magnan's power law has it —
/// `I(μ)/I(1) = μ^α`, `α = −0.023 + 0.292/λ[µm]`, at the engine's 680, 550
/// and 440 nm (A&A 333, 338, 1998; fitted on Neckel & Labs 1994). Drawn
/// fifty pixels across, high, the disc's profile at a tenth and at nine
/// tenths of its radius from the centre against its centre, channel by
/// channel, within 2 %. Today's law is grey, `1 − 0.6 (1 − μ)`: red and blue
/// fall alike.
#[test]
fn the_suns_limb_darkens_by_colour() {
    let sun = south_at(30.0);
    let Some((linear, _)) = shoot_light(sun, None, aim_at(sun), fovy_for(50.0), 2) else {
        return;
    };
    let alpha = [0.680, 0.550, 0.440].map(|l: f64| -0.023 + 0.292 / l);
    // Aimed where the air lifts it, some three pixels over where it is, the
    // disc's centre falls on the picture's middle, a pixel corner; its
    // radius is 25 pixels. The mean of the two pixels astride the row
    // through the centre, `dx` pixels from it.
    let at = |dx: f64| -> [f64; 3] {
        let x = (f64::from(W) / 2.0 + dx - 0.5).round() as u32;
        let mut c = [0.0; 3];
        for y in [H / 2 - 1, H / 2] {
            let i = ((y * W + x) * 4) as usize;
            for k in 0..3 {
                c[k] += 0.5 * f64::from(linear[i + k]);
            }
        }
        c
    };
    let centre = {
        let (a, b) = (at(-0.5), at(0.5));
        [0, 1, 2].map(|k| 0.5 * (a[k] + b[k]))
    };
    for x in [0.5, 0.9] {
        let px = at(x * 25.0);
        let mu: f64 = (1.0 - x * x).sqrt();
        for k in 0..3 {
            let drawn = px[k] / centre[k];
            let law = mu.powf(alpha[k]);
            println!("x {x} channel {k}: drawn {drawn:.4}, law {law:.4}");
            assert!(
                (drawn / law - 1.0).abs() < 0.02,
                "at {x} of the radius, channel {k}: {drawn} of the centre, not {law}"
            );
        }
    }
}

/// The air lifts and flattens a sun on the horizon. From 10 m over the
/// sea, a sun truly 0.4° up is seen some 26′ higher (Sæmundsson 1986,
/// `R = 1.02 cot(h + 10.3/(h + 5.11))′`, at 10 °C and 101 kPa), and its
/// lower limb lifted more than its upper: its height on the picture about
/// 0.88 of its width. Today's rays are straight — the disc stands where it
/// is, round.
#[test]
fn a_sun_on_the_horizon_is_lifted_and_flattened() {
    let saemundsson = |h: f64| 1.02 / (h + 10.3 / (h + 5.11)).to_radians().tan() / 60.0;
    let rho = tuile_atmosphere::hillaire::SUN_ANGULAR_RADIUS.to_degrees();
    let e = 0.4;
    let lifted = e + saemundsson(e);
    let flattened =
        ((e + rho + saemundsson(e + rho)) - (e - rho + saemundsson(e - rho))) / (2.0 * rho);
    let sun = south_at(e);
    // Aimed where Sæmundsson says it is seen.
    let aim = south_at(lifted);
    let fovy = fovy_for(40.0);
    let Some((linear, _)) = shoot_light_from(10.0, sun, None, aim, fovy, 2) else {
        return;
    };
    // The disc's pixels, in red — the channel the air dims least across
    // it: brighter than a tenth of the brightest.
    let red = |i: usize| f64::from(linear[i]);
    let peak = (0..(W * H) as usize)
        .map(|p| red(4 * p))
        .fold(0.0, f64::max);
    let lit = |x: u32, y: u32| red(((y * W + x) * 4) as usize) > 0.1 * peak;
    let (mut rows, mut cols) = (Vec::new(), Vec::new());
    for y in 0..H {
        for x in 0..W {
            if lit(x, y) {
                rows.push(y);
                cols.push(x);
            }
        }
    }
    assert!(!rows.is_empty(), "no disc on the picture");
    let (top, bottom) = (
        *rows.iter().min().expect("a row"),
        *rows.iter().max().expect("a row"),
    );
    let (left, right) = (
        *cols.iter().min().expect("a column"),
        *cols.iter().max().expect("a column"),
    );
    assert!(
        top > 0 && bottom < H - 1 && left > 0 && right < W - 1,
        "the disc is cut by the picture"
    );
    let height = f64::from(bottom - top + 1);
    let width = f64::from(right - left + 1);
    // Where its middle row is seen, against the aim, in degrees.
    let middle = 0.5 * f64::from(top + bottom) + 0.5;
    let per_px = ((fovy / 2.0).tan() * (f64::from(H) / 2.0 - middle) / (f64::from(H) / 2.0))
        .atan()
        .to_degrees();
    let seen = lifted + per_px;
    println!(
        "disc {width}×{height} px, oblateness {:.3} (Sæmundsson's {flattened:.3}); its middle seen {:.3}° up, {:.3}° by Sæmundsson",
        height / width,
        seen,
        lifted
    );
    assert!(
        (height / width - flattened).abs() < 0.05,
        "oblateness {} against {flattened}",
        height / width
    );
    assert!(
        (seen - lifted).abs() < 0.05,
        "seen {seen}° up, not {lifted}°"
    );
}

/// Moonlight is warmer than sunlight: the Moon's reflectance rises towards
/// the red (its B − V 0.92 against the Sun's 0.65, V − R 0.48 against
/// 0.36). Through the same air at the same height, the Moon's light's red
/// over its blue is the Sun's times 1.43, within 2 %. Before, the Moon was
/// lit grey: the Sun's colour.
#[test]
fn moonlight_is_warmer_than_sunlight() {
    let up = south_at(30.0);
    let Some(day) = shoot(up, None, up, fovy_for(50.0), 2) else {
        return;
    };
    let sun = of(&day, Body::Sun);
    let moon = Moonlight {
        to_moon_ecef: up,
        phase_angle: 0.05,
        angular_radius: 0.0045,
        moon_rgb: [0.0; 3],
        ecef_to_moon: None,
    };
    let Some(night) = shoot(south_at(-30.0), Some(moon), up, fovy_for(50.0), 2) else {
        return;
    };
    let moon = of(&night, Body::Moon);
    let red_over_blue = |m: [f64; 3]| m[0] / m[2];
    let warmer = red_over_blue(moon.measured) / red_over_blue(sun.measured);
    println!("the Moon's red over blue against the Sun's: {warmer:.4}");
    assert!((warmer / 1.432 - 1.0).abs() < 0.02, "{warmer}");
}

/// The lens's point-spread function as `glare_of` (`hillaire.wgsl`) spreads
/// a source's light, in sr⁻¹, at `theta` radians from it and azimuth `phi`
/// about it: a core and a halo, two normalised Lorentzian profiles holding
/// 4 % and 1 % of the light, the core drawn into a faint six-pointed star.
fn lens_spread(theta: f64, phi: f64) -> f64 {
    let lorentzian =
        |t0: f64| t0 / (2.0 * std::f64::consts::PI * (theta * theta + t0 * t0).powf(1.5));
    let star = 1.0 + 0.5 * (3.0 * phi).cos().abs().powi(64) * (-theta / 0.08).exp();
    0.04 * lorentzian(0.026) * star + 0.01 * lorentzian(0.1)
}

/// A frame of the sky about `at` under the Moon, the sun under the
/// horizon, with the lens's glare `glare` and `stops` over the meter's
/// exposure, its contrast and saturation none: its light before the glare
/// (linear RGBA, the renderer's units), its picture (RGBA bytes), its
/// uniform, and the Moon's light at the eye in the model's units, as
/// `glare` in `present.wgsl` takes it (`body_light · moonlight()`, the
/// Moon well over the horizon).
struct Glared {
    linear: Vec<f32>,
    picture: Vec<[u8; 4]>,
    uniform: tuile_atmosphere::gpu::AtmosphereUniform,
    moon_light: [f64; 3],
}

fn shoot_glared(moon: Moonlight, at: DVec3, fovy: f64, glare: f32, stops: f32) -> Option<Glared> {
    let (device, queue) = device()?;
    let look = Look {
        to_sun: south_at(-30.0).as_vec3(),
        atmosphere: Some(AtmosphereParams::default()),
        contrast: 1.0,
        saturation: 1.0,
        glare,
        exposure_ev: Look::default().exposure_ev + stops,
        ..Look::default()
    };
    let mut film = FilmGpu::new(
        device,
        queue,
        Settings {
            width: W,
            height: H,
            supersample: 1,
            look,
        },
    );
    let mut light = FrameLight::of(&look);
    light.illumination.moon = Some(moon);
    film.set_light(light);
    let up = (DVec3::X - at * at.x).normalize();
    let view = BakedView {
        position: [A + 1000.0, 0.0, 0.0],
        direction: at.to_array(),
        up: up.to_array(),
        viewport_px: [f64::from(W), f64::from(H)],
        fovy_rad: fovy,
    };
    let camera = FrameCamera::of(&view, W as f32 / H as f32);
    let mut encoder = film.render(&camera, &[]).expect("render");
    let texture = film.write_linear(&mut encoder).clone();
    film.queue().submit([encoder.finish()]);
    let linear = read_floats(&film, &texture);
    let picture = read_rgba(&film);
    let (uniform, model) = film.sky_seen().expect("an atmosphere");
    let v = |a: [f32; 4]| DVec3::new(f64::from(a[0]), f64::from(a[1]), f64::from(a[2]));
    let t = model.transmittance(
        tuile_atmosphere::hillaire::LUT_RADIUS + f64::from(uniform.sun[3]),
        v(uniform.up).normalize().dot(at),
    );
    let moon_light =
        [0, 1, 2].map(|c| t[c] * f64::from(uniform.moon[3]) * f64::from(uniform.moon_colour[c]));
    Some(Glared {
        linear,
        picture,
        uniform,
        moon_light,
    })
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

/// A picture's byte back to display-linear light: the sRGB curve undone.
fn display_linear(byte: u8) -> f64 {
    let v = f64::from(byte) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The lens spreads the Moon's light as it spreads the sun's: about a full
/// Moon 45° up, twelve pixels across, from 2.5 to 5 of its radii, the glare
/// in the picture is the Moon's light at the eye times the lens's spread
/// ([`lens_spread`]) and the look's glare, within 15 %. The glare is read
/// as the picture with it less the light under it: the bytes undone by the
/// sRGB curve, the white balance read off the same frame drawn without
/// glare (its bytes over its light), each pixel's light taken away, where
/// the picture stays under the roll-off's knee. The levels are set from a
/// first frame: the sky some 6 % of white, the glare some 15 % at the
/// inner radius. Before, the Moon's glare was cut to a fifth of the sun's
/// spread: a fifth of this.
#[test]
fn the_lens_spreads_the_moons_light_as_it_spreads_the_suns() {
    let rho = 0.0045;
    let to_moon = DVec3::new(0.5f64.sqrt(), 0.5f64.sqrt(), 0.0);
    let moon = Moonlight {
        to_moon_ecef: to_moon,
        phase_angle: 0.05,
        angular_radius: rho as f32,
        moon_rgb: [0.0; 3],
        ecef_to_moon: None,
    };
    let s = aim_at(to_moon);
    let fovy = 2.0 * ((2.0 * rho / 12.0) * f64::from(H) / 2.0).atan();
    // Each pixel's line of sight, as `present` builds it, and its angle and
    // azimuth from the Moon where the air lifts it.
    let f = s;
    let u = (DVec3::X - f * f.x).normalize();
    let r = f.cross(u);
    let t = (fovy / 2.0).tan();
    let aspect = f64::from(W) / f64::from(H);
    let around: Vec<(usize, f64, f64)> = (0..(W * H) as usize)
        .filter_map(|k| {
            let (i, j) = ((k % W as usize) as f64, (k / W as usize) as f64);
            let x = (i + 0.5) / f64::from(W) * 2.0 - 1.0;
            let y = 1.0 - (j + 0.5) / f64::from(H) * 2.0;
            let d = (f + r * (x * t * aspect) + u * (y * t)).normalize();
            let c = d.dot(s).clamp(-1.0, 1.0);
            let theta = c.acos();
            let off = d - s * c;
            let phi = off.dot(u).atan2(off.dot(r));
            ((2.5 * rho..5.0 * rho).contains(&theta)).then_some((k, theta, phi))
        })
        .collect();
    let luma = |c: [f64; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let rgb = |l: &[f32], k: usize| [0, 1, 2].map(|c| f64::from(l[4 * k + c]));
    let grade =
        |u: &tuile_atmosphere::gpu::AtmosphereUniform| [0, 1, 2].map(|c| f64::from(u.grade[c]));
    // The levels.
    let Some(first) = shoot_glared(moon, s, fovy, 0.0, 0.0) else {
        return;
    };
    let g = grade(&first.uniform);
    let sky = around
        .iter()
        .map(|&(k, ..)| {
            let l = rgb(&first.linear, k);
            luma([0, 1, 2].map(|c| l[c] * g[c]))
        })
        .sum::<f64>()
        / around.len() as f64;
    let stops = (0.06 / sky.max(1e-12)).log2().clamp(-12.0, 24.0) as f32;
    let Some(bare) = shoot_glared(moon, s, fovy, 0.0, stops) else {
        return;
    };
    let g = grade(&bare.uniform);
    let illuminance = [0, 1, 2].map(|c| f64::from(bare.uniform.illuminance[c]));
    let at_inner = luma([0, 1, 2].map(|c| g[c] * illuminance[c] * bare.moon_light[c]))
        * lens_spread(2.5 * rho, 0.0);
    let glare = (0.15 / at_inner.max(1e-30)) as f32;
    let Some(glared) = shoot_glared(moon, s, fovy, glare, stops) else {
        return;
    };
    let knee = 0.9 * f64::from(glared.uniform.grade[3]);
    let shown = |p: &[[u8; 4]], k: usize| [0, 1, 2].map(|c| display_linear(p[k][c]));
    // The white balance, off the frame without glare.
    let kept: Vec<_> = around
        .iter()
        .filter(|&&(k, ..)| {
            luma(shown(&bare.picture, k)) < knee && luma(shown(&glared.picture, k)) < knee
        })
        .collect();
    assert!(kept.len() > 200, "{} pixels under the knee", kept.len());
    let white = [0, 1, 2].map(|c| {
        kept.iter()
            .map(|&&(k, ..)| shown(&bare.picture, k)[c])
            .sum::<f64>()
            / kept
                .iter()
                .map(|&&(k, ..)| rgb(&bare.linear, k)[c])
                .sum::<f64>()
    });
    let illuminance = [0, 1, 2].map(|c| f64::from(glared.uniform.illuminance[c]));
    let strength = f64::from(glared.uniform.discs[2]);
    let (mut read, mut want) = (0.0, 0.0);
    for &&(k, theta, phi) in &kept {
        let picture = shown(&glared.picture, k);
        let under = rgb(&glared.linear, k);
        read += luma([0, 1, 2].map(|c| picture[c] / white[c] - under[c]));
        let spread = lens_spread(theta, phi) * theta.cos().powi(2) * strength;
        want += luma([0, 1, 2].map(|c| glared.moon_light[c] * illuminance[c] * spread));
    }
    let ratio = read / want;
    println!(
        "{} pixels, {stops:+.1} EV, glare ×{glare:.3e}: read {read:.4e} against {want:.4e}, {ratio:.4}",
        kept.len()
    );
    assert!(
        (ratio - 1.0).abs() < 0.15,
        "the glare about the Moon is {ratio} of its light spread by the lens"
    );
}
