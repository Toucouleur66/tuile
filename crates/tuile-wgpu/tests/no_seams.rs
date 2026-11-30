// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! GPU in the loop: put two tiles of different detail side by side and look at
//! the line where they meet.
//!
//! # Why this exists
//!
//! A hairline grid along tile boundaries survived three fixes in a row —
//! chained coverage edges, an outward reach on the outer ones, a half-texel
//! inset — every one of them reasoned out from the code and none of them
//! measured. Each shipped, and each was reported back from a screenshot.
//!
//! The measurement they were missing is this one. Two neighbouring tiles at
//! different levels genuinely do not meet: the coarser one's edge is a chord
//! across a span the finer one crosses in several, so the two curves part
//! company between their shared endpoints, and the gap is visible from a camera
//! the moment nothing closes it. Nothing is hung under an edge: the stitch
//! (`tuile_core::stitch`) closes it, and `docs/explorations/seams-without-skirts.md`
//! says how.
//!
//! The test renders the same pair twice, bare and unstitched, then as the
//! engine draws it, and asserts **both** directions:
//!
//! - bare, the seam is there — otherwise the fixture is not reproducing the
//!   defect and the test guards nothing;
//! - as drawn, it is gone.
//!
//! Which makes it self-validating: it cannot pass by testing nothing.
//!
//! # The gate
//!
//! A machine without a usable adapter skips, with a printed reason. Set
//! `TUILE_REQUIRE_GPU=1` to turn that skip into a failure, which is what CI
//! should do wherever a GPU is expected.

mod support;

use glam::{DVec3, Vec3};

use support::{exact, exacts, fallback, gpu, mesh, Scripted};
use tuile_core::budget::FrameDeadline;
use tuile_core::content::DecodedTileContent;
use tuile_core::geo::{geodetic_to_ecef, Geodetic};
use tuile_core::source::TileId;
use tuile_terrain::{
    to_decoded, to_ground, upsample, GeoRect, GeographicTilingScheme, Header, QuantizedMesh,
    TileCoord,
};
use tuile_wgpu::{
    prepare, ContentPump, GpuContext, TileRenderer, ViewUniform, DEPTH_FORMAT, SAMPLES,
    TEXTURE_FORMAT,
};

/// Frame size. Larger than the other GPU tests: a seam is one or two pixels
/// wide, and at 256 the whole defect can hide between two samples.
const SIZE: u32 = 512;

fn rect_of(tile: TileId) -> GeoRect {
    let (z, x, y) = tile.terrain_coord();
    GeographicTilingScheme::default().tile_rect(TileCoord::new(z, x, y))
}

/// A tile tessellated `steps × steps` across, flat at sea level.
///
/// Flat on purpose. The gap under test is not caused by relief — it is the
/// difference between one chord and several across a curved surface, so a
/// perfectly smooth ellipsoid produces it in full. Relief would only add noise
/// to a measurement that is already unambiguous.
fn grid_mesh(rect: &GeoRect, steps: usize) -> QuantizedMesh {
    let (lon, lat) = rect.center();
    let c = geodetic_to_ecef(Geodetic {
        lon,
        lat,
        height: 0.0,
    });
    let n = steps + 1;
    let mut u = Vec::with_capacity(n * n);
    let mut v = Vec::with_capacity(n * n);
    for row in 0..n {
        for col in 0..n {
            u.push(col as f64 / steps as f64);
            v.push(row as f64 / steps as f64);
        }
    }
    let mut indices = Vec::with_capacity(steps * steps * 6);
    for row in 0..steps {
        for col in 0..steps {
            let i = (row * n + col) as u32;
            let (a, b, cc, d) = (i, i + 1, i + n as u32, i + n as u32 + 1);
            indices.extend_from_slice(&[a, b, cc, cc, b, d]);
        }
    }
    let at = |col: usize, row: usize| (row * n + col) as u32;
    QuantizedMesh {
        header: Header {
            center: [c.x, c.y, c.z],
            min_height: 0.0,
            max_height: 0.0,
            bounding_sphere_center: [c.x, c.y, c.z],
            bounding_sphere_radius: 1.0e6,
            horizon_occlusion: [0.0; 3],
        },
        u,
        v,
        height: vec![0.0; n * n],
        indices,
        normals: None,
        // Deliberately listed back to front. This is what the wire delivers —
        // the format promises no order — and stitching a wall out of an
        // unsorted list is what made the first attempt at skirts draw smears.
        edges: [
            (0..n).rev().map(|row| at(0, row)).collect(),
            (0..n).rev().map(|col| at(col, 0)).collect(),
            (0..n).rev().map(|row| at(n - 1, row)).collect(),
            (0..n).rev().map(|col| at(col, n - 1)).collect(),
        ],
        metadata_available: None,
        watermask: None,
        cut: 0,
    }
}

