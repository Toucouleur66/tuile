// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The Moon's disc as the shader draws it (`sky_seen`, the film's and the
//! viewer's one sky), read back as pictures: a grid of lines of sight about
//! the Moon, one a pixel, each drawn for its pixel's angle.
//!
//! The scene is the dusk a time-lapse showed wrongly: Pyla, 152 m up,
//! 2026-06-17 20:56 UTC, the sun 9.4° under the horizon, the Moon 11 % lit
//! 13° up in the west-north-west, Venus 0.63° over it. Its camera was a
//! 60° field on 720 rows: there the Moon was drawn as a white ball twice
//! its size, with no phase. Here it is drawn at that size, through a long
//! lens (a 20° field on 3840 columns) and, for the pictures, closer.
//!
//! What a picture shows is the frame's own response: its exposure, metered
//! by the engine on the time-lapse's own view, its white balance and
//! highlight roll-off, the sRGB curve — 8 bits. Set `TUILE_MOON_PICTURES`
//! to a directory to have the pictures written there (else
//! `target/test-renders/`).

#![cfg(feature = "wgpu")]

use std::f64::consts::PI;
use std::path::PathBuf;

use glam::{DMat3, DVec3};
use tuile_atmosphere::gpu::{layout, AtmosphereGpu, AtmosphereUniform, SkyViewPass};
use tuile_atmosphere::hillaire::{metering, Moment};
use tuile_atmosphere::moon_light::MoonDisc;
use tuile_atmosphere::moon_surface::{moon_surface, MoonSurface};
use tuile_atmosphere::{
    AtmosphereFrame, AtmosphereParams, LutAtmosphere, Moon, Moonlight, SkyLook, Sun,
};
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};

/// 2026-06-17 20:56 UTC.
const DUSK: f64 = 1_781_729_760.0;

/// Pyla, at the camera's height.
fn pyla() -> Geodetic {
    Geodetic {
        lon: (-1.214f64).to_radians(),
        lat: 44.586f64.to_radians(),
        height: 152.0,
    }
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    atmosphere: AtmosphereGpu,
    pipeline: wgpu::ComputePipeline,
    probe_layout: wgpu::BindGroupLayout,
}

const PROBE: &str = r"
@group(1) @binding(0) var<storage, read> probes: array<vec4f>;
@group(1) @binding(1) var<storage, read_write> results: array<vec4f>;

@compute @workgroup_size(64)
fn probe(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if (i >= arrayLength(&probes)) { return; }
    let p = probes[i];
    let n = normalize(p.xyz);
    let t = transmittance(atmosphere.sun.w, dot(atmosphere.up.xyz, n));
    let moon = disc_seen(n, n, p.w, body_of(1u));
    // The disc's own radiance before the air: what the Moon sends, in the
    // model's units; the whole sky; the air's transmittance.
    results[3u * i] = vec4f(moon.radiance / max(t, vec3f(1e-30)), moon.cover);
    results[3u * i + 1u] = vec4f(sky_seen(n, p.w), 0.0);
    results[3u * i + 2u] = vec4f(t, 0.0);
}
";

