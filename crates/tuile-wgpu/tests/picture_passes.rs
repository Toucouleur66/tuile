// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **A host's pass over the picture is drawn by the viewer, composed as the
//! contract says.** A pass written against `tuile_extension` alone, given to
//! [`PicturePasses`], is drawn into the frame's multisampled target: its
//! result laid over what is there, `scene × (1 − a) + rgb`, its uniform the
//! values its instance wrote this frame. A pass not ready for its first
//! frame is not drawn, and is said to be waiting; one that reads the
//! distance, which the viewer cannot give yet, is refused by name.
//!
//! A machine without a usable adapter skips, with a printed reason. Set
//! `TUILE_REQUIRE_GPU=1` to turn that skip into a failure.

mod support;

use std::sync::Arc;

use glam::{DMat3, DVec3};
use support::gpu;
use tuile_extension::{
    Clock, Extension, FrameContext, FrameOut, Instance, Light, Lit, Manifest, ParamDecl, Params,
    PassDecl, Readiness, Refusal, Registry, Setup, Span, UniformField, Used, Version, View,
};
use tuile_wgpu::{GpuContext, PassFrame, PicturePasses, DEPTH_FORMAT, SAMPLES};

const SIDE: u32 = 8;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A tint of red over the picture, its share of it a parameter: the light
/// it adds is half its share, premultiplied.
struct Tint {
    manifest: Manifest,
    ready: bool,
}

struct TintNow {
    share: f64,
    ready: bool,
}

impl Instance for TintNow {
    fn frame(&mut self, _: &FrameContext<'_>, out: &mut FrameOut<'_>) -> Readiness {
        out.uniform.scalar("share", self.share);
        if self.ready {
            Readiness::Ready
        } else {
            Readiness::Waiting("its tint is not read")
        }
    }
}

impl Extension for Tint {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn instance(&self, setup: &mut Setup<'_>) -> Result<Box<dyn Instance>, Refusal> {
        Ok(Box::new(TintNow {
            share: setup.params.number("share"),
            ready: self.ready,
        }))
    }
}

fn tint(distance: bool, ready: bool) -> Tint {
    let (signature, body) = if distance {
        (
            "coord: vec2u, ray: vec3f, distance: f32",
            "min(distance, 1.0)",
        )
    } else {
        ("coord: vec2u, ray: vec3f", "1.0")
    };
    Tint {
        manifest: Manifest {
            id: "example.tint".into(),
            version: Version(1, 0, 0),
            prefix: "tint".into(),
            params: vec![ParamDecl::number("share").at_least(0.0).default(&[0.5])].into(),
            geometry: false,
            pass: Some(PassDecl {
                wgsl: format!(
                    "fn tint_over({signature}) -> vec4f {{\n    let a = tint_uniform.share * {body};\n    return vec4f(0.5 * a, 0.0, 0.0, a);\n}}\n"
                )
                .into(),
                function: "tint_over".into(),
                distance,
                uniform: vec![UniformField::scalar("share")].into(),
                textures: Vec::new().into(),
            }),
            scales: false,
        },
        ready,
    }
}

fn registry(extension: Tint) -> Registry {
    let used = Used {
        extension: Arc::new(extension),
        with: Params::default(),
    };
    let span = Span {
        first: Clock::default(),
        last: None,
    };
    Registry::of(vec![used], &span).expect("registered")
}

fn view() -> View {
    View {
        eye: DVec3::new(6_378_137.0 + 1000.0, 0.0, 0.0),
        axes: DMat3::IDENTITY,
        sides: [-0.5, 0.5, -0.5, 0.5],
        viewport: [SIDE, SIDE],
    }
}

/// The picture after one frame of `passes` over a green ground, read back:
/// its middle pixel.
fn drawn(gpu: &GpuContext, passes: &mut PicturePasses) -> ([u8; 4], Vec<String>) {
    let camera = view();
    let frame = PassFrame {
        clock: Clock::default(),
        camera: &camera,
        eyes: None,
        light: Light::default(),
        lit: Lit::default(),
        quality: 1.0,
        rows: None,
    };
    let waiting = passes.frame(gpu, &frame).expect("a frame");
    let target = |label, format, samples, usage| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    use wgpu::TextureUsages as U;
    let colour = target("colour", FORMAT, SAMPLES, U::RENDER_ATTACHMENT);
    let resolved = target("resolved", FORMAT, 1, U::RENDER_ATTACHMENT | U::COPY_SRC);
    let depth = target("depth", DEPTH_FORMAT, SAMPLES, U::RENDER_ATTACHMENT);
    let (colour, resolve, depth) = (
        colour.create_view(&Default::default()),
        resolved.create_view(&Default::default()),
        depth.create_view(&Default::default()),
    );
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("frame"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &colour,
                resolve_target: Some(&resolve),
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::GREEN),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Discard,
                }),
            }),
            ..Default::default()
        });
        passes.render(&mut pass);
    }
    let row = 256u32;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read back"),
        size: u64::from(row * SIDE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        resolved.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(SIDE),
            },
        },
        resolved.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let bytes = slice.get_mapped_range().expect("map range").to_vec();
    let at = (row * (SIDE / 2) + 4 * (SIDE / 2)) as usize;
    let pixel = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
    (pixel, waiting.into_iter().map(|w| w.id).collect())
}

fn near(found: [u8; 4], wanted: [f32; 3]) -> bool {
    found[..3]
        .iter()
        .zip(wanted)
        .all(|(f, w)| (f32::from(*f) - w * 255.0).abs() <= 2.0)
}

#[test]
fn a_hosts_pass_is_composed_over_the_picture() {
    let Some(gpu) = gpu() else { return };
    let mut passes = PicturePasses::new(&gpu, FORMAT, &registry(tint(false, true)))
        .expect("a pass the viewer draws");
    let (pixel, waiting) = drawn(&gpu, &mut passes);
    assert!(waiting.is_empty(), "{waiting:?}");
    // Its share is its parameter's default, a half: green × (1 − ½), and a
    // quarter of red added.
    assert!(near(pixel, [0.25, 0.5, 0.0]), "{pixel:?}");
}

#[test]
fn a_pass_not_ready_for_its_first_frame_is_not_drawn_and_says_so() {
    let Some(gpu) = gpu() else { return };
    let mut passes = PicturePasses::new(&gpu, FORMAT, &registry(tint(false, false)))
        .expect("a pass the viewer draws");
    let (pixel, waiting) = drawn(&gpu, &mut passes);
    assert_eq!(waiting, ["example.tint"]);
    assert!(near(pixel, [0.0, 1.0, 0.0]), "{pixel:?}");
}

#[test]
fn a_pass_that_reads_the_distance_is_refused_by_name() {
    let Some(gpu) = gpu() else { return };
    let refused = PicturePasses::new(&gpu, FORMAT, &registry(tint(true, true)))
        .err()
        .expect("the viewer has no distance to give");
    assert!(refused.0.contains("example.tint"), "{refused}");
    assert!(refused.0.contains("distance"), "{refused}");
}
