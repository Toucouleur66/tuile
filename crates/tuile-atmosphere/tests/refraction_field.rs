// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The refraction field on a real GPU: `refraction_lift` and `lifted_mu` in
//! `hillaire.wgsl`, read back from a compute probe, against
//! [`RefractionField`] in f64 — the shaders light every point by what the
//! CPU's field says. Skipped when the machine has no adapter.

#![cfg(feature = "wgpu")]

use glam::DMat3;
use tuile_atmosphere::gpu::{layout, AtmosphereGpu, AtmosphereUniform, SkyViewPass};
use tuile_atmosphere::hillaire::Moment;
use tuile_atmosphere::refraction::{dip, RefractionField};
use tuile_atmosphere::{AtmosphereParams, LutAtmosphere, SkyLook};
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};

const PROBE: &str = r"
@group(1) @binding(0) var<storage, read> probes: array<vec4f>;
@group(1) @binding(1) var<storage, read_write> results: array<vec4f>;

@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id: vec3u) {
    let p = probes[id.x];
    if (p.z == 3.0) {
        // The sky seen from `p.x` metres up, `p.w` radians over the
        // horizon towards a sun truly `p.y` radians up.
        let sun = vec3f(cos(p.y), 0.0, sin(p.y));
        let dir = vec3f(cos(p.w), 0.0, sin(p.w));
        results[id.x] = vec4f(sky_radiance(p.x, dir, sun, SUN_ANGULAR_RADIUS), 0.0);
    } else if (p.z == 0.0) {
        results[id.x] = vec4f(refraction_lift(p.x, p.y), lifted_mu(p.x, sin(p.y)), 0.0, 0.0);
    } else {
        // The lights over level ground `p.x` metres up under the frame's
        // eye: the sun's beam and the zenith cosine it comes down at, or
        // level ground's sky light.
        let up = atmosphere.up.xyz;
        let l = ground_lights(p.x, up);
        if (p.z == 1.0) {
            results[id.x] = vec4f(l.sun, dot(up, l.to_sun));
        } else {
            results[id.x] = vec4f(l.level, 0.0);
        }
    }
}
";

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    atmosphere: AtmosphereGpu,
    pipeline: wgpu::ComputePipeline,
    probe_layout: wgpu::BindGroupLayout,
}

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
        label: Some("probe"),
        entries: &[storage(0, true), storage(1, false)],
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("refraction field probe"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{}{}\n{PROBE}",
                tuile_atmosphere::hillaire::wgsl_bindings(0),
                tuile_atmosphere::hillaire::WGSL,
            )
            .into(),
        ),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("refraction field probe"),
        bind_group_layouts: &[Some(&bgl), Some(&probe_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("refraction field probe"),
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

/// A frame's uniform: the default medium, a sun 20° up, from sea level at
/// 45° north.
fn uniform() -> AtmosphereUniform {
    uniform_under(20.0)
}

/// [`uniform`] under a sun truly `elevation` degrees up, due north.
fn uniform_under(elevation: f64) -> AtmosphereUniform {
    let air = LutAtmosphere::today();
    let look = SkyLook::default();
    let at = Geodetic {
        lon: 0.0,
        lat: 45f64.to_radians(),
        height: 0.0,
    };
    let enu = enu_frame(at);
    let e = elevation.to_radians();
    let light = air.light(
        &air,
        at,
        Moment {
            to_sun_ecef: enu.y_axis * e.cos() + enu.z_axis * e.sin(),
            moon: None,
            compensation_ev: 0.0,
        },
        &[],
        look.calibration,
    );
    let eye = geodetic_to_ecef(at);
    AtmosphereUniform::new(
        air.params(),
        &light,
        eye,
        look.exposure_scale(&light),
        DMat3::IDENTITY,
        &look,
    )
    .seen_from(&light, eye)
}

/// For each `(height, true elevation)`: the shader's lift and seen zenith
/// cosine.
fn probe(gpu: &mut Gpu, points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let probes: Vec<[f32; 4]> = points
        .iter()
        .map(|&(h, e)| [h as f32, e as f32, 0.0, 0.0])
        .collect();
    run(gpu, &uniform(), &probes)
        .into_iter()
        .map(|r| (f64::from(r[0]), f64::from(r[1])))
        .collect()
}

/// The probe over `probes` under `uniform`: one vec4 each.
fn run(gpu: &mut Gpu, uniform: &AtmosphereUniform, probes: &[[f32; 4]]) -> Vec<[f32; 4]> {
    use wgpu::util::DeviceExt;
    let device = &gpu.device;
    gpu.queue
        .write_buffer(&gpu.atmosphere.uniform, 0, bytemuck::bytes_of(uniform));
    let points = probes;
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(probes),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (points.len() * 16) as u64;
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
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&gpu.pipeline);
        pass.set_bind_group(0, &gpu.atmosphere.bind, &[]);
        pass.set_bind_group(1, &bind, &[]);
        pass.dispatch_workgroups(points.len() as u32, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
    gpu.queue.submit([encoder.finish()]);
    read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = read.slice(..).get_mapped_range().expect("mapped").to_vec();
    let f: &[f32] = bytemuck::cast_slice(&data);
    (0..points.len())
        .map(|i| [f[4 * i], f[4 * i + 1], f[4 * i + 2], f[4 * i + 3]])
        .collect()
}

/// The shader's field is the CPU's: from the ground to 60 km, from under
/// each height's horizon to the zenith, the lift within 2·10⁻⁶ rad (a
/// hundredth of an arcminute, what f32 leaves of the elevations and the
/// dips) and the seen zenith cosine as close.
#[test]
fn the_shaders_field_is_the_cpus() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let field = RefractionField::of(&AtmosphereParams::default());
    let mut points = Vec::new();
    for h in [
        0.0, 2.0, 37.0, 410.0, 1_500.0, 3_000.0, 8_200.0, 21_000.0, 60_000.0,
    ] {
        let under = -dip(h) - 1.5f64.to_radians();
        for k in 0..60 {
            let e = under + (90f64.to_radians() - under) * (f64::from(k) / 59.0).powi(2);
            points.push((h, e));
        }
    }
    let read = probe(&mut gpu, &points);
    for (&(h, e), &(lift, mu)) in points.iter().zip(&read) {
        // The elevation the shader was handed: narrowed to f32.
        let e32 = f64::from(e as f32);
        let want = field.lift(h, e32);
        assert!(
            (lift - want).abs() < 2e-6,
            "{h} m, {:.3}°: the shader lifts {lift:.7}, the field {want:.7}",
            e.to_degrees()
        );
        let want_mu = field.lifted_mu(h, e32.sin());
        assert!(
            (mu - want_mu).abs() < 2e-6,
            "{h} m, {:.3}°: seen at {mu:.7}, the field's {want_mu:.7}",
            e.to_degrees()
        );
    }
    // And it lifts: a body on a sea-level point's horizon by some half a
    // degree, which the frame's own refraction says too.
    let i = points
        .iter()
        .position(|&(h, e)| h == 0.0 && e > 0.0)
        .expect("a point over the horizon at sea level");
    assert!(read[i].0 > 0.004, "{}", read[i].0);
}

/// The ground is lit by the sun where the air shows it from there
/// (`ground_lights`): over level ground at sea level, a sun truly 0.3°
/// under the horizon — under it by more than its radius, so that it sends
/// nothing along its true direction — is lifted over it and sends its beam,
/// coming down at the zenith cosine the field gives; and a sun truly 0.5°
/// up sends what the tables give at its lifted elevation, the CPU's
/// (`LutAtmosphere::sunlight` at `RefractionField::lifted_mu`), within the
/// tables' f32 reading. The sky's light on that ground stays the one at
/// the sun's true elevation (`level_irradiance`): it is the air's.
#[test]
fn the_ground_is_lit_by_the_sun_the_air_lifts() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let air = LutAtmosphere::today();
    let field = RefractionField::of(&AtmosphereParams::default());
    for elevation in [-0.3f64, 0.5] {
        let u = uniform_under(elevation);
        let both = run(&mut gpu, &u, &[[0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 2.0, 0.0]]);
        let (read, level) = (both[0], both[1]);
        let mu = elevation.to_radians().sin();
        let lifted = field.lifted_mu(0.0, mu);
        let r = tuile_atmosphere::hillaire::LUT_RADIUS;
        let along_true = air.sunlight(r, mu);
        let beam = air.sunlight(r, lifted);
        println!("{elevation}°: the shader's beam {read:?}, the CPU's {beam:?}, along the true sun {along_true:?}");
        assert!(
            (f64::from(read[3]) - lifted).abs() < 2e-6,
            "{elevation}°: the beam comes down at {}, the field lifts it to {lifted}",
            read[3]
        );
        for c in 0..3 {
            let want = beam[c] * f64::from(u.ground[c]);
            let got = f64::from(read[c]);
            assert!(
                (got / want - 1.0).abs() < 0.02,
                "{elevation}° channel {c}: the shader's beam {got}, the CPU's {want}"
            );
        }
        let sky = air.level_irradiance(0.0, mu);
        let lifted_sky = air.level_irradiance(0.0, lifted);
        for c in 0..3 {
            let want = sky[c] * f64::from(u.ground[c]) + f64::from(u.added[c]);
            let lifted_want = lifted_sky[c] * f64::from(u.ground[c]) + f64::from(u.added[c]);
            let got = f64::from(level[c]);
            assert!(
                (got / want - 1.0).abs() < 0.02 && (lifted_want / want - 1.0).abs() > 0.05,
                "{elevation}° channel {c}: the shader's sky {got}, the CPU's at the true sun \
                 {want}, at the lifted one {lifted_want}"
            );
        }
        if elevation < 0.0 {
            assert!(
                along_true.iter().all(|&v| v == 0.0),
                "the true sun is set: {along_true:?}"
            );
        }
    }
}