fn gpu() -> Option<Gpu> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).ok()?;
    if device.limits().max_compute_workgroups_per_dimension == 0 {
        return None;
    }
    let bgl = layout(&device, wgpu::ShaderStages::COMPUTE, true);
    let mut atmosphere = AtmosphereGpu::new(&device, &bgl, SkyViewPass::Compute);
    atmosphere.hold_with(&queue, AtmosphereParams::default(), LutAtmosphere::of);
    let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let probe_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("moon probe"),
        entries: &[storage(0, true), storage(1, false)],
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("moon probe"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{}{}\n{}\n{PROBE}",
                tuile_atmosphere::hillaire::wgsl_bindings(0),
                tuile_atmosphere::hillaire::WGSL,
                tuile_atmosphere::gpu::SEEN_WGSL
            )
            .into(),
        ),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("moon probe"),
        bind_group_layouts: &[Some(&bgl), Some(&probe_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("moon probe"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    Some(Gpu {
        device,
        queue,
        atmosphere,
        pipeline,
        probe_layout,
    })
}

/// The sky of one instant at Pyla, exposed as the engine meters the
/// time-lapse's view (heading 310°, pitch −4°, a 60° field, 16:9).
struct Sky {
    uniform: AtmosphereUniform,
    to_moon: DVec3,
    /// The Moon's disc as the uniform carries it.
    disc: MoonDisc,
    /// The turn into the Moon's frame, when its surface is laid on.
    frame: Option<DMat3>,
}

fn sky(moment: Moment) -> Sky {
    let at = pyla();
    let eye = geodetic_to_ecef(at);
    let enu = enu_frame(at);
    let (heading, pitch) = (310f64.to_radians(), (-4f64).to_radians());
    let forward = enu.x_axis * heading.sin() * pitch.cos()
        + enu.y_axis * heading.cos() * pitch.cos()
        + enu.z_axis * pitch.sin();
    let right = forward.cross(enu.z_axis).normalize();
    let up = right.cross(forward);
    let half = 30f64.to_radians().tan();
    let metered = metering(
        eye,
        forward,
        right * half * 16.0 / 9.0,
        up * half,
        &AtmosphereFrame::at(at),
        0.0,
    );
    let model = LutAtmosphere::of(AtmosphereParams::default());
    let look = SkyLook::default();
    let to_moon = moment.moon.expect("a Moon").to_moon_ecef;
    let frame = moment.moon.and_then(|m| m.ecef_to_moon);
    let light = model.light(&model, at, moment, &metered, look.calibration);
    let uniform = AtmosphereUniform::new(
        &AtmosphereParams::default(),
        &light,
        eye,
        look.exposure_scale(&light),
        tuile_atmosphere::stars::j2000_to_ecef(DUSK).transpose(),
        &look,
    )
    .seen_from(&light, eye)
    .with_planets(&tuile_atmosphere::planets::lights_at(DUSK));
    let u = &uniform;
    let disc = MoonDisc {
        alpha: f64::from(u.moon_shade[3]),
        mean: f64::from(u.moon_shade[0]),
        earthshine: f64::from(u.moon_shade[1]) * f64::from(u.moon_shade[0]),
        centroid: f64::from(u.moon_light[0]),
        variance: [f64::from(u.moon_light[1]), f64::from(u.moon_light[2])],
    };
    Sky {
        uniform,
        to_moon,
        disc,
        frame,
    }
}

/// The real dusk, the Moon uniform and smooth: what its phase's law alone
/// draws (its surface's tests lay the surface on).
fn dusk() -> (Sky, tuile_atmosphere::MoonSeen) {
    let seen = Moon::seen_from(DUSK, pyla()).expect("the Moon");
    let sky = sky(Moment {
        to_sun_ecef: Sun::at_unix_seconds(DUSK).direction_ecef,
        moon: Some(Moonlight {
            ecef_to_moon: None,
            ..Moonlight::of(&seen)
        }),
        compensation_ev: 0.0,
    });
    (sky, seen)
}

/// The dusk's Moon where it is, in another phase: the sun put `π − alpha`
/// from it, straight under it across the sky — the crescent's light then
/// on its lower limb. Uniform and smooth.
fn phase(alpha: f64) -> Sky {
    phase_of(alpha, false)
}

/// [`phase`], with the Moon's surface laid on as it faced Pyla at the dusk
/// when `surface` says so.
fn phase_of(alpha: f64, surface: bool) -> Sky {
    let seen = Moon::seen_from(DUSK, pyla()).expect("the Moon");
    let m = seen.direction_ecef;
    let up = enu_frame(pyla()).z_axis;
    let down = -(up - m * m.dot(up)).normalize();
    let psi = PI - alpha;
    sky(Moment {
        to_sun_ecef: m * psi.cos() + down * psi.sin(),
        moon: Some(Moonlight {
            phase_angle: alpha as f32,
            ecef_to_moon: surface.then_some(seen.ecef_to_moon),
            ..Moonlight::of(&seen)
        }),
        compensation_ev: 0.0,
    })
}

/// A camera about the Moon: `pixel` radians a pixel, `size` pixels square,
/// the zenith up.
struct View {
    pixel: f64,
    size: usize,
    centre: DVec3,
    right: DVec3,
    up: DVec3,
}

impl View {
    fn about(to_moon: DVec3, pixel: f64, size: usize) -> Self {
        let zenith = enu_frame(pyla()).z_axis;
        let up = (zenith - to_moon * to_moon.dot(zenith)).normalize();
        let right = to_moon.cross(up).normalize();
        Self {
            pixel,
            size,
            centre: to_moon,
            right,
            up,
        }
    }

    /// The line of sight through the centre of pixel (`i`, `j`), rows down.
    fn line(&self, i: usize, j: usize) -> DVec3 {
        let h = self.size as f64 / 2.0;
        let x = (i as f64 + 0.5 - h) * self.pixel;
        let y = (h - j as f64 - 0.5) * self.pixel;
        (self.centre + self.right * x + self.up * y).normalize()
    }

    /// Where `d` falls, in pixels from the centre: right, up.
    fn offset(&self, d: DVec3) -> (f64, f64) {
        let d = d / d.dot(self.centre);
        (d.dot(self.right) / self.pixel, d.dot(self.up) / self.pixel)
    }
}

/// One pixel, read back.
#[derive(Debug, Clone, Copy)]
struct Seen {
    /// The Moon's disc before the air, the model's units.
    moon: [f32; 3],
    /// The share of the pixel it covers.
    cover: f32,
    /// The whole sky, pre-exposed.
    sky: [f32; 3],
    /// The air's transmittance.
    through: [f32; 3],
}

fn luma(c: [f32; 3]) -> f64 {
    0.2126 * f64::from(c[0]) + 0.7152 * f64::from(c[1]) + 0.0722 * f64::from(c[2])
}

fn draw(gpu: &mut Gpu, sky: &Sky, view: &View) -> Vec<Seen> {
    draw_for(gpu, sky, view, view.pixel)
}

/// [`draw`], each line of sight drawn as if its pixel were `drawn` radians
/// wide: what the shader spreads a disc's edge over and reads the Moon's
/// table at the level of.
fn draw_for(gpu: &mut Gpu, sky: &Sky, view: &View, drawn: f64) -> Vec<Seen> {
    let lines: Vec<[f32; 4]> = (0..view.size * view.size)
        .map(|k| {
            let d = view.line(k % view.size, k / view.size).as_vec3();
            [d.x, d.y, d.z, drawn as f32]
        })
        .collect();
    lines
        .chunks(60_000)
        .flat_map(|c| probe(gpu, sky, c))
        .collect()
}

fn probe(gpu: &mut Gpu, sky: &Sky, lines: &[[f32; 4]]) -> Vec<Seen> {
    use wgpu::util::DeviceExt;
    let device = &gpu.device;
    gpu.queue
        .write_buffer(&gpu.atmosphere.uniform, 0, bytemuck::bytes_of(&sky.uniform));
    gpu.atmosphere.sky_view_stale = true;
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(lines),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (lines.len() * 3 * 16) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &gpu.probe_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: input.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    gpu.atmosphere.record_sky_view(&mut encoder);
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&gpu.pipeline);
        pass.set_bind_group(0, &gpu.atmosphere.bind, &[]);
        pass.set_bind_group(1, &bind, &[]);
        pass.dispatch_workgroups((lines.len() as u32).div_ceil(64), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
    gpu.queue.submit([encoder.finish()]);
    read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = read.slice(..).get_mapped_range().expect("mapped").to_vec();
    let f: &[f32] = bytemuck::cast_slice(&data);
    (0..lines.len())
        .map(|i| {
            let v = |k: usize| {
                [
                    f[12 * i + 4 * k],
                    f[12 * i + 4 * k + 1],
                    f[12 * i + 4 * k + 2],
                ]
            };
            Seen {
                moon: v(0),
                cover: f[12 * i + 3],
                sky: v(1),
                through: v(2),
            }
        })
        .collect()
}

/// A linear, pre-exposed colour as the display shows it, 0–255 a channel,
/// not rounded: `gain` times the exposure, the white balance, the roll-off
/// of highlights (`graded`), the sRGB curve.
fn display(sky: &Sky, linear: [f32; 3], gain: f64) -> [f64; 3] {
    let g = sky.uniform.grade;
    let c = [0, 1, 2].map(|i| f64::from(linear[i] * g[i]) * gain);
    let knee = f64::from(g[3]);
    let lit = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let c = if lit > knee {
        let bent = knee + (1.0 - knee) * ((lit - knee) / (1.0 - knee)).min(10.0).tanh();
        c.map(|v| v * bent / lit)
    } else {
        c
    };
    c.map(|x| {
        let x = x.clamp(0.0, 1.0);
        255.0
            * if x <= 0.003_130_8 {
                12.92 * x
            } else {
                1.055 * x.powf(1.0 / 2.4) - 0.055
            }
    })
}

/// The sky with the Moon taken away: what the pixel would be without it.
fn behind(sky: &Sky, s: &Seen) -> [f32; 3] {
    let i = sky.uniform.illuminance;
    [0, 1, 2].map(|c| s.sky[c] - s.moon[c] * s.through[c] * i[c])
}

/// The Moon's light in a picture, measured: its sum over the pixels
/// (radiance times solid angle, before the air), the centre of that light
/// in pixels (right, up) from the disc's centre, and the share of the
/// pixels inside the disc that its sunlit side lights — brighter than
/// twice its night side's earthshine.
struct Measured {
    light: f64,
    centre: (f64, f64),
    lit_share: f64,
}

fn measure(sky: &Sky, view: &View, seen: &[Seen]) -> Measured {
    let (mut light, mut x, mut y) = (0.0, 0.0, 0.0);
    let u = &sky.uniform;
    let night = f64::from(u.moon[3] * u.moon_shade[1] / u.moon_shade[2]);
    let (mut inside, mut lit) = (0usize, 0usize);
    let h = view.size as f64 / 2.0;
    for (k, s) in seen.iter().enumerate() {
        let l = luma(s.moon);
        let px = (k % view.size) as f64 + 0.5 - h;
        let py = h - (k / view.size) as f64 - 0.5;
        light += l;
        x += l * px;
        y += l * py;
        if s.cover >= 0.5 {
            inside += 1;
            lit += usize::from(l > 2.0 * night);
        }
    }
    Measured {
        light: light * view.pixel * view.pixel,
        centre: (x / light, y / light),
        lit_share: lit as f64 / inside.max(1) as f64,
    }
}

/// The Moon's light outside the air, its earthshine with it, in the
/// model's units: what its pixels must add up to.
fn moon_light(sky: &Sky) -> f64 {
    f64::from(sky.uniform.moon[3]) * sky.disc.total()
}

fn rho(sky: &Sky) -> f64 {
    f64::from(sky.uniform.moon_disc[3])
}

/// The side of the disc towards the sun across the sky, in the picture:
/// (right, up), a unit.
fn sunward(sky: &Sky, view: &View) -> (f64, f64) {
    let s = DVec3::new(
        f64::from(sky.uniform.moon_disc[0]),
        f64::from(sky.uniform.moon_disc[1]),
        f64::from(sky.uniform.moon_disc[2]),
    );
    let (a, b) = (s.dot(view.right), s.dot(view.up));
    let n = a.hypot(b);
    (a / n, b / n)
}

/// A 60° field on 720 rows, `samples` to a pixel's side: the time-lapse's
/// own camera.
fn wide(samples: usize) -> f64 {
    2.0 * 30f64.to_radians().tan() / (720 * samples) as f64
}

/// A 20° horizontal field on 3840 columns, two samples a side: the long
/// lens the shot is reframed with.
fn long_lens() -> f64 {
    2.0 * 10f64.to_radians().tan() / (3840 * 2) as f64
}

fn pictures() -> PathBuf {
    let dir = std::env::var_os("TUILE_MOON_PICTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-renders")
        });
    std::fs::create_dir_all(&dir).expect("pictures directory");
    dir
}

