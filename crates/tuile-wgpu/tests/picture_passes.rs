// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **A host's pass over the picture is drawn by the viewer, composed as the
//! contract says.** A pass written against `tuile_extension` alone, given to
//! [`PicturePasses`], is drawn into the frame's multisampled target: its
//! result laid over what is there, `scene × (1 − a) + rgb`, its uniform the
//! values its instance wrote this frame. A pass not ready for its first
//! frame is not drawn, and is said to be waiting; one that reads the
//! distance is handed it from the frame's depth, after the frame's pass.
//!
//! A machine without a usable adapter skips, with a printed reason. Set
//! `TUILE_REQUIRE_GPU=1` to turn that skip into a failure.

use crate::support;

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

/// Hides what stands between 900 and 1 100 m from the eye: black over it,
/// nothing elsewhere.
struct Band(Manifest);

struct BandNow;

impl Instance for BandNow {
    fn frame(&mut self, _: &FrameContext<'_>, _: &mut FrameOut<'_>) -> Readiness {
        Readiness::Ready
    }
}

impl Extension for Band {
    fn manifest(&self) -> &Manifest {
        &self.0
    }

    fn instance(&self, _: &mut Setup<'_>) -> Result<Box<dyn Instance>, Refusal> {
        Ok(Box::new(BandNow))
    }
}

fn band() -> Registry {
    let manifest = Manifest {
        id: "example.band".into(),
        version: Version(1, 0, 0),
        prefix: "band".into(),
        params: Vec::new().into(),
        geometry: false,
        pass: Some(PassDecl {
            wgsl: "fn band_over(coord: vec2u, ray: vec3f, distance: f32) -> vec4f {\n    if (distance > 900.0 && distance < 1100.0) { return vec4f(0.0, 0.0, 0.0, 1.0); }\n    return vec4f(0.0);\n}\n".into(),
            function: "band_over".into(),
            distance: true,
            uniform: Vec::new().into(),
            textures: Vec::new().into(),
        }),
        scales: false,
    };
    let used = Used {
        extension: Arc::new(Band(manifest)),
        with: Params::default(),
    };
    let span = Span {
        first: Clock::default(),
        last: None,
    };
    Registry::of(vec![used], &span).expect("registered")
}

