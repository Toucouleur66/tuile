// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The veil over the ground on a real GPU: `veil_over_ground` in
//! `hillaire.wgsl`, read back from a compute probe, against
//! [`tuile_atmosphere::veil::VeilLaw`] in f64. Skipped when the machine has
//! no adapter.

#![cfg(feature = "wgpu")]

use tuile_atmosphere::veil::{VeilLaw, BOUND_REFLECTANCE};

const PROBE: &str = r"
@group(0) @binding(0) var<storage, read> probes: array<vec4f>;
@group(0) @binding(1) var<storage, read_write> results: array<vec4f>;

@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id: vec3u) {
    // Two vec4s a probe: the veil and what the air lets through; the
    // ground's radiance, the bound and the release.
    let a = probes[2u * id.x];
    let b = probes[2u * id.x + 1u];
    results[id.x] = vec4f(veil_over_ground(a.xyz, a.w, b.x, b.y, b.z), 0.0);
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
        label: Some("veil probe"),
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
        label: Some("veil probe"),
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

/// The shader's veil is the CPU's: over veils from a thousandth to fifty
/// times the ground's light, what the air lets through from nothing to
/// all, bounds of none, 1, 6 and 50, releases of 0.1, 1 and 10 — within
/// 10⁻⁵ of the veil, relative (f32, and the GPU's `pow`).
#[test]
fn the_shaders_veil_is_the_cpus() {
    let ground = 0.01_f64;
    // The light whose tenth's radiance is `ground`.
    let light = ground * std::f64::consts::PI / BOUND_REFLECTANCE;
    let mut cases = Vec::new();
    for share in [1e-3, 0.3, 1.0, 6.0, 50.0] {
        for t in [0.0, 0.01, 0.1, 0.5, 0.9, 1.0] {
            for bound in [0.0, 1.0, 6.0, 50.0] {
                for release in [0.1, 1.0, 10.0] {
                    let veil = [share * ground * 1.2, share * ground, share * ground * 0.7];
                    cases.push((veil, t, bound, release));
                }
            }
        }
    }
    let probes: Vec<[f32; 4]> = cases
        .iter()
        .flat_map(|&(v, t, bound, release)| {
            [
                [v[0] as f32, v[1] as f32, v[2] as f32, t as f32],
                [ground as f32, bound as f32, release as f32, 0.0],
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
    for (&(veil, t, bound, release), got) in cases.iter().zip(&out) {
        let want = VeilLaw::of(bound, release).over_ground(veil, t, light);
        for c in 0..3 {
            let off = (f64::from(got[c]) - want[c]).abs() / want[c].abs().max(1e-30);
            assert!(
                off < 1e-5,
                "veil {veil:?} T {t} bound {bound} release {release}: shader {got:?}, cpu {want:?}"
            );
        }
    }
}