/// The picture as the display shows it, `samples` to a pixel's side
/// averaged, `gain` times the frame's exposure, written as a PNG.
fn save(sky: &Sky, view: &View, seen: &[Seen], samples: usize, gain: f64, name: &str) {
    let w = view.size / samples;
    let mut img = image::RgbImage::new(w as u32, w as u32);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let mut sum = [0f32; 3];
        for j in 0..samples {
            for i in 0..samples {
                let s = seen[(y as usize * samples + j) * view.size + x as usize * samples + i].sky;
                for c in 0..3 {
                    sum[c] += s[c] / (samples * samples) as f32;
                }
            }
        }
        let d = display(sky, sum, gain);
        *p = image::Rgb(d.map(|v| v.round() as u8));
    }
    let path = pictures().join(format!("moon-{name}.png"));
    img.save(&path).expect("save");
    println!("wrote {}", path.display());
}

/// The dusk's Moon through the long lens: a crescent where the ephemeris
/// puts it — its light on the side the bright limb's position angle says,
/// lit over the share of its disc the phase says — carrying its light.
#[test]
fn the_dusk_moon_through_a_long_lens_is_the_ephemeris_crescent() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let (sky, seen) = dusk();
    let pixel = long_lens();
    let rho_px = rho(&sky) / pixel;
    let view = View::about(sky.to_moon, pixel, (2.0 * rho_px) as usize + 24);
    let drawn = draw(&mut gpu, &sky, &view);
    let m = measure(&sky, &view, &drawn);
    println!(
        "ρ {rho_px:.1} px, light {:.4e} vs {:.4e}, centre {:?}, lit {:.4} vs {:.4}",
        m.light,
        moon_light(&sky),
        m.centre,
        m.lit_share,
        seen.illuminated_fraction
    );
    assert!(
        (m.light / moon_light(&sky) - 1.0).abs() < 0.01,
        "the disc carries {} of its light",
        m.light / moon_light(&sky)
    );
    assert!(
        (m.lit_share - seen.illuminated_fraction).abs() < 0.005,
        "{} of the disc lit, the phase says {}",
        m.lit_share,
        seen.illuminated_fraction
    );
    // The bright limb's position angle, from the north of date through
    // east, as the picture shows it.
    let north = (DVec3::Z - sky.to_moon * sky.to_moon.z).normalize();
    let east = DVec3::Z.cross(sky.to_moon).normalize();
    let towards = view.right * m.centre.0 + view.up * m.centre.1;
    let angle = towards
        .dot(east)
        .atan2(towards.dot(north))
        .to_degrees()
        .rem_euclid(360.0);
    let want = seen.bright_limb_angle.to_degrees();
    let apart = (angle - want)
        .rem_euclid(360.0)
        .min((want - angle).rem_euclid(360.0));
    assert!(
        apart < 1.0,
        "the crescent faces {angle}°, the ephemeris says {want}°"
    );
    // Its light is where the law puts it: the centre of the light along the
    // way to the sun.
    let along = m.centre.0.hypot(m.centre.1) / rho_px;
    assert!(
        (along - sky.disc.centroid).abs() < 0.02,
        "the light's centre {along} of the radius out, the law's {}",
        sky.disc.centroid
    );
    save(&sky, &view, &drawn, 2, 1.0, "dusk-long-lens");
}