/// Tile `tile` as a grid of `steps` chords a side, as the engine makes
/// ground of it: its surface, nothing hung under it.
fn content_for(tile: TileId, steps: usize) -> DecodedTileContent {
    let rect = rect_of(tile);
    to_ground(&grid_mesh(&rect, steps), &rect)
}

fn on_the_ground(rect: &GeoRect, u: f64, v: f64) -> DVec3 {
    geodetic_to_ecef(Geodetic {
        lon: rect.west + u * rect.width(),
        lat: rect.south + v * rect.height(),
        height: 0.0,
    })
}

/// Renders the pair and returns how many pixels of the frame show the void
/// behind the ground.
///
/// The clear colour is the marker. Both tiles are untextured, so they sample the
/// white 1×1 and come out bright; anything that is *not* bright is a place where
/// neither tile put a fragment, which is precisely the question.
fn holes_through_the_ground(
    gpu: &GpuContext,
    pump: &mut ContentPump,
    eye: DVec3,
    look_at: DVec3,
) -> u64 {
    // The real picture, counting the clear colour.
    render_and_count(
        gpu,
        pump,
        eye,
        look_at,
        DIAGNOSTIC_OFF,
        &mut |px| px[0] < 8 && px[1] < 8 && px[2] < 8,
        None,
    )
}

/// The real picture.
const DIAGNOSTIC_OFF: f32 = 0.0;
/// Magenta wherever no imagery layer reached the fragment. See `shader.wgsl`.
const DIAGNOSTIC_COVERAGE: f32 = 2.0;

/// Renders in the coverage view and counts the fragments painted magenta —
/// those no imagery layer claimed at all.
fn magenta_in_the_coverage_view(
    gpu: &GpuContext,
    pump: &mut ContentPump,
    eye: DVec3,
    look_at: DVec3,
) -> u64 {
    // The shell, prepared exactly as the viewer prepares it, and rebased on the
    // eye like everything else.
    let shell = prepare(
        gpu,
        &tuile_terrain::globe_shell([0.09, 0.15, 0.24, 1.0]),
        DVec3::ZERO,
    );
    shell.rebase(&gpu.queue, eye);
    // Magenta is `(1, 0, 1)`; covered ground is green or blue, both of which
    // have far more green than red. Resolving four samples can only dilute it,
    // so the test is "leaning towards magenta", not "exactly magenta".
    render_and_count(
        gpu,
        pump,
        eye,
        look_at,
        DIAGNOSTIC_COVERAGE,
        &mut |px| i32::from(px[0]) > i32::from(px[1]) + 40 && px[2] > 100,
        Some(&shell),
    )
}

fn render_and_count(
    gpu: &GpuContext,
    pump: &mut ContentPump,
    eye: DVec3,
    look_at: DVec3,
    mode: f32,
    counts: &mut dyn FnMut([u8; 4]) -> bool,
    backdrop: Option<&tuile_wgpu::PreparedTile>,
) -> u64 {
    let data = render(gpu, pump, eye, look_at, mode, backdrop);
    // The middle of the frame only, where the seam is aimed. The edges are
    // where the two tiles run out and the true void begins; counting those
    // would measure the framing rather than the join.
    let (lo, hi) = (SIZE * 3 / 8, SIZE * 5 / 8);
    let mut holes = 0u64;
    for row in lo..hi {
        for col in lo..hi {
            let i = ((row * SIZE + col) * 4) as usize;
            if counts([data[i], data[i + 1], data[i + 2], data[i + 3]]) {
                holes += 1;
            }
        }
    }
    holes
}

