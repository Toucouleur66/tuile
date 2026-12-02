// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **A drape that replaces another fades in over it, on the same surface,
//! as a function of the host's time — and the ground is never bare.**
//!
//! The imagery crossfade (`docs/explorations/imagery-crossfade.md`), read
//! back from the GPU. One quad wears a red drape; the budget's next draw set
//! puts a green one on top of it, the red one under. Every frame of the swap
//! is read back and held to the law:
//!
//! | claim | what breaking it looks like |
//! |---|---|
//! | the first frame of the fade is the old picture, byte for byte | a jump at the start: the flicker this replaces |
//! | every frame is a mix of the two drapes, never base colour nor black | a hole in the swap |
//! | the mix follows `tuile_core::fade::weight` of the host's time | a step, a threshold, or a clock of its own |
//! | the fade only goes forward, and ends on the new picture | a return to an older picture |
//! | the budget letting the old drape go changes nothing on screen | a jump at the end |
//! | the same frames at the same times are the same bytes | a film that is not reproducible |
//! | a time that does not move holds the picture | a fade that runs on a clock of its own |
//! | a stack whose bottom the pump no longer holds still covers the tile | a hole when the drape under goes early |
//!
//! A machine without a usable adapter skips, with a printed reason. Set
//! `TUILE_REQUIRE_GPU=1` to turn that skip into a failure.

mod support;

use glam::{DVec3, Mat4, Vec3};

use support::{drape, exact, gpu_with, mesh, painted, select, wearing, whole_drape, Scripted};
use tuile_core::budget::{FrameDeadline, LayerId, Micros, ResourceId, Underlay, UvTransform};
use tuile_core::content::{DecodedMesh, DecodedTileContent, MaterialDesc};
use tuile_core::protocol::ServerMessage;
use tuile_core::source::TileId;
use tuile_wgpu::{
    ContentPump, GpuContext, ImageryCompression, TileRenderer, ViewUniform, DEPTH_FORMAT, SAMPLES,
    TEXTURE_FORMAT,
};

const SIZE: u32 = 64;
const RED: [u8; 3] = [220, 20, 20];
const GREEN: [u8; 3] = [20, 200, 40];
const FADE: Micros = Micros(250_000);

fn tile() -> TileId {
    TileId::from_terrain(3, 2, 1)
}

fn old() -> ResourceId {
    ResourceId::drape(tile(), LayerId(0), 3)
}

fn new() -> ResourceId {
    ResourceId::drape(tile(), LayerId(0), 4)
}

/// A unit quad facing the camera, white and bare: a fragment no drape
/// reaches is white, never red or green.
fn quad() -> DecodedTileContent {
    DecodedTileContent {
        shed: Vec::new(),
        apart: None,
        withheld_drape: None,
        copyright: None,
        water: None,
        meshes: vec![DecodedMesh {
            positions: vec![
                [-1.0, -1.0, 0.0],
                [1.0, -1.0, 0.0],
                [1.0, 1.0, 0.0],
                [-1.0, 1.0, 0.0],
            ],
            normals: Some(vec![[0.0, 0.0, 1.0]; 4]),
            uvs: Some(vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]),
            indices: vec![0, 1, 2, 0, 2, 3],
            material: MaterialDesc {
                base_color_factor: [1.0, 1.0, 1.0, 1.0],
                base_color_texture: None,
                unlit: false,
            },
        }],
        textures: Vec::new(),
        imagery: Vec::new(),
        local_origin_ecef: DVec3::ZERO,
        transform_local: Mat4::IDENTITY,
    }
}

/// The draw set: the quad wearing `top`, with `under` beneath it, fading
/// over `FADE`.
fn wears(top: ResourceId, under: &[ResourceId], generation: u64) -> ServerMessage {
    let level = |r: ResourceId| match r {
        ResourceId::Drape { level, .. } | ResourceId::Sea { level, .. } => level,
        ResourceId::Mesh(_) => 0,
    };
    let item = wearing(exact(tile()), top, level(top), UvTransform::IDENTITY);
    let under: Vec<Underlay> = under
        .iter()
        .map(|r| Underlay {
            mesh: ResourceId::Mesh(tile()),
            layer: LayerId(0),
            resource: *r,
            level: level(*r),
            uv: UvTransform::IDENTITY,
            sea: false,
        })
        .collect();
    let mut msg = select(vec![item], generation);
    if let ServerMessage::Select { draw, .. } = &mut msg {
        draw.under = under;
        draw.fade = FADE;
    }
    msg
}