/// A thin crescent, a quarter and a full Moon, drawn large: each lit over
/// the share of its disc its phase says, its light on its sunward side.
#[test]
fn a_crescent_a_quarter_and_a_full_moon_are_lit_where_their_phase_says() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    for alpha_deg in [160.0f64, 90.0, 4.0] {
        let alpha = alpha_deg.to_radians();
        let sky = phase(alpha);
        let pixel = long_lens();
        let rho_px = rho(&sky) / pixel;
        let view = View::about(sky.to_moon, pixel, (2.0 * rho_px) as usize + 24);
        let drawn = draw(&mut gpu, &sky, &view);
        let m = measure(&sky, &view, &drawn);
        let want = 0.5 * (1.0 + alpha.cos());
        println!(
            "{alpha_deg}°: lit {:.4} vs {want:.4}, centre {:?}",
            m.lit_share, m.centre
        );
        assert!(
            (m.lit_share - want).abs() < 0.005,
            "{alpha_deg}°: {} of the disc lit, the phase says {want}",
            m.lit_share
        );
        let (a, b) = sunward(&sky, &view);
        let along = (m.centre.0 * a + m.centre.1 * b) / rho_px;
        let across = (m.centre.1 * a - m.centre.0 * b) / rho_px;
        assert!(
            (along - sky.disc.centroid).abs() < 0.02 && across.abs() < 0.01,
            "{alpha_deg}°: the light's centre {along} along, {across} across; the law's {}",
            sky.disc.centroid
        );
        assert!(
            (m.light / moon_light(&sky) - 1.0).abs() < 0.01,
            "{alpha_deg}°: the disc carries {} of its light",
            m.light / moon_light(&sky)
        );
    }
}

/// Through the time-lapse's own 60° lens the Moon is six pixels across,
/// its crescent under one: drawn as an image of its light, it is a short
/// arc on its sunward limb, not a ball. Thousands of times white at the
/// dusk's exposure, it clips — but nothing of it reaches past the disc by
/// more than the image's two pixels, its white is no wider than the disc,
/// and it carries its light. With one sample a pixel and with two.
#[test]
fn a_moon_six_pixels_across_is_an_arc_of_its_light_not_a_ball() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let (sky, _) = dusk();
    for samples in [1usize, 2] {
        let pixel = wide(samples);
        let rho_px = rho(&sky) / pixel;
        let view = View::about(sky.to_moon, pixel, 40 * samples);
        let drawn = draw(&mut gpu, &sky, &view);
        let m = measure(&sky, &view, &drawn);
        println!(
            "{samples} a side: ρ {rho_px:.2} px, light {:.4}, centre {:?}",
            m.light / moon_light(&sky),
            m.centre
        );
        assert!(
            (m.light / moon_light(&sky) - 1.0).abs() < 0.015,
            "{samples}: the disc carries {} of its light",
            m.light / moon_light(&sky)
        );
        let (a, b) = sunward(&sky, &view);
        let along = (m.centre.0 * a + m.centre.1 * b) / rho_px;
        assert!(
            along > 0.6,
            "{samples}: its light is {along} of the radius sunward"
        );
        // Where the Moon shows at all on the display, and where it is white.
        let h = view.size as f64 / 2.0;
        let (mut reach, mut white) = (0.0f64, 0usize);
        for (k, s) in drawn.iter().enumerate() {
            let with = display(&sky, s.sky, 1.0);
            let without = display(&sky, behind(&sky, s), 1.0);
            let shows = (0..3).any(|c| with[c] - without[c] >= 1.0);
            if shows {
                let r = ((k % view.size) as f64 + 0.5 - h).hypot(h - (k / view.size) as f64 - 0.5);
                reach = reach.max(r);
            }
            white += usize::from(with.iter().all(|&v| v >= 250.0));
        }
        let disc_area = PI * rho_px * rho_px;
        println!("{samples}: reach {reach:.2} px, white {white} px, disc {disc_area:.1} px");
        assert!(
            reach <= rho_px + 2.0 * samples as f64 + 0.75,
            "{samples}: the Moon shows {reach} px from its centre, its disc is {rho_px}"
        );
        assert!(
            (white as f64) <= disc_area,
            "{samples}: {white} px white, the disc is {disc_area}"
        );
        save(
            &sky,
            &view,
            &drawn,
            samples,
            1.0,
            &format!("dusk-wide-ss{samples}"),
        );
    }
}

/// A thin crescent on a disc tens of pixels across — the young Moon of
/// 16 June 2026 through a 5.9° lens on 720 rows: 34 pixels in radius, its
/// crescent 3 pixels thick and some 60 long — is drawn as an arc, by the
/// law: no light beside it where the law has only the night side's. A
/// crescent's image, a Gaussian of its light's moments, cannot draw a long
/// curved arc, and drawn here it was a soft oval beside a sharp one.
#[test]
fn a_thin_crescent_on_a_wide_disc_is_an_arc_and_nothing_beside_it() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let sky = phase(155f64.to_radians());
    let rho_px = 33.7;
    let pixel = rho(&sky) / rho_px;
    let size = (2.0 * rho_px) as usize + 24;
    let view = View::about(sky.to_moon, pixel, size);
    let drawn = draw(&mut gpu, &sky, &view);
    let (a, b) = sunward(&sky, &view);
    let h = size as f64 / 2.0;
    // The law at each pixel's centre, on the unit disc.
    let law = |i: usize, j: usize| {
        let (x, y) = (i as f64 + 0.5 - h, h - j as f64 - 0.5);
        let x1 = (x * a + y * b) / rho_px;
        let x2 = (y * a - x * b) / rho_px;
        sky.disc.law(x1, x2)
    };
    let night_law = sky.disc.law(-0.5, 0.0);
    // Lit by the law within two pixels.
    let lit_near = |i: usize, j: usize| {
        (-2i64..=2).any(|dj| {
            (-2i64..=2).any(|di| {
                let (ii, jj) = (i as i64 + di, j as i64 + dj);
                ii >= 0
                    && jj >= 0
                    && (ii as usize) < size
                    && (jj as usize) < size
                    && law(ii as usize, jj as usize) > 2.0 * night_law
            })
        })
    };
    let night =
        luma(drawn[(h + 0.5 * rho_px * b) as usize * size + (h - 0.5 * rho_px * a) as usize].moon);
    let stray = (0..size * size)
        .filter(|&k| {
            let (i, j) = (k % size, k / size);
            luma(drawn[k].moon) > 3.0 * night && !lit_near(i, j)
        })
        .count();
    println!("ρ {rho_px} px at 155°: {stray} px lit away from the law's crescent");
    assert_eq!(stray, 0, "{stray} px of light beside the crescent");
}