/// One frame of what `pump` draws, seen from `eye` towards `look_at` in the
/// diagnostic view `mode`, with `backdrop` behind it: `SIZE × SIZE` RGBA8,
/// row by row.
fn render(
    gpu: &GpuContext,
    pump: &mut ContentPump,
    eye: DVec3,
    look_at: DVec3,
    mode: f32,
    backdrop: Option<&tuile_wgpu::PreparedTile>,
) -> Vec<u8> {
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
    // Multisampled, because the session is: the tile pipeline is built for
    // `SAMPLES` and a single-sample pass will not accept it. It also matters to
    // what is being measured — a gap narrower than a pixel survives as partial
    // coverage rather than vanishing, which is exactly how it reaches the eye.
    let msaa = make(
        "seam msaa",
        TEXTURE_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        SAMPLES,
    );
    let msaa_view = msaa.create_view(&wgpu::TextureViewDescriptor::default());
    let target = make(
        "seam target",
        TEXTURE_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        1,
    );
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth = make(
        "seam depth",
        DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        SAMPLES,
    );
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());

    let renderer = TileRenderer::new(gpu, TEXTURE_FORMAT);
    pump.rebase(&gpu.queue, eye);

    // Rebased: the eye is the origin of render space, so the target is where it
    // sits relative to the eye.
    let forward = (look_at - eye).normalize();
    // Local up, unless the view is straight down — where it is anti-parallel to
    // the forward direction and `look_to_rh` degenerates to a matrix of NaN,
    // rendering an empty frame that a test would happily read as "no defect".
    let local_up = eye.normalize();
    let up = if local_up.cross(forward).length() > 1.0e-6 {
        local_up
    } else {
        DVec3::Z.cross(forward).normalize_or(DVec3::X)
    };
    let view_m = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, forward.as_vec3(), up.as_vec3());
    let proj =
        glam::camera::rh::proj::directx::perspective(60f32.to_radians(), 1.0, 100.0, 40_000_000.0);
    renderer.set_view(
        &gpu.queue,
        &ViewUniform {
            view_proj: (proj * view_m).to_cols_array(),
            // Ambient only, and no atmosphere: this test is about whether a
            // fragment exists, not what colour it ended up.
            params: [1.0, mode, 0.0, 0.0],
            ..Default::default()
        },
    );

    let (drawn, _) = pump.resolve(gpu);

    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("seam pass"),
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
                    // Cleared to 0, and never read back: the mark says "a
                    // surface that owns this ground drew here", which is only
                    // true within one frame.
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Discard,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        // The backstop the session draws first: a whole-planet shell, carrying
        // no imagery of its own, behind everything. Leaving it out of the
        // fixture would hide the very thing that shows through a seam.
        if let Some(shell) = backdrop {
            renderer.render_background(&mut pass, std::iter::once(shell));
        }
        // A fallback ancestor is backdrop, not geometry: it stands in for ground
        // that is not its own and must never win a pixel from a surface that
        // owns it. See `tuile_wgpu::Drawn`.
        renderer.render(&mut pass, drawn.exact.into_iter(), false);
        renderer.render_fallback(&mut pass, drawn.fallback.into_iter());
    }

    let bytes = (SIZE * SIZE * 4) as u64;
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("seam readback"),
        size: bytes,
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
    let data = slice.get_mapped_range().expect("map range").to_vec();
    readback.unmap();
    data
}

/// The same pair of different-detail tiles, but asked the question the coverage
/// view asks: is any fragment reached by no imagery layer at all?
fn magenta_at_a_lod_boundary(gpu: &GpuContext, stitched: bool) -> u64 {
    let coarse = TileId::from_terrain(4, 17, 10);
    let fine = TileId::from_terrain(5, 33, 21);
    let mut stream = Scripted::new([
        support::select(exacts(&[coarse, fine]), 1),
        mesh(coarse, 1, textured(coarse, 2)),
        mesh(fine, 1, textured(fine, 8)),
    ]);
    let seam = on_the_ground(&rect_of(fine), 1.0, 0.5);
    let up = seam.normalize();
    let east = DVec3::Z.cross(up).normalize();
    let eye = seam + up * 60_000.0 + east * 60_000.0;
    let mut pump = ContentPump::new(eye);
    pump.set_stitching(stitched.then_some(0));
    pump.pump(&mut stream, gpu, FrameDeadline::UNBOUNDED);
    magenta_in_the_coverage_view(gpu, &mut pump, eye, seam)
}

/// A tile carrying one imagery layer over the whole of itself, as draped ground
/// does — so a fragment with no layer means a fragment that is not this tile.
fn textured(tile: TileId, steps: usize) -> DecodedTileContent {
    let mut c = content_for(tile, steps);
    for mesh in &mut c.meshes {
        mesh.material.base_color_texture = None;
    }
    c.imagery = vec![whole_tile_layer()];
    c
}

