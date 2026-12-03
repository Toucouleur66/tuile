// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The towns' light as the shader draws it (`town_light`, under every
//! renderer's `city_light`) is its CPU twin's (`tuile_atmosphere::towns`):
//! the level, the passage across the night floor's stops, at the look's
//! defaults and at a level of its own.

#![cfg(feature = "wgpu")]

use tuile_atmosphere::gpu::{layout, AtmosphereGpu, AtmosphereUniform, SkyViewPass};
use tuile_atmosphere::towns::{
    town_light, town_on_ground, TownLook, TownPassage, TOWN_REFERENCE_REFLECTANCE,
};

const PROBE: &str = r"
@group(1) @binding(0) var<storage, read> probes: array<vec4f>;
@group(1) @binding(1) var<storage, read_write> results: array<vec4f>;

@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id: vec3u) {
    let p = probes[id.x];
    results[id.x] = vec4f(town_light(p.x, p.yzw), 0.0);
}

@compute @workgroup_size(1)
fn probe_ground(@builtin(global_invocation_id) id: vec3u) {
    let p = probes[id.x];
    results[id.x] = vec4f(town_on_ground(p.xyz, vec3f(p.w)), 0.0);
}
";

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    atmosphere: AtmosphereGpu,
    pipeline: wgpu::ComputePipeline,
    ground_pipeline: wgpu::ComputePipeline,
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
    let atmosphere = AtmosphereGpu::new(&device, &bgl, SkyViewPass::Compute);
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
        label: Some("towns probe"),
        entries: &[storage(0, true), storage(1, false)],
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("towns probe"),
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
        label: Some("towns probe"),
        bind_group_layouts: &[Some(&bgl), Some(&probe_layout)],
        immediate_size: 0,
    });
    let entry = |name| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("towns probe"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some(name),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let pipeline = entry("probe");
    let ground_pipeline = entry("probe_ground");
    Some(Gpu {
        device,
        queue,
        atmosphere,
        pipeline,
        ground_pipeline,
        probe_layout,
    })
}

/// `town_light` on the GPU for each `(lit, own light)`, under `uniform`.
fn probe(gpu: &Gpu, uniform: &AtmosphereUniform, at: &[[f32; 4]]) -> Vec<[f32; 3]> {
    run(gpu, &gpu.pipeline, uniform, at)
}

/// `pipeline`'s entry point on the GPU for each probe, under `uniform`.
fn run(
    gpu: &Gpu,
    pipeline: &wgpu::ComputePipeline,
    uniform: &AtmosphereUniform,
    at: &[[f32; 4]],
) -> Vec<[f32; 3]> {
    use wgpu::util::DeviceExt;
    let device = &gpu.device;
    gpu.queue
        .write_buffer(&gpu.atmosphere.uniform, 0, bytemuck::bytes_of(uniform));
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(at),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (at.len() * 16) as u64;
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
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &gpu.atmosphere.bind, &[]);
        pass.set_bind_group(1, &bind, &[]);
        pass.dispatch_workgroups(at.len() as u32, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
    gpu.queue.submit([encoder.finish()]);
    read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = read.slice(..).get_mapped_range().expect("mapped").to_vec();
    let f: &[f32] = bytemuck::cast_slice(&data);
    (0..at.len())
        .map(|i| [f[4 * i], f[4 * i + 1], f[4 * i + 2]])
        .collect()
}

/// A frame exposed for the day: its least light 21 stops over the night
/// floor, as the model has it.
const DAY_LEAST: [f32; 3] = [0.29, 0.31, 0.33];
/// The night floor, pre-exposed as in that frame; a frame exposed for the
/// night has its least light there too.
const FLOOR: [f32; 3] = [3.1e-7, 3.2e-7, 3.4e-7];
/// How far apart the shader and its twin may be, relatively.
const SAME: f32 = 1e-4;

/// The looks the shader is held to: the default, and each field moved
/// alone — so the test fails when the shader ignores one.
fn looks() -> Vec<TownLook> {
    let d = TownLook::default();
    let level = 0.3;
    vec![
        d,
        TownLook { level, ..d },
        TownLook {
            level,
            level_rounding: 0.5 * d.level_rounding,
            ..d
        },
        TownLook {
            floor_share: 1.5 * d.floor_share,
            ..d
        },
        TownLook {
            passage: TownPassage {
                centre: d.passage.centre - 2.0,
                ..d.passage
            },
            ..d
        },
        TownLook {
            passage: TownPassage {
                width: 0.5 * d.passage.width,
                ..d.passage
            },
            ..d
        },
        TownLook {
            passage: TownPassage {
                width: 0.0,
                ..d.passage
            },
            ..d
        },
        TownLook {
            colour_kelvin: 0.5 * d.colour_kelvin,
            ..d
        },
        TownLook {
            lights_exponent: 1.0,
            ..d
        },
    ]
}