/// The air's own light is lit as the CPU lights it, sample by sample where
/// the air lifts the sun (`source`, `LutAtmosphere::march_under`): the sky
/// near the horizon towards a sun at the horizon, truly 0.5° under it and
/// 0.2° over, from sea level and from 3 km, the GPU's within 2 % of the
/// CPU's — where lifting on one side alone parts them by more than a tenth
/// (`hillaire::tests::the_air_is_lit_by_the_sun_its_refraction_lifts`).
#[test]
fn the_air_is_lit_as_the_cpu_lights_it() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let air = LutAtmosphere::today();
    let u = uniform();
    let mut probes = Vec::new();
    for height in [0.0f64, 3_000.0] {
        for sun in [-0.5f64, 0.2] {
            for view in [0.0f64, 1.0, 3.0] {
                probes.push([
                    height as f32,
                    sun.to_radians() as f32,
                    3.0,
                    view.to_radians() as f32,
                ]);
            }
        }
    }
    let read = run(&mut gpu, &u, &probes);
    for (p, g) in probes.iter().zip(read) {
        let (h, s, v) = (f64::from(p[0]), f64::from(p[1]), f64::from(p[3]));
        let want = air.sky_radiance(
            h,
            glam::DVec3::new(v.cos(), 0.0, v.sin()),
            glam::DVec3::new(s.cos(), 0.0, s.sin()),
        );
        for c in 0..3 {
            let got = f64::from(g[c]);
            assert!(
                (got / want[c] - 1.0).abs() < 0.02,
                "{h} m, sun {:.1}°, view {:.1}°, channel {c}: GPU {got:.4e}, CPU {:.4e}",
                s.to_degrees(),
                v.to_degrees(),
                want[c]
            );
        }
    }
}