/// **A change of detail level leaves no fragment without imagery either.**
///
/// The pair that genuinely does not meet, asked the coverage question with the
/// shell behind it — which is the exact combination a camera sees: a crack, and
/// underneath it a backstop that carries no imagery of its own.
#[test]
fn a_lod_boundary_leaves_no_fragment_without_imagery() {
    let Some(gpu) = gpu() else { return };

    let bare = magenta_at_a_lod_boundary(&gpu, false);
    assert!(
        bare > 0,
        "the fixture shows no bare fragment even unstitched, so it is not \
         reproducing the defect it is meant to guard"
    );

    let stitched = magenta_at_a_lod_boundary(&gpu, true);
    assert_eq!(
        stitched, 0,
        "{stitched} fragments at the change of level were reached by no imagery \
         layer ({bare} unstitched) — the backstop is showing through"
    );
}

/// Sets the pair up and renders it, stitched or not.
fn holes_at_a_lod_boundary(gpu: &GpuContext, stitched: bool) -> u64 {
    // A level-4 tile and the level-5 tile immediately west of its west edge:
    // the finer one crosses in several chords what the coarser one spans in
    // one, so their shared edge is two different curves between the same two
    // endpoints.
    let coarse = TileId::from_terrain(4, 17, 10);
    let fine = TileId::from_terrain(5, 33, 21);

    let mut stream = Scripted::new([
        support::select(exacts(&[coarse, fine]), 1),
        mesh(coarse, 1, content_for(coarse, 2)),
        mesh(fine, 1, content_for(fine, 8)),
    ]);

    // The middle of the edge the two actually share — which is the middle of
    // the *fine* tile's east edge, not of the coarse tile's west one. Those
    // differ: the fine tile spans half the coarse tile's latitude, so aiming at
    // the coarse tile's midpoint puts the camera on a corner where four tiles
    // meet and two of them are not in the fixture.
    let seam = on_the_ground(&rect_of(fine), 1.0, 0.5);

    // Obliquely, from over the coarse tile, at about forty-five degrees.
    //
    // Straight down would see nothing however wide the gap: the two edges lie
    // in the same meridian plane, so what separates them projects to zero width
    // from directly overhead. It takes an angle for the line of sight to pass
    // the lower edge and continue *under* the higher one, and that is also the
    // only way anyone has ever seen this on screen.
    let up = seam.normalize();
    let east = DVec3::Z.cross(up).normalize();
    const STANDOFF: f64 = 60_000.0;
    let eye = seam + up * STANDOFF + east * STANDOFF;

    let mut pump = ContentPump::new(eye);
    // At once: one frame is drawn, and it is the one looked at.
    pump.set_stitching(stitched.then_some(0));
    pump.pump(&mut stream, gpu, FrameDeadline::UNBOUNDED);
    holes_through_the_ground(gpu, &mut pump, eye, seam)
}

/// One flat imagery layer covering a whole tile, edge to edge.
fn whole_tile_layer() -> tuile_core::raster::ImageryLayer {
    tuile_core::raster::ImageryLayer {
        source: 0,
        coord: tuile_core::raster::ImageryCoord {
            level: 0,
            x: 0,
            y: 0,
        },
        texture: std::sync::Arc::new(tuile_core::content::DecodedTexture::from_rgba8(
            2,
            2,
            [[200u8, 200, 200, 255]; 4].concat(),
        )),
        coverage: [0.0, 0.0, 1.0, 1.0],
        translation: [0.0, 0.0],
        scale: [1.0, 1.0],
    }
}

/// Renders two *same-level* neighbours in the coverage view and counts the
/// fragments no imagery layer reached.
fn uncovered_fragments_along_a_shared_edge(gpu: &GpuContext) -> u64 {
    // Same level on both sides, so there is no crack to find and nothing to
    // blame on geometry: whatever comes back uncovered is the texturing.
    let west = TileId::from_terrain(4, 16, 10);
    let east = TileId::from_terrain(4, 17, 10);

    let content = |tile| {
        let rect = rect_of(tile);
        let mut c = to_ground(&grid_mesh(&rect, 8), &rect);
        for mesh in &mut c.meshes {
            mesh.material.base_color_texture = None;
        }
        c.imagery = vec![whole_tile_layer()];
        c
    };

    let mut stream = Scripted::new([
        support::select(exacts(&[west, east]), 1),
        mesh(west, 1, content(west)),
        mesh(east, 1, content(east)),
    ]);

    // Straight down on the middle of the edge they share, high enough that the
    // pair fills the frame from side to side.
    let seam = on_the_ground(&rect_of(east), 0.0, 0.5);
    let eye = seam + seam.normalize() * 120_000.0;
    let mut pump = ContentPump::new(eye);
    pump.pump(&mut stream, gpu, FrameDeadline::UNBOUNDED);
    magenta_in_the_coverage_view(gpu, &mut pump, eye, seam)
}

