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

use glam::DVec3;
use tuile_atmosphere::gpu::{layout, AtmosphereGpu, AtmosphereUniform, SkyViewPass};
use tuile_atmosphere::hillaire::{metering, Moment};
use tuile_atmosphere::moon_light::MoonDisc;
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
    let moon = disc_seen(n, p.w, body_of(1u));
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
    }
}

/// The real dusk.
fn dusk() -> (Sky, tuile_atmosphere::MoonSeen) {
    let seen = Moon::seen_from(DUSK, pyla()).expect("the Moon");
    let sky = sky(Moment {
        to_sun_ecef: Sun::at_unix_seconds(DUSK).direction_ecef,
        moon: Some(Moonlight::of(&seen)),
        compensation_ev: 0.0,
    });
    (sky, seen)
}

/// The dusk's Moon where it is, in another phase: the sun put `π − alpha`
/// from it, straight under it across the sky — the crescent's light then
/// on its lower limb.
fn phase(alpha: f64) -> Sky {
    let seen = Moon::seen_from(DUSK, pyla()).expect("the Moon");
    let m = seen.direction_ecef;
    let up = enu_frame(pyla()).z_axis;
    let down = -(up - m * m.dot(up)).normalize();
    let psi = PI - alpha;
    sky(Moment {
        to_sun_ecef: m * psi.cos() + down * psi.sin(),
        moon: Some(Moonlight {
            phase_angle: alpha as f32,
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
    let lines: Vec<[f32; 4]> = (0..view.size * view.size)
        .map(|k| {
            let d = view.line(k % view.size, k / view.size).as_vec3();
            [d.x, d.y, d.z, view.pixel as f32]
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

/// The dusk's three radiances in cd/m² — the sky in front of the Moon,
/// the night side's earthshine and the brightest of the crescent, as the
/// engine computes them — and the exposure and the display's shoulder as
/// numbers, at this harness's meter (not the film's: see
/// `tuile-film-native`'s `dusk_moon_frames`). A report: it prints. Run
/// with `--ignored --nocapture`.
#[test]
#[ignore = "a report: prints the dusk's luminances"]
fn the_dusk_in_candela() {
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
}