/// Exposed for the Moon itself — its lit side at middle grey — nothing of
/// the crescent clips, and the night side is below the lit side by the
/// earthshine the law derives: the night side's radiance over the lit
/// limb's brightest.
#[test]
fn exposed_for_itself_the_crescent_does_not_clip_and_the_night_side_is_earthshine() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let (sky, _) = dusk();
    let pixel = long_lens();
    let rho_px = rho(&sky) / pixel;
    let view = View::about(sky.to_moon, pixel, (2.0 * rho_px) as usize + 24);
    let drawn = draw(&mut gpu, &sky, &view);
    // The lit side's mean, pre-exposed, at middle grey.
    let i = sky.uniform.illuminance;
    let shown = |s: &Seen| luma([0, 1, 2].map(|c| s.moon[c] * s.through[c] * i[c]));
    let peak = drawn.iter().map(shown).fold(0.0, f64::max);
    let lit: Vec<f64> = drawn
        .iter()
        .map(shown)
        .filter(|&l| l > 0.01 * peak)
        .collect();
    let mean = lit.iter().sum::<f64>() / lit.len() as f64;
    let g = sky.uniform.grade;
    let gain = 0.18 / (mean * f64::from(0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2]));
    let clipped = drawn
        .iter()
        .filter(|s| display(&sky, s.sky, gain).iter().any(|&v| v >= 254.5))
        .count();
    assert_eq!(clipped, 0, "{clipped} px of the Moon clip exposed for it");
    // The night side, half a radius from the centre away from the sun,
    // against the lit limb's brightest, before the air.
    let (a, b) = sunward(&sky, &view);
    let h = view.size as f64 / 2.0;
    let at = |x: f64, y: f64| {
        let (i, j) = ((x + h) as usize, (h - y) as usize);
        drawn[j * view.size + i]
    };
    let night = luma(at(-0.5 * rho_px * a, -0.5 * rho_px * b).moon);
    let brightest = drawn.iter().map(|s| luma(s.moon)).fold(0.0, f64::max);
    // The law's own: earthshine over the brightest of the lit limb.
    let law_peak = (0..2000)
        .map(|k| sky.disc.law(0.8 + 1e-4 * f64::from(k), 0.0))
        .fold(0.0, f64::max);
    let want = sky.disc.law(-0.5, 0.0) / law_peak;
    let got = night / brightest;
    println!("night over lit: {got:.3e}, the law's {want:.3e}");
    assert!(
        (got / want - 1.0).abs() < 0.1,
        "the night side is {got} of the lit limb, the law's {want}"
    );
    save(
        &sky,
        &view,
        &drawn,
        2,
        gain,
        "dusk-long-lens-exposed-for-the-moon",
    );
    // The night side against the sky beside the Moon, both through the
    // air: whether the earthshine shows at the dusk's own exposure.
    let dark = at(-0.5 * rho_px * a, -0.5 * rho_px * b);
    let beside = at(-(rho_px + 6.0) * a, -(rho_px + 6.0) * b);
    let earthshine = luma([0, 1, 2].map(|c| dark.moon[c] * dark.through[c] * i[c]));
    println!(
        "earthshine over the sky beside the Moon: {:.3}",
        earthshine / luma(behind(&sky, &beside))
    );
}

/// The pictures Laurent looks at, besides the tests' own: the dusk through
/// the long lens with Venus in the frame, and the Moon close, a 2° field on
/// 2160 rows. Run with `--ignored`.
#[test]
#[ignore = "pictures only: a few hundred thousand lines of sight"]
fn pictures_of_the_dusk_moon() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let (sky, _) = dusk();
    // 1.8° square through the long lens: the Moon and Venus over it.
    let pixel = long_lens();
    let size = (1.8f64.to_radians() / pixel) as usize / 2 * 2;
    let view = View::about(sky.to_moon, pixel, size);
    let drawn = draw(&mut gpu, &sky, &view);
    let venus = tuile_atmosphere::planets::lights_at(DUSK)[1].0;
    let (vx, vy) = view.offset(DVec3::new(
        f64::from(venus[0]),
        f64::from(venus[1]),
        f64::from(venus[2]),
    ));
    println!("Venus at {:.1}, {:.1} px from the Moon", vx / 2.0, vy / 2.0);
    save(&sky, &view, &drawn, 2, 1.0, "dusk-long-lens-venus");
    // Close: a 2° field on 2160 rows, one sample a pixel.
    let pixel = 2.0 * 1f64.to_radians().tan() / 2160.0;
    let size = (2.4 * rho(&sky) / pixel) as usize;
    let view = View::about(sky.to_moon, pixel, size);
    let drawn = draw(&mut gpu, &sky, &view);
    save(&sky, &view, &drawn, 1, 1.0, "dusk-close");
}

/// The solar illuminance outside the air the model's unit stands for, in
/// lux: about 128 klx (the figure the illumination tests take; published
/// values run 127 to 134 klx). A radiance of the model times it is a
/// luminance in cd/m².
const SUN_LUX: f64 = 128_000.0;

/// The eye's point-spread function, in sr⁻¹, at `theta` radians from a
/// source: the CIE's general disability glare equation (CIE 146:2002,
/// after Vos and van den Berg), the veiling luminance over the illuminance
/// at the eye, for an observer of `age` years and ocular pigmentation `p`
/// (0 very dark eyes, 0.5 brown, 1 light blue-green) — both the host's.
/// Its range is 0.1° to 100°: nearer, it is held at 0.1°.
fn cie_glare(theta: f64, age: f64, p: f64) -> f64 {
    let t = theta.to_degrees().clamp(0.1, 100.0);
    10.0 / t.powi(3) + (5.0 / (t * t) + 0.1 * p / t) * (1.0 + (age / 62.5).powi(4)) + 0.0025 * p
}

/// The eye's glare over `drawn` from the Moon's light in it, in the
/// model's units, on every `step`-th pixel and filled between: the light
/// of each block of `block` pixels of the disc spread by [`cie_glare`].
fn moon_glare(
    view: &View,
    drawn: &[Seen],
    block: usize,
    step: usize,
    age: f64,
    p: f64,
) -> Vec<[f64; 3]> {
    let n = view.size;
    let omega = view.pixel * view.pixel;
    let mut sources: Vec<(DVec3, [f64; 3])> = Vec::new();
    for bj in (0..n).step_by(block) {
        for bi in (0..n).step_by(block) {
            let mut light = [0.0f64; 3];
            let mut at = DVec3::ZERO;
            let mut w = 0.0;
            for j in bj..(bj + block).min(n) {
                for i in bi..(bi + block).min(n) {
                    let s = drawn[j * n + i];
                    let l = [0, 1, 2].map(|c| f64::from(s.moon[c] * s.through[c]) * omega);
                    let y = 0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2];
                    if y > 0.0 {
                        (0..3).for_each(|c| light[c] += l[c]);
                        at += view.line(i, j) * y;
                        w += y;
                    }
                }
            }
            if w > 0.0 {
                sources.push((at.normalize(), light));
            }
        }
    }
    let coarse = n.div_ceil(step) + 1;
    let mut grid = vec![[0.0f64; 3]; coarse * coarse];
    for cj in 0..coarse {
        for ci in 0..coarse {
            let d = view.line((ci * step).min(n - 1), (cj * step).min(n - 1));
            let mut g = [0.0f64; 3];
            for (s, l) in &sources {
                let f = cie_glare(d.dot(*s).clamp(-1.0, 1.0).acos(), age, p);
                (0..3).for_each(|c| g[c] += l[c] * f);
            }
            grid[cj * coarse + ci] = g;
        }
    }
    (0..n * n)
        .map(|k| {
            let (x, y) = ((k % n) as f64 / step as f64, (k / n) as f64 / step as f64);
            let (i0, j0) = (x.floor() as usize, y.floor() as usize);
            let (fx, fy) = (x - i0 as f64, y - j0 as f64);
            let g = |i: usize, j: usize| grid[j.min(coarse - 1) * coarse + i.min(coarse - 1)];
            [0, 1, 2].map(|c| {
                (1.0 - fy) * ((1.0 - fx) * g(i0, j0)[c] + fx * g(i0 + 1, j0)[c])
                    + fy * ((1.0 - fx) * g(i0, j0 + 1)[c] + fx * g(i0 + 1, j0 + 1)[c])
            })
        })
        .collect()
}