/// **No fragment of the ground is left without imagery, least of all at an edge.**
///
/// The coverage view paints magenta wherever every layer's mask answered zero,
/// so this counts the defect directly rather than inferring it from a colour.
///
/// The cause it guards against is subtle and cost three wrong fixes. A
/// multisampled pixel straddling a tile's edge is only partly covered, but its
/// shader inputs are interpolated at the pixel *centre* — which lies outside the
/// triangle. The uv is extrapolated past the tile, every `step` mask answers
/// zero together, and the ground falls through to its base colour: a bright
/// dashed hairline along every boundary. `blend_layer` clamps the uv to the
/// tile's own square before it masks, so the extrapolation lands on the edge.
/// Straight down at a level-4 pair the overshoot is small enough for the
/// coverage's own reach to hide it; `flat_ground_shows_no_hairline_between_neighbours`
/// is the oblique, close view where it is not.
#[test]
fn no_fragment_of_the_ground_is_left_without_imagery() {
    let Some(gpu) = gpu() else { return };

    let uncovered = uncovered_fragments_along_a_shared_edge(&gpu);
    assert_eq!(
        uncovered, 0,
        "{uncovered} fragments on the join between two tiles were reached by no \
         imagery layer at all, and drew the bare base colour"
    );
}

/// **Two tiles of different detail leave no gap where they meet.**
///
/// Asserts in both directions, so the test cannot pass by testing nothing: the
/// gap must be there when the tiles are bare and unstitched, and gone as the
/// engine draws them — stitched, nothing hung under them.
#[test]
fn a_lod_boundary_shows_no_seam() {
    let Some(gpu) = gpu() else { return };

    let bare = holes_at_a_lod_boundary(&gpu, false);
    assert!(
        bare > 0,
        "the fixture no longer opens a seam unstitched, so it no longer \
         guards against one — the two tiles must actually disagree about the \
         edge they share"
    );

    let drawn = holes_at_a_lod_boundary(&gpu, true);
    assert_eq!(
        drawn, 0,
        "{drawn} pixels of void through the ground at the boundary between \
         two levels ({bare} unstitched)"
    );
}

/// Tiles cut from two terrain tiles, drawn where they meet: `as_built` the
/// way the engine builds them (`to_ground`), or straight from the mesh.
fn holes_between_cut_tiles(gpu: &GpuContext, as_built: bool, stitched: bool) -> u64 {
    // Two terrain tiles of level 4 side by side, the western one measured
    // finely and the eastern in three chords: along the meridian they share,
    // the eastern surface runs kilometres under the western one — most of
    // all a sixth of the way up, the middle of its first chord, which the
    // camera looks at. (Not at the middle of the edge: cutting the eastern
    // tile in two puts a vertex there, at its true height, and closes it.) Neither is
    // drawn as itself — the west as its level-6 descendants along that line,
    // the east as its level-5 children — so every tile in the frame is cut
    // from an ancestor's terrain.
    let (west, east) = (TileCoord::new(4, 16, 10), TileCoord::new(4, 17, 10));
    let scheme = GeographicTilingScheme::default();
    let source = |of: TileCoord, steps: usize| grid_mesh(&scheme.tile_rect(of), steps);
    let (west_mesh, east_mesh) = (source(west, 16), source(east, 3));

    let mut tiles: Vec<(TileId, DecodedTileContent)> = Vec::new();
    let mut cut = |mesh: &QuantizedMesh, from: TileCoord, to: TileCoord| {
        let cut = upsample(mesh, from, to).expect("covers");
        let rect = scheme.tile_rect(to);
        let content = if as_built {
            to_ground(&cut, &rect)
        } else {
            to_decoded(&cut, &rect, 0.0)
        };
        tiles.push((TileId::from_terrain(to.level, to.x, to.y), content));
    };
    for row in 0..4 {
        cut(
            &west_mesh,
            west,
            TileCoord::new(6, 4 * west.x + 3, 4 * west.y + row),
        );
    }
    for row in 0..2 {
        cut(
            &east_mesh,
            east,
            TileCoord::new(5, 2 * east.x, 2 * east.y + row),
        );
    }

    let ids: Vec<TileId> = tiles.iter().map(|t| t.0).collect();
    let mut messages = Vec::from([support::select(exacts(&ids), 1)]);
    for (tile, content) in tiles {
        messages.push(mesh(tile, 1, content));
    }
    let mut stream = Scripted::new(messages);

    // Over the lower side, obliquely: a step is looked into from there.
    let seam = on_the_ground(&scheme.tile_rect(east), 0.0, 1.0 / 6.0);
    let up = seam.normalize();
    let east_of = DVec3::Z.cross(up).normalize();
    const STANDOFF: f64 = 60_000.0;
    let eye = seam + up * STANDOFF + east_of * STANDOFF;

    let mut pump = ContentPump::new(eye);
    pump.set_stitching(stitched.then_some(0));
    pump.pump(&mut stream, gpu, FrameDeadline::UNBOUNDED);
    holes_through_the_ground(gpu, &mut pump, eye, seam)
}