/// The frame of `frame` pixels after a wall 1 000 m ahead, drawn in the
/// picture `rect` of it, under `registry`'s pass, read back as RGBA.
fn wall_in_picture(
    gpu: &GpuContext,
    registry: &Registry,
    size: (u32, u32),
    rect: [u32; 4],
) -> Vec<u8> {
    let (width, height) = size;
    let [px, py, pw, ph] = rect;
    let mut passes = PicturePasses::new(gpu, FORMAT, registry).expect("a pass the viewer draws");
    assert!(passes.reads_distance());
    passes.set_picture(gpu, (px, py), (pw, ph));
    // The eye at the origin looking down -z, a picture 1 radian high.
    let aspect = f64::from(pw) / f64::from(ph);
    let projection =
        glam::camera::rh::proj::directx::perspective(1.0, aspect as f32, 1.0, 100_000.0);
    passes.set_view(gpu, projection.to_cols_array());
    let wide = 0.5f64.tan() * aspect;
    let camera = View {
        eye: DVec3::ZERO,
        axes: DMat3::IDENTITY,
        sides: [-wide, wide, -0.5f64.tan(), 0.5f64.tan()],
        viewport: [pw, ph],
    };
    let frame = PassFrame {
        clock: Clock::default(),
        camera: &camera,
        eyes: None,
        light: Light::default(),
        lit: Lit::default(),
        quality: 1.0,
        rows: None,
    };
    assert!(passes.frame(gpu, &frame).expect("a frame").is_empty());
    // The wall, 1 000 m ahead: one triangle over the whole picture, grey,
    // writing its depth.
    let corner = |x: f32, y: f32| {
        let c = projection * glam::Vec4::new(x, y, -1000.0, 1.0);
        format!("vec4f({:?}, {:?}, {:?}, {:?})", c.x, c.y, c.z, c.w)
    };
    let source = format!(
        "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {{
    var at = array<vec4f, 3>({}, {}, {});
    return at[i];
}}
@fragment fn fs() -> @location(0) vec4f {{ return vec4f(0.5, 0.5, 0.5, 1.0); }}
",
        corner(-2000.0, -2000.0),
        corner(6000.0, -2000.0),
        corner(-2000.0, 6000.0)
    );
    let module = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("wall"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
    let wall = gpu
        .device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("wall"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: SAMPLES,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
    let targets = tuile_wgpu::FrameTargets::new(gpu, FORMAT, size).with_distance(gpu, true);
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("picture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut readback = tuile_wgpu::Readback::default();
    tuile_wgpu::draw_to_texture(
        tuile_wgpu::FrameOnTexture {
            gpu,
            texture: &texture,
            targets: &targets,
            clear: wgpu::Color::GREEN,
            capture: Some(&mut readback),
        },
        |pass| {
            // The wall in the picture only, as the viewer draws the scene.
            pass.set_viewport(px as f32, py as f32, pw as f32, ph as f32, 0.0, 1.0);
            pass.set_scissor_rect(px, py, pw, ph);
            pass.set_pipeline(&wall);
            pass.draw(0..3, 0..1);
            passes.render(pass);
        },
        tuile_wgpu::NOTHING_OVER,
        Some(
            |encoder: &mut wgpu::CommandEncoder, after: &tuile_wgpu::FramePass<'_>| {
                assert!(after.depth.is_some(), "the targets keep the depth");
                passes.render_after(gpu, encoder, after);
            },
        ),
    );
    readback.take(gpu, size).expect("read back")
}

/// **A pass that reads the distance is handed the metres from the eye to
/// what the frame drew**, read from the frame's depth after its pass: a
/// grey wall 1 000 m ahead of the eye, under a pass that hides what stands
/// 900 to 1 100 m away, is hidden where it is that far — ahead — and not
/// at the picture's corners, which see it 1 260 m away.
#[test]
fn a_pass_that_reads_the_distance_reads_the_frames_depth() {
    let Some(gpu) = gpu() else { return };
    let side = 32u32;
    let rgba = wall_in_picture(&gpu, &band(), (side, side), [0, 0, side, side]);
    let px = |x: u32, y: u32| {
        let at = ((y * side + x) * 4) as usize;
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    };
    let middle = px(side / 2, side / 2);
    assert!(
        near(middle, [0.0, 0.0, 0.0]),
        "the wall 1 000 m ahead: {middle:?}"
    );
    for (x, y) in [(0, 0), (side - 1, 0), (0, side - 1), (side - 1, side - 1)] {
        let corner = px(x, y);
        assert!(
            near(corner, [0.5, 0.5, 0.5]),
            "the wall 1 260 m away at ({x}, {y}): {corner:?}"
        );
    }
}

/// Hides what stands between 900 and 1 100 m from the eye in black, and
/// marks what is beyond the scene (nothing drawn) in red.
fn band_and_far() -> Registry {
    let manifest = Manifest {
        id: "example.band".into(),
        version: Version(1, 0, 0),
        prefix: "band".into(),
        params: Vec::new().into(),
        geometry: false,
        pass: Some(PassDecl {
            wgsl: "fn band_over(coord: vec2u, ray: vec3f, distance: f32) -> vec4f {\n    if (distance >= TUILE_FAR) { return vec4f(1.0, 0.0, 0.0, 1.0); }\n    if (distance > 900.0 && distance < 1100.0) { return vec4f(0.0, 0.0, 0.0, 1.0); }\n    return vec4f(0.0);\n}\n".into(),
            function: "band_over".into(),
            distance: true,
            uniform: Vec::new().into(),
            textures: Vec::new().into(),
        }),
        scales: false,
    };
    let used = Used {
        extension: Arc::new(Band(manifest)),
        with: Params::default(),
    };
    let span = Span {
        first: Clock::default(),
        last: None,
    };
    Registry::of(vec![used], &span).expect("registered")
}

/// **A pass that reads the distance is drawn in the picture and nowhere
/// else, and reads the depth under each of the picture's pixels.** A
/// 32 x 16 picture with bars of 8 above and below, a wall 1 000 m ahead
/// in it: the bars, where the depth is as cleared, keep the clear colour
/// instead of being painted as "nothing in sight"; the picture's middle is
/// 1 000 m away and hidden, and its top edge, 1 139 m away, is not.
#[test]
fn a_pass_that_reads_the_distance_stays_in_a_letterboxed_picture() {
    let Some(gpu) = gpu() else { return };
    let frame = (32u32, 32u32);
    let rgba = wall_in_picture(&gpu, &band_and_far(), frame, [0, 8, 32, 16]);
    let px = |x: u32, y: u32| {
        let at = ((y * frame.0 + x) * 4) as usize;
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    };
    for (x, y) in [(16, 2), (0, 7), (31, 24), (16, 29)] {
        let bar = px(x, y);
        assert!(near(bar, [0.0, 1.0, 0.0]), "the bar at ({x}, {y}): {bar:?}");
    }
    let middle = px(16, 16);
    assert!(
        near(middle, [0.0, 0.0, 0.0]),
        "the wall 1 000 m ahead: {middle:?}"
    );
    for (x, y) in [(16, 8), (16, 23), (0, 8), (31, 23)] {
        let edge = px(x, y);
        assert!(
            near(edge, [0.5, 0.5, 0.5]),
            "the wall beyond 1 100 m at ({x}, {y}): {edge:?}"
        );
    }
}