/// `drawn` with `glare` (the model's units) added, pre-exposed.
fn with_glare(sky: &Sky, drawn: &[Seen], glare: &[[f64; 3]]) -> Vec<Seen> {
    let i = sky.uniform.illuminance;
    drawn
        .iter()
        .zip(glare)
        .map(|(s, g)| {
            let mut s = *s;
            (0..3).for_each(|c| s.sky[c] += (g[c] * f64::from(i[c])) as f32);
            s
        })
        .collect()
}

/// The dusk's three radiances in cd/m² — the sky in front of the Moon,
/// the night side's earthshine and the brightest of the crescent, as the
/// engine computes them — and the exposure and the display's shoulder as
/// numbers, at this harness's meter (not the film's: see
/// `tuile-film-native`'s `dusk_moon_frames`), and the pictures again with
/// the eye's glare (CIE 146:2002, a 25-year-old's brown eyes) and with the
/// sky at middle grey. A report: it prints and draws. Run with
/// `--ignored --nocapture`.
#[test]
#[ignore = "a report: prints the dusk's luminances and draws its pictures"]
fn the_dusk_in_candela_and_its_pictures_with_the_eye_s_glare() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let (sky, seen) = dusk();
    let u = &sky.uniform;
    let up = enu_frame(pyla()).z_axis;
    let sun = DVec3::new(
        f64::from(u.sun[0]),
        f64::from(u.sun[1]),
        f64::from(u.sun[2]),
    );
    println!(
        "sun {:.2}°, Moon {:.2}° up; lit {:.4}, phase angle {:.1}°",
        sun.dot(up).asin().to_degrees(),
        sky.to_moon.dot(up).asin().to_degrees(),
        seen.illuminated_fraction,
        f64::from(u.moon_shade[3]).to_degrees()
    );
    let i = u.illuminance;
    let g = u.grade;
    let model = |c: [f32; 3]| luma(c) * SUN_LUX;
    let pixel = long_lens();
    let rho_px = rho(&sky) / pixel;
    let view = View::about(sky.to_moon, pixel, (2.0 * rho_px) as usize + 24);
    let drawn = draw(&mut gpu, &sky, &view);
    let (a, b) = sunward(&sky, &view);
    let h = view.size as f64 / 2.0;
    let at = |x: f64, y: f64| drawn[(h - y) as usize * view.size + (x + h) as usize];
    let night = at(-0.5 * rho_px * a, -0.5 * rho_px * b);
    let in_front = behind(&sky, &night);
    let in_front = [0, 1, 2].map(|c| in_front[c] / i[c]);
    let earthshine = [0, 1, 2].map(|c| night.moon[c] * night.through[c]);
    let crescent = drawn
        .iter()
        .map(|s| [0, 1, 2].map(|c| s.moon[c] * s.through[c]))
        .fold([0f32; 3], |m, c| if luma(c) > luma(m) { c } else { m });
    let through = luma(night.through);
    println!(
        "cd/m²: sky in front {:.4}, earthshine {:.4} (before the air {:.4}), crescent {:.1} (before the air {:.1}); air's transmittance {:.3}",
        model(in_front),
        model(earthshine),
        model(earthshine) / through,
        model(crescent),
        model(crescent) / through,
        through
    );
    // The exposure: display-linear luminance per cd/m², and the scene's
    // luminance where the display reaches white.
    let gl = |c: [f32; 3]| {
        0.2126 * f64::from(c[0] * g[0])
            + 0.7152 * f64::from(c[1] * g[1])
            + 0.0722 * f64::from(c[2] * g[2])
    };
    let per_cd = gl([i[0], i[1], i[2]]) / SUN_LUX;
    let sky_px = behind(&sky, &night);
    // Where the display's luminance reaches 99 % of its top: the roll-off
    // keeps the hue, so a coloured sky never reaches white itself.
    let top = display(&sky, sky_px.map(|v| v * 1e6), 1.0);
    let shown = |m: f64| {
        let d = display(&sky, sky_px.map(|v| v * m as f32), 1.0);
        let lin = |v: f64| {
            let x = v / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        let y = |c: [f64; 3]| 0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2]);
        y(d) / y(top)
    };
    let white = (0..4000)
        .map(|k| 1.0 + 0.01 * f64::from(k))
        .find(|&m| shown(m) >= 0.99)
        .unwrap_or(f64::NAN);
    println!(
        "exposure: display-linear {:.4} per cd/m²; the sky in front at {:.3} linear; knee {:.2}; 99 % of the display's top at {:.2}× the sky, {:.3} cd/m²",
        per_cd,
        gl(sky_px),
        g[3],
        white,
        white * model(in_front)
    );
    for m in [1.0f32, 1.62, 2.0, 10.0, 1000.0] {
        let d = display(&sky, sky_px.map(|v| v * m), 1.0);
        println!(
            "  {m}× the sky shows as sRGB {:.0} {:.0} {:.0}",
            d[0], d[1], d[2]
        );
    }
    let (age, p) = (25.0, 0.5);
    let glare = moon_glare(&view, &drawn, 2, 1, age, p);
    let beside = at(-(rho_px + 6.0) * a, -(rho_px + 6.0) * b);
    let k_beside =
        ((h + (rho_px + 6.0) * b) as usize) * view.size + (h - (rho_px + 6.0) * a) as usize;
    println!(
        "glare just outside the night limb {:.4} cd/m² over the sky's {:.4}",
        luma(glare[k_beside].map(|v| v as f32)) * SUN_LUX,
        model([0, 1, 2].map(|c| behind(&sky, &beside)[c] / i[c]))
    );
    let glared = with_glare(&sky, &drawn, &glare);
    save(&sky, &view, &glared, 2, 1.0, "dusk-long-lens-eye-glare");
    let middle = 0.18 / gl(sky_px);
    println!("sky at middle grey: {:.2} EV", middle.log2());
    save(
        &sky,
        &view,
        &drawn,
        2,
        middle,
        "dusk-long-lens-sky-at-middle-grey",
    );
    save(
        &sky,
        &view,
        &glared,
        2,
        middle,
        "dusk-long-lens-sky-at-middle-grey-eye-glare",
    );
    // Close: a 2° field on 2160 rows.
    let pixel = 2.0 * 1f64.to_radians().tan() / 2160.0;
    let size = (2.4 * rho(&sky) / pixel) as usize;
    let view = View::about(sky.to_moon, pixel, size);
    let drawn = draw(&mut gpu, &sky, &view);
    let glare = moon_glare(&view, &drawn, 8, 6, age, p);
    let glared = with_glare(&sky, &drawn, &glare);
    save(&sky, &view, &glared, 1, 1.0, "dusk-close-eye-glare");
    save(
        &sky,
        &view,
        &glared,
        1,
        middle,
        "dusk-close-sky-at-middle-grey-eye-glare",
    );
    // The time-lapse's own: 60° on 720 rows, one sample a pixel.
    let pixel = wide(1);
    let view = View::about(sky.to_moon, pixel, 40);
    let drawn = draw(&mut gpu, &sky, &view);
    let glare = moon_glare(&view, &drawn, 1, 1, age, p);
    let glared = with_glare(&sky, &drawn, &glare);
    save(&sky, &view, &glared, 1, 1.0, "dusk-wide-ss1-eye-glare");
    save(
        &sky,
        &view,
        &glared,
        1,
        middle,
        "dusk-wide-ss1-sky-at-middle-grey-eye-glare",
    );
}