/// **Tiles cut from an ancestor's terrain leave no gap either.**
///
/// The boundary above is between two tiles drawn from their own data. Most of
/// what a camera sees is not that: past the level a source stops at, every
/// tile is cut from an ancestor, and a cut tile used to carry no edge list.
/// Where two of them met across a line of the source's own grid, the void
/// showed through.
#[test]
fn tiles_cut_from_two_terrain_tiles_show_no_seam() {
    let Some(gpu) = gpu() else { return };

    let bare = holes_between_cut_tiles(&gpu, false, false);
    assert!(
        bare > 0,
        "the fixture opens no seam between its cut tiles unstitched, so it \
         guards against nothing"
    );

    let built = holes_between_cut_tiles(&gpu, true, true);
    assert_eq!(
        built, 0,
        "{built} pixels of void between tiles cut from two terrain tiles, as \
         drawn ({bare} unstitched)"
    );
}

/// **Stitched, two tiles of different detail meet with nothing hung between
/// them.**
///
/// The same two fixtures, straight from their meshes, put on one line by the
/// vertex stage (`tuile_core::stitch`, applied in `shader.wgsl`): the void
/// that shows through both unstitched — the two tests above hold that it
/// does — does not show at all.
#[test]
fn stitched_tiles_show_no_seam_with_no_skirt_at_all() {
    let Some(gpu) = gpu() else { return };

    let levels = holes_at_a_lod_boundary(&gpu, true);
    assert_eq!(
        levels,
        0,
        "{levels} pixels of void between two levels, stitched ({} unstitched)",
        holes_at_a_lod_boundary(&gpu, false)
    );
    let cut = holes_between_cut_tiles(&gpu, false, true);
    assert_eq!(
        cut,
        0,
        "{cut} pixels of void between tiles cut from two terrain tiles, stitched ({} unstitched)",
        holes_between_cut_tiles(&gpu, false, false)
    );
}

