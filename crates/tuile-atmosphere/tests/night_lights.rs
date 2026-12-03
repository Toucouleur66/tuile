// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The night lights as the shader reads them (`night_lit`, under every
//! renderer's `city_light`): the whole Earth's coarse picture, and inside
//! the fine window the window's, blended into the coarse picture at its
//! edge with no step — a window that crosses the antimeridian too — and
//! the coarse picture alone, as it always was, when there is no window.
//!
//! The texture is laid out as the render lays it out: the coarse picture
//! (5 120 by 2 560) at the top left, the window under it, the rest of its
//! rows dark — so that a sample that reached past either part would show.

#![cfg(feature = "wgpu")]

use tuile_atmosphere::gpu::{layout, AtmosphereGpu, AtmosphereUniform, SkyViewPass};

const PROBE: &str = r"
@group(1) @binding(0) var<storage, read> probes: array<vec4f>;
@group(1) @binding(1) var<storage, read_write> results: array<vec4f>;

@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id: vec3u) {
    let p = probes[id.x];
    results[id.x] = vec4f(night_lit(p.x, p.y), 0.0, 0.0, 0.0);
}
";

/// The coarse picture's luminance, and the window's.
const COARSE: u8 = 100;
const FINE: u8 = 250;
/// The coarse picture, in texels.
const COARSE_SIZE: (u32, u32) = (5120, 2560);
/// A level-7 tile, in radians: 180° / 128.
const TILE_7: f64 = std::f64::consts::PI / 128.0;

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
        label: Some("night probe"),
        entries: &[storage(0, true), storage(1, false)],
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("night probe"),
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
        label: Some("night probe"),
        bind_group_layouts: &[Some(&bgl), Some(&probe_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("night probe"),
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

/// A window of level-7 tiles from column `x0`, row `y0`, `across` by
/// `down`: its bounds, in radians, as the uniform takes them.
fn window(x0: u32, y0: u32, across: u32, down: u32) -> [f64; 4] {
    [
        -std::f64::consts::PI + f64::from(x0) * TILE_7,
        std::f64::consts::FRAC_PI_2 - f64::from(y0) * TILE_7,
        f64::from(across) * TILE_7,
        f64::from(down) * TILE_7,
    ]
}

/// Sets the night lights: the coarse picture, lit at [`COARSE`], and when
/// `bounds` is given a window of `size` texels under it, lit at [`FINE`].
fn set(gpu: &mut Gpu, fine: Option<([f64; 4], (u32, u32))>) -> AtmosphereUniform {
    let (cw, ch) = COARSE_SIZE;
    let (fw, fh) = fine.map_or((0, 0), |(_, size)| size);
    let (width, height) = (cw.max(fw), ch + fh);
    let mut luma = vec![0u8; (width * height) as usize];
    for row in 0..height {
        for col in 0..width {
            let v = if row < ch && col < cw {
                COARSE
            } else if row >= ch && col < fw {
                FINE
            } else {
                0
            };
            luma[(row * width + col) as usize] = v;
        }
    }
    gpu.atmosphere
        .set_night_lights(&gpu.device, &gpu.queue, width, height, &luma);
    let mut uniform = AtmosphereUniform::zeroed_off();
    let share = |part: u32, whole: u32| (f64::from(part) / f64::from(whole)) as f32;
    uniform.night_atlas = [
        share(cw, width),
        share(ch, height),
        share(fw, width),
        share(fh, height),
    ];
    uniform.night_window = fine.map_or([0.0; 4], |(b, _)| b.map(|v| v as f32));
    uniform
}

/// `night_lit` at each `(lon, lat)`, radians: 0 to 1.
fn probe(gpu: &mut Gpu, uniform: &AtmosphereUniform, at: &[(f64, f64)]) -> Vec<f32> {
    use wgpu::util::DeviceExt;
    let device = &gpu.device;
    gpu.queue
        .write_buffer(&gpu.atmosphere.uniform, 0, bytemuck::bytes_of(uniform));
    let probes: Vec<[f32; 4]> = at
        .iter()
        .map(|&(lon, lat)| [lon as f32, lat as f32, 0.0, 0.0])
        .collect();
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&probes),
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
        pass.set_pipeline(&gpu.pipeline);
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
    (0..at.len()).map(|i| f[4 * i]).collect()
}

fn level(v: u8) -> f32 {
    f32::from(v) / 255.0
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 2e-3
}

#[test]
fn without_a_window_the_coarse_picture_is_read_as_it_always_was() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    let uniform = set(&mut gpu, None);
    let at = [
        (0.0, 0.0),
        (3.1, 1.5),
        (-3.1, -1.55),
        (3.1, 1.55),
        (0.04, 0.83),
    ];
    for (v, p) in probe(&mut gpu, &uniform, &at).iter().zip(at) {
        assert!(near(*v, level(COARSE)), "{p:?}: {v}");
    }
}