/// A pump holding the quad and both drapes, drawing the red one.
fn scene(gpu: &GpuContext) -> (ContentPump, Scripted) {
    // One flat colour over the whole tile, at an imagery coord of its own:
    // the shared-imagery pool is keyed by coord, and two drapes sharing one
    // would be the same texture.
    let flat = |level: u32, c: [u8; 3]| {
        let mut d = whole_drape(
            tile(),
            level,
            painted(gpu, 4, 4, move |_, _| [c[0], c[1], c[2], 255]),
        );
        d.tiles[0].coord.level = level;
        d
    };
    let mut stream = Scripted::new([
        mesh(tile(), 1, quad()),
        drape(tile(), 1, flat(3, RED)),
        drape(tile(), 1, flat(4, GREEN)),
        wears(old(), &[], 1),
    ]);
    let mut pump = ContentPump::new(DVec3::ZERO);
    pump.set_time(Micros(1_000_000));
    pump.pump(&mut stream, gpu, FrameDeadline::UNBOUNDED);
    (pump, stream)
}

/// The frame at `now`, after whatever `next` the server sent: RGBA8.
fn frame(
    gpu: &GpuContext,
    renderer: &TileRenderer,
    pump: &mut ContentPump,
    stream: &mut Scripted,
    now: Micros,
    next: Option<ServerMessage>,
) -> Vec<u8> {
    stream.inbox.extend(next);
    pump.set_time(now);
    pump.pump(stream, gpu, FrameDeadline::UNBOUNDED);
    pump.rebase(&gpu.queue, DVec3::ZERO);
    let (drawn, _) = pump.resolve(gpu);
    draw(gpu, renderer, &drawn.exact)
}

fn draw(gpu: &GpuContext, renderer: &TileRenderer, tiles: &[&tuile_wgpu::PreparedTile]) -> Vec<u8> {
    let make = |label, format, usage, samples| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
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
    let msaa = make(
        "crossfade msaa",
        TEXTURE_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        SAMPLES,
    );
    let msaa_view = msaa.create_view(&wgpu::TextureViewDescriptor::default());
    let target = make(
        "crossfade target",
        TEXTURE_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        1,
    );
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth = make(
        "crossfade depth",
        DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        SAMPLES,
    );
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let view_m =
        glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 0.0, 2.0), Vec3::ZERO, Vec3::Y);
    let proj = glam::camera::rh::proj::directx::perspective(60f32.to_radians(), 1.0, 0.1, 10.0);
    renderer.set_view(
        &gpu.queue,
        &ViewUniform {
            view_proj: (proj * view_m).to_cols_array(),
            // Ambient only: the drapes as sampled.
            params: [1.0, 0.0, 0.0, 0.0],
            ..Default::default()
        },
    );
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("crossfade"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &msaa_view,
                depth_slice: None,
                resolve_target: Some(&view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Discard,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        renderer.render(&mut pass, tiles.iter().copied(), false);
    }
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("crossfade readback"),
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: Some(SIZE),
            },
        },
        wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let pixels = slice.get_mapped_range().expect("map range").to_vec();
    readback.unmap();
    pixels
}

/// The pixels well inside the quad, which fills the middle of the frame.
fn inside(pixels: &[u8]) -> impl Iterator<Item = [u8; 3]> + '_ {
    let (lo, hi) = (SIZE / 2 - SIZE / 8, SIZE / 2 + SIZE / 8);
    (lo..hi).flat_map(move |row| {
        (lo..hi).map(move |col| {
            let i = ((row * SIZE + col) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        })
    })
}