/// **When what is drawn beside a tile changes, its edge slides to its new
/// place over a few frames, and the ground is closed in every one of them.**
///
/// A level-5 tile beside a level-4 tile of two chords: stitched, its east
/// edge is on those chords, kilometres under the curve of the Earth. Then the
/// level-4 tile is replaced by its children, which follow the curve as the
/// level-5 tile does: the edge has to come back up, and it does so over
/// [`tuile_wgpu::STITCH_SLIDE_FRAMES`] frames.
///
/// Nothing hung under any edge. The side the tile shares with its new
/// neighbours is pinned to the points they share (`tuile_core::stitch`)
/// from the frame they appear; the band behind it slides. Closed in every
/// frame — where the walls used to be the net under a slide that opened
/// thousands of pixels (`docs/explorations/seams-without-skirts.md` §2).
#[test]
#[ignore = "slow: gpu: an edge slides without a gap, ~43 s in debug"]
fn an_edge_slides_to_its_new_neighbour_and_never_gaps() {
    let Some(gpu) = gpu() else { return };
    let coarse = TileId::from_terrain(4, 17, 10);
    let fine = TileId::from_terrain(5, 33, 21);
    let children: Vec<TileId> = (0..4)
        .map(|k| TileId::from_terrain(5, 34 + k % 2, 20 + k / 2))
        .collect();
    let select = |tiles: &[TileId]| support::select(exacts(tiles), 1);
    let seam = on_the_ground(&rect_of(fine), 1.0, 0.5);
    let up = seam.normalize();
    let east = DVec3::Z.cross(up).normalize();
    // From over the tile that slides: its edge starts under its new
    // neighbours', and a step is looked into from its lower side.
    let eye = seam + up * 60_000.0 - east * 60_000.0;

    // Holes in the picture: before the change, then frame by frame after it.
    let holes = || -> Vec<u64> {
        let content = |tile: TileId, steps: usize| mesh(tile, 1, content_for(tile, steps));
        let mut messages = Vec::from([
            select(&[coarse, fine]),
            content(coarse, 2),
            content(fine, 8),
        ]);
        messages.extend(children.iter().map(|child| content(*child, 8)));
        let mut stream = Scripted::new(messages);
        let mut pump = ContentPump::new(eye);
        pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
        assert_eq!(
            pump.sliding(),
            0,
            "tiles that appear are where they belong at once"
        );
        let mut seen = vec![holes_through_the_ground(&gpu, &mut pump, eye, seam)];

        let mut now: Vec<TileId> = vec![fine];
        now.extend(&children);
        stream.inbox.push_back(select(&now));
        pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
        assert_eq!(
            pump.sliding(),
            1,
            "the tile that stays slides; its new neighbours do not"
        );
        for _ in 0..tuile_wgpu::STITCH_SLIDE_FRAMES + 2 {
            seen.push(holes_through_the_ground(&gpu, &mut pump, eye, seam));
            pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
        }
        assert_eq!(pump.sliding(), 0, "the slide ends");
        seen
    };

    let seen = holes();
    assert!(
        seen.iter().all(|n| *n == 0),
        "a frame shows the void: {seen:?}"
    );
}

/// **A tile beside an ancestor standing in for its missing neighbour meets
/// it.**
///
/// The ancestor is drawn as ground, and planned with the tiles beside it.
/// Seen from both sides of the seam; bare of the stitch, the fixture opens
/// it from the lower side.
#[test]
fn a_tile_beside_a_stand_in_shows_no_seam() {
    let Some(gpu) = gpu() else { return };
    let ancestor = TileId::from_terrain(4, 17, 10);
    let fine = TileId::from_terrain(5, 33, 21);
    let missing = TileId::from_terrain(5, 34, 21);
    let seam = on_the_ground(&rect_of(fine), 1.0, 0.5);
    let up = seam.normalize();
    let east = DVec3::Z.cross(up).normalize();
    let holes = |side: f64, stitched: bool| {
        let eye = seam + up * 60_000.0 + east * side * 60_000.0;
        let mut stream = Scripted::new([
            support::select(vec![exact(fine), fallback(ancestor, &[missing])], 1),
            mesh(ancestor, 1, content_for(ancestor, 2)),
            mesh(fine, 1, content_for(fine, 8)),
        ]);
        let mut pump = ContentPump::new(eye);
        pump.set_stitching(stitched.then_some(0));
        pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
        holes_through_the_ground(&gpu, &mut pump, eye, seam)
    };
    let bare = holes(1.0, false);
    assert!(bare > 0, "the fixture opens no seam unstitched");
    for side in [1.0, -1.0] {
        let drawn = holes(side, true);
        assert_eq!(
            drawn, 0,
            "{drawn} pixels of void beside a stand-in, eye on side {side} ({bare} unstitched)"
        );
    }
}