#[test]
fn the_window_is_read_inside_and_blends_into_the_coarse_picture_with_no_step() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    // Four by three level-7 tiles, 1 280 by 960 texels.
    let bounds = window(129, 30, 4, 3);
    let [west, north, span_lon, span_lat] = bounds;
    let uniform = set(&mut gpu, Some((bounds, (1280, 960))));
    let middle = north - span_lat / 2.0;
    let centre = (west + span_lon / 2.0, middle);
    let outside = [
        (west - 0.01, middle),
        (west + span_lon + 0.01, middle),
        (centre.0, north + 0.01),
        (centre.0, north - span_lat - 0.01),
        (-2.0, -0.5),
    ];
    let seen = probe(&mut gpu, &uniform, &[centre]);
    assert!(
        near(seen[0], level(FINE)),
        "the window's middle: {}",
        seen[0]
    );
    for (v, p) in probe(&mut gpu, &uniform, &outside).iter().zip(outside) {
        assert!(near(*v, level(COARSE)), "outside, {p:?}: {v}");
    }
    // Across the west edge, then the north edge, in steps of a hundredth
    // of a coarse texel: from the coarse picture to the window's, never
    // back, never a step larger than the blend allows — about 1.5 times
    // the difference over a hundred steps.
    let coarse_texel = std::f64::consts::PI / f64::from(COARSE_SIZE.1);
    let step = coarse_texel / 100.0;
    let bound = 1.5 * (level(FINE) - level(COARSE)) / 100.0 * 1.5;
    for line in [
        (0..400)
            .map(|i| (west - 50.0 * step + f64::from(i) * step, middle))
            .collect::<Vec<_>>(),
        (0..400)
            .map(|i| (centre.0, north + 50.0 * step - f64::from(i) * step))
            .collect(),
    ] {
        let v = probe(&mut gpu, &uniform, &line);
        assert!(near(v[0], level(COARSE)), "{}", v[0]);
        assert!(near(v[399], level(FINE)), "{}", v[399]);
        for pair in v.windows(2) {
            assert!(pair[1] >= pair[0] - 1e-4, "{v:?}");
            assert!(
                pair[1] - pair[0] <= bound,
                "a step of {}",
                pair[1] - pair[0]
            );
        }
    }
}

#[test]
fn a_window_across_the_antimeridian_is_read_on_both_sides_of_it() {
    let Some(mut gpu) = gpu() else {
        eprintln!("skipping GPU test: no usable adapter with compute");
        return;
    };
    // The last two columns of level 7 and the first two: 178.6° E to
    // 178.6° W.
    let bounds = window(254, 60, 4, 2);
    let uniform = set(&mut gpu, Some((bounds, (1280, 640))));
    let middle = bounds[1] - bounds[3] / 2.0;
    let deg = |d: f64| d.to_radians();
    let at = [
        (deg(179.5), middle),
        (deg(-179.5), middle),
        (deg(177.0), middle),
        (deg(-177.0), middle),
    ];
    let v = probe(&mut gpu, &uniform, &at);
    assert!(near(v[0], level(FINE)) && near(v[1], level(FINE)), "{v:?}");
    assert!(
        near(v[2], level(COARSE)) && near(v[3], level(COARSE)),
        "{v:?}"
    );
}