/// What the surface's law (`MoonSurface::law_at`, the CPU twin of
/// `moon_ground`) says the disc sends along the line of sight to the point
/// of the Moon whose unit is `q` in its own frame, before the air, in the
/// model's units; with that line, Akimov's law there and the albedo's
/// ratio. `None` where the point is turned from the eye.
struct Expected {
    line: DVec3,
    radiance: f64,
    akimov: f64,
    ratio: f64,
    /// The sine of the point's angle from the smooth sphere's terminator.
    from_terminator: f64,
}

fn expected(sky: &Sky, q: DVec3, pixel: f64) -> Option<Expected> {
    let u = &sky.uniform;
    let body = sky.frame.expect("a Moon with its surface");
    let to_moon = sky.to_moon;
    let n = body.transpose() * q;
    if n.dot(-to_moon) < 0.3 {
        return None;
    }
    let sunward = DVec3::new(
        f64::from(u.moon_disc[0]),
        f64::from(u.moon_disc[1]),
        f64::from(u.moon_disc[2]),
    );
    let rho = rho(sky) * f64::from(u.discs[1]);
    let line = (to_moon + (n - to_moon * n.dot(to_moon)) * rho).normalize();
    let (lit, ratio) = moon_surface().law_at(
        n,
        f64::from(u.moon_shade[3]),
        sunward,
        -to_moon,
        body,
        MoonSurface::embedded_near_side_mean(),
    );
    let alpha = f64::from(u.moon_shade[3]);
    let to_sun = -to_moon * alpha.cos() + sunward * alpha.sin();
    let law = lit / f64::from(u.moon_shade[0]) + f64::from(u.moon_shade[1]) * ratio;
    // The green channel, the one the probe reads: the Moon's light in its
    // own colour.
    let radiance = f64::from(u.moon[3]) * f64::from(u.moon_colour[1]) * law
        / f64::from(u.moon_shade[2])
        / (1.0 + pixel * pixel / (12.0 * rho * rho));
    Some(Expected {
        line,
        radiance,
        akimov: lit / ratio,
        ratio,
        from_terminator: n.dot(to_sun),
    })
}

/// The Moon's surface laid on its disc — the maria dark, the highlands and
/// the rays bright, by the table's albedo; every point at its own facing,
/// tilted by the relief — in sunlight at a quarter and at full, and on the
/// night side of a crescent under the earthshine: the shader draws what
/// the table and the law say, point by point, within 3 %, and the maria
/// show as the albedo has them, by day and by earthshine. Each line of
/// sight is drawn for a pixel a two-thousandth of the disc's radius, so
/// that the shader reads the table's finest level, as the CPU does.
///
/// Points within 5° of the smooth terminator are left out, and sunlit
/// points where the law is under a quarter of its brightest: there it
/// falls to nought so steeply, and the relief lights or darkens ground
/// either side of the terminator, that a texel's filtering is all the
/// difference. The
/// terminator is held by two other tests: `the_relief_makes_the_terminator_ragged`
/// counts the pixels the relief lights past it against the CPU twin's
/// count, and `the_surface_moves_the_light_about_and_keeps_it` sums the
/// light of a quarter and a crescent at 90° and 160°, terminator and all.
#[test]
fn the_disc_is_the_surface_tables_in_sunlight_and_in_earthshine() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    for alpha_deg in [90.0f64, 150.0, 4.0] {
        let sky = phase_of(alpha_deg.to_radians(), true);
        let pixel = rho(&sky) / 2000.0;
        let mut points = Vec::new();
        for lat in (-60..=60).step_by(5) {
            for lon in (-85..=85).step_by(5) {
                let (lat, lon) = (f64::from(lat).to_radians(), f64::from(lon).to_radians());
                let q = DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin());
                // Not within 5° of the smooth terminator, where the relief
                // lights or darkens ground either side of it.
                let clear = |e: &Expected| e.from_terminator.abs() > 5f64.to_radians().sin();
                if let Some(e) = expected(&sky, q, pixel).filter(clear) {
                    points.push(e);
                }
            }
        }
        // Sunlit, only where the law is a quarter of its brightest at the
        // phase or more: below, at the crescent's inner edge and on slopes
        // turned from the sun, it falls to nought as sin(k u)/sin u (k =
        // π/(π − α), six at 150°), so steeply that the half floats the GPU
        // holds the heights in — a normal a few ten-thousandths of a
        // radian off — move it by percents.
        let peak = points.iter().map(|e| e.akimov).fold(0.0, f64::max);
        points.retain(|e| e.akimov == 0.0 || e.akimov >= 0.25 * peak);
        let lines: Vec<[f32; 4]> = points
            .iter()
            .map(|e| {
                let d = e.line.as_vec3();
                [d.x, d.y, d.z, pixel as f32]
            })
            .collect();
        let drawn = probe(&mut gpu, &sky, &lines);
        let (mut worst, mut lit, mut night) = (0.0f64, Vec::new(), Vec::new());
        for (e, s) in points.iter().zip(&drawn) {
            let got = f64::from(s.moon[1]);
            worst = worst.max((got / e.radiance - 1.0).abs());
            if e.akimov == 0.0 {
                night.push((got, e.ratio));
            } else if e.akimov > 0.5 {
                lit.push((got / e.akimov, e.ratio));
            }
        }
        // The darkest and brightest ground the shader drew, against the
        // albedo's: a point's radiance over its law, by day; its radiance
        // by earthshine.
        let span = |v: &[(f64, f64)]| {
            let lo = v
                .iter()
                .copied()
                .fold((f64::MAX, 0.0), |a, b| if b.0 < a.0 { b } else { a });
            let hi = v
                .iter()
                .copied()
                .fold((0.0, 0.0), |a, b| if b.0 > a.0 { b } else { a });
            (hi.0 / lo.0, hi.1 / lo.1)
        };
        println!(
            "{alpha_deg}°: {} points, worst {:.2} %; lit {} (drawn, albedo span {:?}); night {} ({:?})",
            points.len(),
            100.0 * worst,
            lit.len(),
            (lit.len() > 1).then(|| span(&lit)),
            night.len(),
            (night.len() > 1).then(|| span(&night)),
        );
        assert!(
            worst < 0.03,
            "{alpha_deg}°: a point {worst} off the table's law"
        );
        for (kind, v) in [("sunlit", &lit), ("night", &night)] {
            if v.len() > 20 {
                let (drawn, albedo) = span(v);
                assert!(
                    drawn > 1.8 && (drawn / albedo - 1.0).abs() < 0.07,
                    "{alpha_deg}°, {kind}: the ground spans {drawn}, its albedo {albedo}"
                );
            }
        }
    }
}