fn linear(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// How far `p` is from red towards green, in light (the mix is made in
/// linear light: the drapes are sRGB textures drawn to an sRGB target),
/// and how far it lies off the line between them — a pixel that is not a
/// mix of the two at all (bare white, black) lies far off it.
fn mix_of(p: [u8; 3]) -> (f64, f64) {
    let (r, g) = (RED.map(linear), GREEN.map(linear));
    let q = p.map(linear);
    let w = (q[1] - r[1]) / (g[1] - r[1]);
    let off = (0..3)
        .map(|c| (q[c] - (r[c] + w * (g[c] - r[c]))).abs())
        .fold(0.0, f64::max);
    (w, off)
}

/// The frames of one swap, from its first frame `t0`: the old drape alone
/// before it, then every 1/60 s through the fade and past it, the budget
/// letting the old drape go at `release`.
fn the_swap(gpu: &GpuContext, release: Micros) -> Vec<(Micros, Vec<u8>)> {
    let renderer = TileRenderer::new(gpu, TEXTURE_FORMAT);
    let (mut pump, mut stream) = scene(gpu);
    let t0 = Micros(2_000_000);
    let mut frames = vec![(
        Micros(1_990_000),
        frame(
            gpu,
            &renderer,
            &mut pump,
            &mut stream,
            Micros(1_990_000),
            None,
        ),
    )];
    let mut next = Some(wears(new(), &[old()], 2));
    let mut released = false;
    for k in 0..=30u64 {
        let now = Micros(t0.0 + k * 16_667);
        if !released && now.0 >= t0.0 + release.0 {
            next = Some(wears(new(), &[], 3));
            released = true;
        }
        let pixels = frame(gpu, &renderer, &mut pump, &mut stream, now, next.take());
        frames.push((now, pixels));
    }
    frames
}

#[test]
fn the_new_drape_fades_in_over_the_old_one_and_the_ground_is_never_bare() {
    let Some(gpu) = gpu_with(ImageryCompression::Off) else {
        return;
    };
    let frames = the_swap(&gpu, Micros(350_000));
    let (_, before) = &frames[0];
    let t0 = frames[1].0;
    // The first frame of the fade is the old picture, byte for byte.
    assert_eq!(&frames[1].1, before, "a jump at the fade's start");
    let mut last = 0.0f64;
    for (now, pixels) in &frames[1..] {
        let want = f64::from(tuile_core::fade::weight_at(*now, t0, FADE));
        for p in inside(pixels) {
            let (w, off) = mix_of(p);
            assert!(
                off < 0.02,
                "at {now:?}, {p:?} is no mix of the two drapes: bare ground in the swap"
            );
            assert!(
                (w - want).abs() < 0.03,
                "at {now:?}, {p:?} is {w:.3} of the way, the law says {want:.3}"
            );
            assert!(w >= last - 0.005, "at {now:?}, back to an older picture");
        }
        last = inside(pixels).map(|p| mix_of(p).0).fold(f64::MAX, f64::min);
    }
    assert!(last > 0.99, "the fade ends on the new drape: {last}");
    // The budget lets the old drape go after the fade: nothing moves.
    let n = frames.len();
    assert_eq!(
        frames[n - 1].1,
        frames[n - 2].1,
        "a jump when the old drape went"
    );
}

#[test]
fn the_same_frames_at_the_same_times_are_the_same_bytes() {
    let Some(gpu) = gpu_with(ImageryCompression::Off) else {
        return;
    };
    let a = the_swap(&gpu, Micros(350_000));
    let b = the_swap(&gpu, Micros(350_000));
    assert_eq!(a.len(), b.len());
    for ((t, x), (_, y)) in a.iter().zip(&b) {
        assert!(x == y, "the frame at {t:?} differs between two runs");
    }
}

#[test]
fn a_time_that_does_not_move_holds_the_picture() {
    let Some(gpu) = gpu_with(ImageryCompression::Off) else {
        return;
    };
    let renderer = TileRenderer::new(&gpu, TEXTURE_FORMAT);
    let (mut pump, mut stream) = scene(&gpu);
    let t = Micros(2_000_000);
    let _ = frame(
        &gpu,
        &renderer,
        &mut pump,
        &mut stream,
        t,
        Some(wears(new(), &[old()], 2)),
    );
    let mid = Micros(t.0 + 100_000);
    let a = frame(&gpu, &renderer, &mut pump, &mut stream, mid, None);
    let revision = pump.revision();
    assert!(pump.fading() > 0, "the tile is fading");
    let b = frame(&gpu, &renderer, &mut pump, &mut stream, mid, None);
    assert_eq!(a, b, "the picture moved with no time");
    assert_eq!(pump.revision(), revision, "a new revision with no time");
    let _ = frame(
        &gpu,
        &renderer,
        &mut pump,
        &mut stream,
        Micros(mid.0 + 16_667),
        None,
    );
    assert!(
        pump.revision() > revision,
        "the time moved and the revision did not"
    );
}

#[test]
fn a_stack_whose_bottom_is_gone_still_covers_the_tile() {
    let Some(gpu) = gpu_with(ImageryCompression::Off) else {
        return;
    };
    let renderer = TileRenderer::new(&gpu, TEXTURE_FORMAT);
    let (mut pump, mut stream) = scene(&gpu);
    // The old drape released before the draw set that names it under the
    // new one arrives: the new one is the lowest held, drawn opaque.
    stream.inbox.push_back(ServerMessage::Evict {
        resources: vec![old()],
    });
    let pixels = frame(
        &gpu,
        &renderer,
        &mut pump,
        &mut stream,
        Micros(2_000_000),
        Some(wears(new(), &[old()], 2)),
    );
    for p in inside(&pixels) {
        let (w, off) = mix_of(p);
        assert!(
            off < 0.02 && w > 0.99,
            "{p:?}: the tile is not covered by the drape it wears"
        );
    }
}