#[test]
fn the_shader_draws_the_towns_as_their_cpu_twin_does() {
    let Some(gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    // Every look is checked before the test fails, so a run names each
    // one the shader draws otherwise.
    let mut differing = Vec::new();
    for least in [DAY_LEAST, FLOOR] {
        for look in looks() {
            let mut uniform = AtmosphereUniform::zeroed_off();
            uniform.least = [least[0], least[1], least[2], 0.0];
            uniform.added = [FLOOR[0], FLOOR[1], FLOOR[2], 0.0];
            uniform.towns = look.uniform();
            // Lit from faintly to full, under ground from the floor to the
            // sun's, a stop at a time across the passage (a half stop off
            // the whole, so no probe sits on a step's edge).
            let mut at = Vec::new();
            for lit in [0.05f32, 0.3, 1.0] {
                for stops in 0..=22 {
                    let own = FLOOR[1] * (stops as f32 + 0.5).exp2();
                    at.push([lit, own, own, own]);
                }
            }
            let seen = probe(&gpu, &uniform, &at);
            let first = at.iter().zip(seen).find_map(|(p, got)| {
                let want = town_light(p[0], [p[1], p[2], p[3]], least, FLOOR, &look);
                (0..3)
                    .any(|c| (got[c] - want[c]).abs() > SAME * want[c].abs() + 1e-9)
                    .then(|| format!("lit {}, own {}: {got:?} against {want:?}", p[0], p[1]))
            });
            if let Some(why) = first {
                differing.push(format!("{look:?} under {least:?}: {why}"));
            }
        }
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
}

/// The illuminance and the ground's scale of the probes' frame: any two,
/// as long as the shader converts the imagery's colour with them.
const ILLUMINANCE: f32 = 7.5;
const GROUND: f32 = 0.42;

/// The imagery's colour, in the renderer's units, of ground of reflectance
/// `r` (`seen.wgsl`: r · illuminance / (π · ground)).
fn texel(r: f32) -> f32 {
    r * ILLUMINANCE / (std::f32::consts::PI * GROUND)
}

/// Each `(town's light, reflectance)` drawn on the GPU.
fn on_ground(gpu: &Gpu, at: &[([f32; 3], f32)]) -> Vec<[f32; 3]> {
    let mut uniform = AtmosphereUniform::zeroed_off();
    uniform.illuminance = [ILLUMINANCE; 4];
    uniform.ground = [GROUND; 4];
    let probes: Vec<[f32; 4]> = at
        .iter()
        .map(|(t, r)| [t[0], t[1], t[2], texel(*r)])
        .collect();
    run(gpu, &gpu.ground_pipeline, &uniform, &probes)
}

/// The towns light the ground, they are not laid over it: under the same
/// town's light, ground of a twentieth's reflectance shows an eighth of
/// what ground of four tenths' does, and ground of the reference
/// reflectance shows exactly the town's light — the CPU twin's law, drawn
/// by the shader the ground is drawn with. A colour laid over the ground
/// (the law before) shows the same light on every reflectance.
#[test]
fn the_towns_light_the_ground_by_its_own_reflectance() {
    let Some(gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let town = [0.6f32, 0.46, 0.3];
    let reflectances = [0.025f32, 0.05, TOWN_REFERENCE_REFLECTANCE, 0.2, 0.4];
    let at: Vec<_> = reflectances.iter().map(|&r| (town, r)).collect();
    let seen = on_ground(&gpu, &at);
    for (&r, got) in reflectances.iter().zip(&seen) {
        let want = town_on_ground(town, [r; 3]);
        for c in 0..3 {
            assert!(
                (got[c] - want[c]).abs() <= SAME * want[c].abs() + 1e-9,
                "reflectance {r}: {got:?} against {want:?}"
            );
        }
    }
    let at_reference = town_on_ground(town, [TOWN_REFERENCE_REFLECTANCE; 3]);
    assert_eq!(
        at_reference, town,
        "the reference reflectance shows the town's light itself"
    );
    let (dark, bright) = (seen[1][1], seen[4][1]);
    assert!(
        (bright / dark - 8.0).abs() < 1e-3,
        "four tenths against a twentieth: {bright} over {dark}"
    );
}

/// A ground point's light from the towns is its own: the same point under
/// the same town's light draws the same value, before exposure, alone or
/// among the brightest and darkest ground a frame can hold.
#[test]
fn a_ground_point_keeps_its_towns_light_whatever_else_the_frame_holds() {
    let Some(gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let town = [0.6f32, 0.46, 0.3];
    let point = (town, 0.12f32);
    let alone = on_ground(&gpu, &[point])[0];
    let crowd = [
        ([40.0f32, 40.0, 40.0], 0.9f32),
        point,
        ([0.0; 3], 0.0),
        ([1e-6; 3], 0.025),
    ];
    let among = on_ground(&gpu, &crowd)[1];
    assert_eq!(alone, among);
    assert_eq!(
        alone.map(f32::to_bits),
        on_ground(&gpu, &[point])[0].map(f32::to_bits)
    );
}