/// The surface moves the light about the disc and adds none: a crescent,
/// a quarter and a full Moon carry the light of the Moon's law, as the
/// smooth, uniform disc does.
#[test]
fn the_surface_moves_the_light_about_and_keeps_it() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    for alpha_deg in [160.0f64, 90.0, 4.0] {
        let sky = phase_of(alpha_deg.to_radians(), true);
        let pixel = long_lens();
        let rho_px = rho(&sky) / pixel;
        let view = View::about(sky.to_moon, pixel, (2.0 * rho_px) as usize + 24);
        let m = measure(&sky, &view, &draw(&mut gpu, &sky, &view));
        println!(
            "{alpha_deg}°: the disc carries {:.4} of its light",
            m.light / moon_light(&sky)
        );
        assert!(
            (m.light / moon_light(&sky) - 1.0).abs() < 0.01,
            "{alpha_deg}°: the disc carries {} of its light",
            m.light / moon_light(&sky)
        );
    }
}

/// At a quarter the relief lights ground the smooth Moon has dark: slopes
/// towards the sun past the terminator — crater walls and basin rims —
/// catch light the sphere's law gives none there. The albedo alone cannot:
/// on the night side it scales the earthshine by under 2.5, and a pixel is
/// counted lit past the terminator at four times the smooth earthshine.
///
/// The Moon of the dusk at 90°, ρ 104 px through the long lens, every line
/// drawn for a fine pixel so that the shader reads the table's finest
/// level. The count is the CPU twin's (`MoonSurface::law_at`, the same
/// table, the same criterion, at each pixel's centre) within a quarter of
/// it and two pixels: pixels on the criterion's edge flip with the half
/// floats the GPU holds the heights in and its filter's weights. Without
/// the relief the shader lights none.
#[test]
fn the_relief_makes_the_terminator_ragged() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let alpha = 90f64.to_radians();
    let (smooth, rough) = (phase_of(alpha, false), phase_of(alpha, true));
    let pixel = long_lens();
    let rho = rho(&rough) * f64::from(rough.uniform.discs[1]);
    let rho_px = rho / pixel;
    let view = View::about(smooth.to_moon, pixel, (2.0 * rho_px) as usize + 24);
    let fine = rho / 2000.0;
    let flat = draw_for(&mut gpu, &smooth, &view, fine);
    let relief = draw_for(&mut gpu, &rough, &view, fine);
    let (a, b) = sunward(&smooth, &view);
    let h = view.size as f64 / 2.0;
    // The smooth night side's earthshine, half a radius from the centre.
    let (nx, ny) = (h - 0.5 * rho_px * a, h + 0.5 * rho_px * b);
    let night = luma(flat[ny as usize * view.size + nx as usize].moon);
    // The CPU twin: the law at each pixel's point of the surface.
    let u = &rough.uniform;
    let body = rough.frame.expect("the surface");
    let to_moon = rough.to_moon;
    let sunward_ecef = DVec3::new(
        f64::from(u.moon_disc[0]),
        f64::from(u.moon_disc[1]),
        f64::from(u.moon_disc[2]),
    );
    let (mean, earth) = (f64::from(u.moon_shade[0]), f64::from(u.moon_shade[1]));
    let near = MoonSurface::embedded_near_side_mean();
    let (mut drawn, mut twin) = (0usize, 0usize);
    for (k, (f, r)) in flat.iter().zip(&relief).enumerate() {
        let (i, j) = (k % view.size, k / view.size);
        let (x, y) = (i as f64 + 0.5 - h, h - j as f64 - 0.5);
        // On the night side, two pixels or more past the terminator, inside
        // the disc.
        let past = -(x * a + y * b);
        if x.hypot(y) >= rho_px - 2.0 || past <= 2.0 {
            continue;
        }
        if luma(f.moon) <= 1.01 * night && luma(r.moon) > 4.0 * night {
            drawn += 1;
        }
        let line = view.line(i, j);
        let p = (line - to_moon * line.dot(to_moon)) / rho;
        let n = p - to_moon * (1.0 - p.length_squared()).max(0.0).sqrt();
        let (lit, ratio) = moon_surface().law_at(
            n,
            f64::from(u.moon_shade[3]),
            sunward_ecef,
            -to_moon,
            body,
            near,
        );
        if lit / mean + earth * ratio > 4.0 * earth {
            twin += 1;
        }
    }
    println!("{drawn} px lit past the smooth terminator, the CPU twin {twin}; ρ {rho_px:.1} px");
    assert!(
        twin >= 5,
        "the table's relief lights {twin} px past the terminator"
    );
    let tolerance = (twin as f64 / 4.0).max(2.0);
    assert!(
        (drawn as f64 - twin as f64).abs() <= tolerance,
        "{drawn} px lit past the terminator, the CPU twin {twin}"
    );
}
