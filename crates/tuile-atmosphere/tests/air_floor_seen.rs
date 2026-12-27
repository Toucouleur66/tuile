// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How low the air reaches, on a real GPU: `air_ground` in
//! `hillaire.wgsl`, read back from a compute probe, against
//! [`tuile_atmosphere::air_floor`] in f64. Skipped when the machine has no
//! adapter (unless `TUILE_REQUIRE_GPU` is set).

#![cfg(feature = "wgpu")]

use glam::DVec3;
use tuile_atmosphere::air_floor::{air_height, AIR_FLOOR_M, AIR_FLOOR_SOFTNESS_M};
use tuile_core::geo::{ecef_to_geodetic, geodetic_to_ecef, Geodetic};

const PROBE: &str = r"
@group(0) @binding(0) var<storage, read> probes: array<vec4f>;
@group(0) @binding(1) var<storage, read_write> results: array<vec4f>;

@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id: vec3u) {
    // Two vec4s a probe: the ground from the eye; the Earth's centre from
    // the eye.
    let ground = probes[2u * id.x].xyz;
    let earth = probes[2u * id.x + 1u].xyz;
    results[id.x] = vec4f(air_ground(ground, earth), 0.0);
}
";

fn run(probes: &[[f32; 4]]) -> Option<Vec<[f32; 4]>> {
    use wgpu::util::DeviceExt;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).ok()?;
    if device.limits().max_compute_workgroups_per_dimension == 0 {
        return None;
    }
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("air floor probe"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{}{}\n{PROBE}",
                tuile_atmosphere::hillaire::wgsl_bindings(1),
                tuile_atmosphere::hillaire::WGSL,
            )
            .into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("air floor probe"),
        layout: None,
        module: &module,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let n = probes.len() / 2;
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(probes),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (n * 16) as u64;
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
        layout: &pipeline.get_bind_group_layout(0),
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
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(n as u32, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
    queue.submit([encoder.finish()]);
    read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = read.slice(..).get_mapped_range().expect("mapped").to_vec();
    let f: &[f32] = bytemuck::cast_slice(&data);
    Some(
        (0..n)
            .map(|i| [f[4 * i], f[4 * i + 1], f[4 * i + 2], f[4 * i + 3]])
            .collect(),
    )
}

/// **The shader's air reads no sea floor, and dry ground where it is.**
/// From an eye 2 500 km over 42°S 165°E, ground from 11 km under the sea
/// to 9 km over it, from under the eye to 30° away: the height over the
/// ellipsoid of the point the shader returns is the CPU's `air_height`
/// within 2 m — the f32 rounding of a point at the Earth's radius from an
/// eye 8 900 km from its centre, half a metre an axis, and Bowring's step
/// in f32, under a metre (lavapipe and Metal both read under 1.2 m). From
/// 100 m under the sea up the point is the one given, bit for bit: dry
/// ground and the sea's surface are read where they are.
///
/// Before the floor, a sea floor 4 500 m deep was read 4 500 m deep:
/// 4 000 m off this bound.
#[test]
fn the_shaders_air_reads_no_sea_floor() {
    let at = |lon: f64, lat: f64, height: f64| {
        geodetic_to_ecef(Geodetic {
            lon: lon.to_radians(),
            lat: lat.to_radians(),
            height,
        })
    };
    let eye = at(165.0, -42.0, 2.5e6);
    let mut cases: Vec<(DVec3, f64)> = Vec::new();
    for (dlon, dlat) in [
        (0.0, 0.0),
        (8.0, 5.0),
        (-15.0, 20.0),
        (25.0, 18.0),
        (0.0, 30.0),
    ] {
        for height in [
            -11_000.0,
            -4500.0,
            -1200.0,
            -600.0,
            AIR_FLOOR_M,
            -460.0,
            -431.0,
            -300.0,
            -100.0,
            0.0,
            200.0,
            9000.0,
        ] {
            cases.push((at(165.0 + dlon, -42.0 + dlat, height), height));
        }
    }
    let earth = -eye;
    let probes: Vec<[f32; 4]> = cases
        .iter()
        .flat_map(|(ground, _)| {
            let g = (*ground - eye).as_vec3();
            [
                [g.x, g.y, g.z, 0.0],
                [earth.x as f32, earth.y as f32, earth.z as f32, 0.0],
            ]
        })
        .collect();
    let Some(out) = run(&probes) else {
        assert!(
            std::env::var("TUILE_REQUIRE_GPU").is_err(),
            "TUILE_REQUIRE_GPU is set and there is no usable adapter"
        );
        eprintln!("SKIP: no adapter");
        return;
    };
    let mut worst = 0.0f64;
    for ((ground, height), (probe, got)) in cases.iter().zip(probes.chunks(2).zip(&out)) {
        let read = ecef_to_geodetic(eye + DVec3::new(got[0].into(), got[1].into(), got[2].into()));
        let want = air_height(*height);
        let off = (read.height - want).abs();
        worst = worst.max(off);
        assert!(
            off <= 2.0,
            "ground {height} m at {ground:?}: read at {} m, the law {want} m",
            read.height
        );
        if *height >= -100.0 {
            assert_eq!(
                [got[0], got[1], got[2]],
                [probe[0][0], probe[0][1], probe[0][2]],
                "ground {height} m is moved"
            );
        }
        if *height <= -600.0 {
            assert!(
                read.height <= AIR_FLOOR_M + AIR_FLOOR_SOFTNESS_M + 2.0,
                "a sea floor {height} m deep read at {} m",
                read.height
            );
        }
    }
    println!("largest departure from the law: {worst:.3} m");
}