/// A block of `n × n` same-level neighbours, flat at sea level, each drawn as
/// the engine draws ground (`to_ground`: its surface, nothing under it) and
/// carrying one flat imagery layer over the whole of itself; and the pixels of
/// one frame of it, looked at obliquely from a kilometre up — the view a
/// person flies at, where the hairlines were seen.
///
/// Every pixel of ground is the same colour by construction: the ground is
/// flat, its imagery is one grey, and the light is all ambient. So anything
/// else inside the block is the join between two tiles showing.
fn flat_block(gpu: &GpuContext, stitched: bool) -> (Vec<u8>, [u8; 4]) {
    const LEVEL: u32 = 15;
    const N: u64 = 5;
    // 10°E on the equator, where the heightfield example lays its relief.
    let (x0, y0) = (34_586u64, 16_382u64);
    let tiles: Vec<TileId> = (0..N * N)
        .map(|k| TileId::from_terrain(LEVEL, x0 + k % N, y0 + k / N))
        .collect();
    let mut messages = Vec::from([support::select(exacts(&tiles), 1)]);
    for &tile in &tiles {
        let rect = rect_of(tile);
        let mut c = to_ground(&grid_mesh(&rect, 16), &rect);
        for mesh in &mut c.meshes {
            mesh.material.base_color_texture = None;
        }
        // Placed as the engine places a layer over a tile it covers whole:
        // its coverage reaching past the tile's edges by `EDGE_REACH`.
        let flat = whole_tile_layer();
        let r = tuile_core::raster::GeoRect {
            west: rect.west,
            south: rect.south,
            east: rect.east,
            north: rect.north,
        };
        c.imagery = vec![tuile_core::raster::ImageryLayer::placed(
            flat.coord,
            flat.texture,
            &r,
            &r,
        )];
        messages.push(mesh(tile, 1, c));
    }
    let mut stream = Scripted::new(messages);

    // The middle of the block, seen from a kilometre over a point south of it
    // at sixty degrees under the horizon.
    let centre = rect_of(TileId::from_terrain(LEVEL, x0 + N / 2, y0 + N / 2));
    let target = on_the_ground(&centre, 0.5, 0.5);
    let up = target.normalize();
    let north = up.cross(DVec3::Z.cross(up)).normalize();
    const HEIGHT: f64 = 1_000.0;
    let eye = target - north * (HEIGHT / 60f64.to_radians().tan()) + up * HEIGHT;

    let shell = prepare(
        gpu,
        &tuile_terrain::globe_shell([0.09, 0.15, 0.24, 1.0]),
        DVec3::ZERO,
    );
    shell.rebase(&gpu.queue, eye);
    let mut pump = ContentPump::new(eye);
    pump.set_stitching(stitched.then_some(0));
    pump.pump(&mut stream, gpu, FrameDeadline::UNBOUNDED);
    let pixels = render(gpu, &mut pump, eye, target, DIAGNOSTIC_OFF, Some(&shell));
    // The ground's colour: what the middle of the frame is.
    let i = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    let ground = [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]];
    (pixels, ground)
}

/// Pixels in the middle half of the frame that are not the ground's colour.
fn off_colour(pixels: &[u8], ground: [u8; 4]) -> Vec<(u32, u32, [u8; 4])> {
    let (lo, hi) = (SIZE / 4, SIZE * 3 / 4);
    let mut off = Vec::new();
    for row in lo..hi {
        for col in lo..hi {
            let i = ((row * SIZE + col) * 4) as usize;
            let px = [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]];
            if px.iter().zip(ground).any(|(a, b)| a.abs_diff(b) > 2) {
                off.push((col, row, px));
            }
        }
    }
    off
}

/// **Flat ground shows no line where two tiles of one level meet.**
///
/// The dotted grey-blue hairlines along tile edges, on flat ground, on every
/// backend: a block of same-level tiles, one colour all over, must come out
/// one colour all over — the joins included. Asked stitched, as a window
/// draws, and unstitched.
#[test]
fn flat_ground_shows_no_hairline_between_neighbours() {
    let Some(gpu) = gpu() else { return };
    let mut seen = Vec::new();
    for stitched in [true, false] {
        let (pixels, ground) = flat_block(&gpu, stitched);
        assert!(
            ground[0] > 100 && ground[0].abs_diff(ground[2]) < 4,
            "the middle of the frame is not the block's grey ({ground:?}): the \
             fixture is not looking at its ground"
        );
        // `TUILE_SEAM_PICTURES=<dir>` keeps the frame, to be looked at.
        if let Ok(dir) = std::env::var("TUILE_SEAM_PICTURES") {
            image::RgbaImage::from_raw(SIZE, SIZE, pixels.clone())
                .expect("a whole frame")
                .save(
                    std::path::Path::new(&dir).join(format!("flat-block-stitched-{stitched}.png")),
                )
                .expect("the picture is written");
        }
        let off = off_colour(&pixels, ground);
        seen.push(format!(
            "stitched {stitched}: {} pixels of flat ground are not its colour \
             {ground:?}, e.g. {:?}",
            off.len(),
            &off[..off.len().min(6)]
        ));
        if off.is_empty() {
            seen.pop();
        }
    }
    assert!(seen.is_empty(), "{seen:#?}");
}
