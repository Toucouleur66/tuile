// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **The ground seen from close to it, while tiles are late and some never
//! come.**
//!
//! The real chain, as an interactive host runs it: hills served as
//! quantized-mesh terrain, the globe's own loader with every load withheld
//! for frames of its own and some loads never answered at all, the geometry
//! server's traversal and budget in process, the pump's uploads, stitches
//! and resolution, and the tile renderer. The eye hovers some tens of metres
//! over a hillside, looking a few degrees under the horizon, and drifts.
//!
//! What is counted is on the picture: each frame is drawn in the geometry
//! view over a clear colour no ground has, and a pixel of that colour under
//! the horizon is ground the picture does not have. Each such pixel is
//! told apart by what the frame drew where its ray meets the hills: no
//! tile selected there, a tile drawn as itself, or an ancestor standing in
//! for a tile that is not there.

use crate::support;

use std::sync::Arc;

use glam::{DVec2, DVec3, Vec3};

use support::{gpu, poll, Server};
use tuile_core::budget::{BudgetConfig, Bytes, Micros, Role};
use tuile_core::fetch::Fetched;
use tuile_core::geo::{ecef_to_geodetic, geodetic_to_ecef, Geodetic};
use tuile_core::raster::{ImageryCoord, ImageryProvider, RasterError, TilingScheme};
use tuile_core::runtime::in_process_with;
use tuile_core::source::TileId;
use tuile_core::traversal::{Config, ViewState};
use tuile_terrain::{
    GeoRect, HeightfieldSource, Heights, Outside, TerrainSource, TerrainSourceError, TileCoord,
};
use tuile_wgpu::{
    ContentPump, DepthDirection, GpuContext, TargetLayout, TileRenderer, ViewUniform, DEPTH_FORMAT,
    TEXTURE_FORMAT,
};

/// The picture counted.
const WIDTH: u32 = 512;
const HEIGHT: u32 = 256;
/// The screen the traversal refines for: a laptop's, in pixels.
const SCREEN: (f64, f64) = (2880.0, 1800.0);
/// The vertical field of view, degrees.
const FOVY_DEG: f64 = 45.0;
/// The geometry view: a flat lit surface; black is nothing drawn.
const DIAGNOSTIC_GEOMETRY: f32 = 3.0;
/// The frames the eye drifts, then holds still.
const DRIFT_FRAMES: u32 = 90;
const STILL_FRAMES: u32 = 300;
/// The host's rate, frames a second.
const HZ: u32 = 30;
/// The most frames a load is withheld: a fifth of a second.
const HOLD: u64 = 6;
/// One load in this many is late: withheld up to [`LATE`] frames, three
/// seconds.
const LATE_ONE_IN: u64 = 4;
const LATE: u64 = 90;
/// One mesh in this many, from [`NEVER_FROM`] down, is never answered.
const NEVER_ONE_IN: u64 = 5;
const NEVER_FROM: u32 = 11;

/// Where the eye starts: over a hillside, looking a little east of north.
const CENTRE: (f64, f64) = (2.353_180_4, 43.958_754_2);
/// How far the hills reach from it, degrees: they fade to the ellipsoid
/// over the outer half.
const REACH: f64 = 1.5;
/// The eye's height over the hills under it, metres.
const ABOVE: f64 = 55.0;
const HEADING: f64 = 0.324;
/// Under the horizontal, degrees.
const PITCH: f64 = 13.861;
/// How far north the eye drifts, metres.
const DRIFT: f64 = 400.0;

/// Wooded hills: ridges a couple of kilometres apart and two hundred
/// metres high, and smaller ones on them.
struct Hills;

impl Heights for Hills {
    fn height(&self, lon: f64, lat: f64) -> f64 {
        let (dl, dp) = (lon - CENTRE.0, lat - CENTRE.1);
        let fade = |d: f64| {
            let t = ((REACH - d.abs()) / (REACH / 2.0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let (e, n) = (dl * 80_100.0, dp * 111_150.0);
        let ground = 380.0
            + 220.0 * (e / 1_800.0).sin() * (n / 2_300.0 + 0.7).cos()
            + env("CLOSE_AMP", 70) as f64 * (e / 420.0 + 1.0).sin() * (n / 510.0).sin()
            + 18.0 * (e / 95.0).sin() * (n / 130.0 + 0.3).cos();
        ground * fade(dl) * fade(dp)
    }

    fn footprint(&self) -> GeoRect {
        GeoRect::from_degrees(
            CENTRE.0 - REACH,
            CENTRE.1 - REACH,
            CENTRE.0 + REACH,
            CENTRE.1 + REACH,
        )
    }
}

struct Relief(HeightfieldSource<Hills>);

#[async_trait::async_trait]
impl TerrainSource for Relief {
    async fn fetch_tile(&self, coord: TileCoord) -> Result<Fetched<Vec<u8>>, TerrainSourceError> {
        self.0.tile(coord).map(Fetched::undated)
    }
}

/// A 4 × 4 PNG of one colour, for every imagery tile.
struct OnePicture;

const PICTURE: [u8; 73] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 4, 0, 0, 0, 4, 8, 2, 0,
    0, 0, 38, 147, 9, 41, 0, 0, 0, 16, 73, 68, 65, 84, 120, 156, 99, 168, 104, 202, 131, 35, 6,
    226, 56, 0, 73, 242, 22, 129, 231, 235, 56, 46, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[async_trait::async_trait]
impl ImageryProvider for OnePicture {
    fn tiling_scheme(&self) -> TilingScheme {
        TilingScheme::web_mercator()
    }

    async fn fetch_tile_bytes(
        &self,
        coord: ImageryCoord,
    ) -> Result<Fetched<bytes::Bytes>, RasterError> {
        // A layer that has no picture for some places: one in
        // `CLOSE_IMAGERY_ONE_IN` from `CLOSE_IMAGERY_FROM` down is absent.
        let (from, one_in) = (
            env("CLOSE_IMAGERY_FROM", 99),
            env("CLOSE_IMAGERY_ONE_IN", 1),
        );
        let key = coord.x ^ (coord.y << 24) ^ (u64::from(coord.level) << 56);
        if u64::from(coord.level) >= from && hashed(key, 5, one_in) == 0 {
            return Err(RasterError::Fetch(tuile_core::fetch::FetchError::NotFound(
                url::Url::parse("tuile:absent/close").expect("a url"),
            )));
        }
        Ok(Fetched::undated(bytes::Bytes::from_static(&PICTURE)))
    }
}

/// The frames a session has drawn, which a withheld load waits on.
#[derive(Default)]
struct FrameClock {
    frame: std::sync::atomic::AtomicU64,
    waiting: std::sync::Mutex<Vec<std::task::Waker>>,
}

impl FrameClock {
    fn tick(&self) {
        self.frame.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        for w in self.waiting.lock().expect("wakers").drain(..) {
            w.wake();
        }
    }

    fn now(&self) -> u64 {
        self.frame.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn until(&self, until: u64) {
        std::future::poll_fn(|cx| {
            if self.now() >= until {
                return std::task::Poll::Ready(());
            }
            self.waiting
                .lock()
                .expect("wakers")
                .push(cx.waker().clone());
            std::task::Poll::Pending
        })
        .await;
    }
}

/// A number from 0 to `below - 1` by a hash of `key`.
fn hashed(key: u64, salt: u64, below: u64) -> u64 {
    let mut z = key ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) % below
}

/// Whether the mesh of `id` is never answered.
fn never(id: TileId) -> bool {
    let (level, ..) = id.terrain_coord();
    level >= env("CLOSE_NEVER_FROM", u64::from(NEVER_FROM)) as u32
        && hashed(id.0, 3, NEVER_ONE_IN) == 0
}

/// The globe's loader, each mesh and drape withheld for frames of its own,
/// and some meshes never answered.
struct Late {
    inner: Arc<dyn tuile_core::source::TileLoader>,
    clock: Arc<FrameClock>,
}

#[async_trait::async_trait]
impl tuile_core::source::TileLoader for Late {
    async fn load(
        &self,
        id: TileId,
    ) -> Result<tuile_core::source::Loaded, tuile_core::source::LoadError> {
        if never(id) {
            std::future::pending::<()>().await;
        }
        let hold = if hashed(id.0, 4, LATE_ONE_IN) == 0 {
            LATE
        } else {
            HOLD
        };
        let until = self.clock.now() + hashed(id.0, 1, hold + 1);
        self.clock.until(until).await;
        self.inner.load(id).await
    }

    fn drapes(&self, id: TileId) -> Option<tuile_core::source::DrapeReach> {
        self.inner.drapes(id)
    }

    async fn load_drape(
        &self,
        id: TileId,
        layer: tuile_core::budget::LayerId,
        level: u32,
    ) -> Result<tuile_core::content::DrapeContent, tuile_core::source::LoadError> {
        let key = id.0 ^ (u64::from(level) << 56);
        let until = self.clock.now() + hashed(key, 2, HOLD + 1);
        self.clock.until(until).await;
        self.inner.load_drape(id, layer, level).await
    }

    fn holds(&self, r: tuile_core::budget::ResourceId) -> tuile_core::budget::Presence {
        self.inner.holds(r)
    }

    fn store_events(&self) -> u64 {
        self.inner.store_events()
    }

    fn store_changes(
        &self,
        since: u64,
        asked: &[(tuile_core::budget::ResourceId, tuile_core::budget::Presence)],
        touched: &mut Vec<tuile_core::budget::ResourceId>,
    ) -> u64 {
        self.inner.store_changes(since, asked, touched)
    }

    fn stored(&self, out: &mut tuile_core::budget::DiskTiers) -> bool {
        self.inner.stored(out)
    }

    async fn warm_up(&self, through_level: u32) {
        self.inner.warm_up(through_level).await;
    }

    fn epoch(&self) -> u64 {
        self.inner.epoch()
    }
}

struct Camera {
    eye: DVec3,
    forward: DVec3,
    up: DVec3,
    right: DVec3,
    zenith: DVec3,
    height: f64,
}

/// The eye `north` metres north of the start, [`ABOVE`] the hills there.
fn camera(north: f64) -> Camera {
    camera_turned(north, 0.0)
}

/// [`camera`], turned `turn` degrees right of [`HEADING`].
fn camera_turned(north: f64, turn: f64) -> Camera {
    let lat_deg = CENTRE.1 + north / 111_150.0;
    let height = Hills.height(CENTRE.0, lat_deg) + ABOVE;
    let (lon, lat) = (CENTRE.0.to_radians(), lat_deg.to_radians());
    let eye = geodetic_to_ecef(Geodetic { lon, lat, height });
    let zenith = DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin());
    let east = DVec3::new(-lon.sin(), lon.cos(), 0.0);
    let north_dir = zenith.cross(east);
    let (h, p) = ((HEADING + turn).to_radians(), -PITCH.to_radians());
    let level = north_dir * h.cos() + east * h.sin();
    let forward = (level * p.cos() + zenith * p.sin()).normalize();
    let right = forward.cross(zenith).normalize();
    let up = right.cross(forward).normalize();
    Camera {
        eye,
        forward,
        up,
        right,
        zenith,
        height,
    }
}

fn env(name: &str, or: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(or)
}

fn max_level() -> u32 {
    env("CLOSE_MAX_LEVEL", 17) as u32
}

fn view_of(cam: &Camera) -> ViewState {
    ViewState::perspective(
        cam.eye,
        cam.forward,
        cam.up,
        DVec2::new(SCREEN.0, SCREEN.1),
        FOVY_DEG.to_radians(),
    )
}

struct Session {
    server: Server,
    stream: tuile_core::protocol::InProcessStream,
    pump: ContentPump,
    clock: Arc<FrameClock>,
}

fn session() -> Session {
    let mut source = HeightfieldSource::new(Hills, max_level());
    source.outside = Outside::Ellipsoid;
    // A source whose coarse tiles have few vertices, as an irregular
    // network's do: an ancestor standing in is far from the ground.
    let posts = env("CLOSE_POSTS", source.tile_steps.vertices_per_side(0) as u64);
    source.tile_steps = tuile_core::tile_steps::TileSteps::uniform(posts as u32 - 1);
    let layer = source.layer();
    let (tree, loader, _) = tuile_planetary::globe(
        Relief(source),
        OnePicture,
        layer,
        tuile_planetary::GlobeOptions::default(),
    );
    let clock = Arc::new(FrameClock::default());
    let loader: Arc<dyn tuile_core::source::TileLoader> = Arc::new(Late {
        inner: loader,
        clock: Arc::clone(&clock),
    });
    let (stream, server) = in_process_with(
        tree,
        loader,
        Config::interactive_globe(),
        BudgetConfig::interactive(Bytes::mib(env("CLOSE_MIB", 1024))),
    )
    .expect("a valid budget");
    let frames = Arc::clone(&clock);
    let server = server.with_clock(Arc::new(move || {
        Micros(frames.now() * 1_000_000 / u64::from(HZ))
    }));
    Session {
        server: Box::pin(server.run()),
        stream,
        pump: ContentPump::new(camera(0.0).eye),
        clock,
    }
}

fn step(s: &mut Session, gpu: &GpuContext, cam: &Camera, at: Micros) {
    s.clock.tick();
    poll(&mut s.server);
    s.pump.set_time(at);
    let deadline = s.pump.deadline(60);
    s.pump
        .advance(&mut s.stream, gpu, &[view_of(cam)], cam.eye, deadline);
    poll(&mut s.server);
}

fn renderer(gpu: &GpuContext) -> TileRenderer {
    TileRenderer::for_layout(
        gpu,
        TargetLayout {
            colour: TEXTURE_FORMAT,
            depth: DEPTH_FORMAT,
            samples: 1,
            direction: DepthDirection::Forward,
        },
    )
}

/// One frame drawn as the viewer draws its ground — the tiles that own it,
/// then the ancestors standing in — over black, in the geometry view.
fn picture(
    gpu: &GpuContext,
    renderer: &TileRenderer,
    pump: &mut ContentPump,
    cam: &Camera,
) -> Vec<u8> {
    let make = |label, format, usage| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let target = make(
        "close target",
        TEXTURE_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth = make(
        "close depth",
        DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());

    pump.rebase(&gpu.queue, cam.eye);
    let view_m =
        glam::camera::rh::view::look_to_mat4(Vec3::ZERO, cam.forward.as_vec3(), cam.up.as_vec3());
    let proj = glam::camera::rh::proj::directx::perspective(
        (FOVY_DEG as f32).to_radians(),
        WIDTH as f32 / HEIGHT as f32,
        1.0,
        40_000_000.0,
    );
    renderer.set_view(
        &gpu.queue,
        &ViewUniform {
            view_proj: (proj * view_m).to_cols_array(),
            params: [1.0, DIAGNOSTIC_GEOMETRY, 0.0, 0.0],
            ..Default::default()
        },
    );
    let (drawn, _) = pump.resolve(gpu);
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("close pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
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
        renderer.render(&mut pass, drawn.exact.into_iter(), false);
        renderer.render_fallback(&mut pass, drawn.fallback.into_iter());
    }
    let row_bytes = WIDTH * 4;
    let padded = row_bytes.div_ceil(256) * 256;
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("close readback"),
        size: u64::from(padded * HEIGHT),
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
                bytes_per_row: Some(padded),
                rows_per_image: Some(HEIGHT),
            },
        },
        wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let mapped = slice.get_mapped_range().expect("map range").to_vec();
    readback.unmap();
    mapped
        .chunks(padded as usize)
        .flat_map(|row| row[..row_bytes as usize].to_vec())
        .collect()
}

fn ray(cam: &Camera, col: u32, row: u32) -> DVec3 {
    let tan = (FOVY_DEG.to_radians() / 2.0).tan();
    let aspect = f64::from(WIDTH) / f64::from(HEIGHT);
    let x = ((f64::from(col) + 0.5) / f64::from(WIDTH) * 2.0 - 1.0) * tan * aspect;
    let y = (1.0 - (f64::from(row) + 0.5) / f64::from(HEIGHT) * 2.0) * tan;
    (cam.forward + cam.right * x + cam.up * y).normalize()
}

/// Where a ray meets the hills, degrees, within 30 km: marched, then
/// halved down to a few centimetres.
fn ground_hit(cam: &Camera, dir: DVec3) -> Option<(f64, f64)> {
    let above = |t: f64| {
        let g = ecef_to_geodetic(cam.eye + dir * t);
        g.height - Hills.height(g.lon.to_degrees(), g.lat.to_degrees())
    };
    let (mut lo, mut t) = (0.0, 0.5);
    while t < 30_000.0 {
        if above(t) < 0.0 {
            let mut hi = t;
            for _ in 0..30 {
                let mid = (lo + hi) / 2.0;
                if above(mid) < 0.0 {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let g = ecef_to_geodetic(cam.eye + dir * hi);
            return Some((g.lon.to_degrees(), g.lat.to_degrees()));
        }
        lo = t;
        t += 0.5 + t * 0.002;
    }
    None
}

/// The tile's rectangle, degrees: west, south, east, north.
fn rect(id: TileId) -> (f64, f64, f64, f64) {
    let (level, x, y) = id.terrain_coord();
    let span = 180.0 / (1u64 << level) as f64;
    let (w, s) = (x as f64 * span - 180.0, y as f64 * span - 90.0);
    (w, s, w + span, s + span)
}

fn inside(id: TileId, (lon, lat): (f64, f64)) -> bool {
    let (w, s, e, n) = rect(id);
    (w..=e).contains(&lon) && (s..=n).contains(&lat)
}

/// How far `at` is from the nearest side of `id`, metres.
fn from_a_side(id: TileId, (lon, lat): (f64, f64)) -> f64 {
    let (w, s, e, n) = rect(id);
    let k = lat.to_radians().cos() * 111_320.0;
    [
        (lon - w) * k,
        (e - lon) * k,
        (lat - s) * 111_150.0,
        (n - lat) * 111_150.0,
    ]
    .into_iter()
    .fold(f64::INFINITY, f64::min)
}

/// What one open pixel is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Open {
    /// Its ray misses the hills within 30 km.
    Sky,
    /// No item of the draw set serves the ground there.
    Unselected,
    /// Served by a tile drawn as itself (or held), this far from its side.
    Drawn { near_side: bool },
    /// Served by an ancestor standing in, prepared or not.
    StandIn { prepared: bool },
}

#[derive(Default)]
struct Census {
    open: u64,
    /// One open pixel in sixteen, told apart.
    kinds: std::collections::BTreeMap<Open, u64>,
    /// A few open pixels: the column, row, the ground, the role and tile.
    seen: Vec<String>,
}

fn census(pixels: &[u8], cam: &Camera, pump: &ContentPump) -> Census {
    let radius = 6_371_000.0f64;
    let dip = (radius / (radius + cam.height)).acos();
    let mut out = Census::default();
    for row in 0..HEIGHT {
        for col in 0..WIDTH {
            let i = ((row * WIDTH + col) * 4) as usize;
            let bare = pixels[i] < 8 && pixels[i + 1] < 8 && pixels[i + 2] < 8;
            let dir = ray(cam, col, row);
            if !bare || dir.dot(cam.zenith) >= -(dip + 1.0f64.to_radians()).sin() {
                continue;
            }
            out.open += 1;
            // Every pixel is counted; a sample of them is told apart.
            if out.open % 16 != 1 {
                continue;
            }
            let kind = match ground_hit(cam, dir) {
                None => Open::Sky,
                Some(at) => {
                    let item = pump
                        .draw_set()
                        .items
                        .iter()
                        .find(|item| item.serves.iter().any(|s| inside(*s, at)));
                    match item {
                        None => Open::Unselected,
                        Some(item) if item.role == Role::Fallback => Open::StandIn {
                            prepared: pump.prepared(item.mesh.tile()).is_some(),
                        },
                        Some(item) => Open::Drawn {
                            near_side: from_a_side(item.mesh.tile(), at) < 3.0,
                        },
                    }
                }
            };
            *out.kinds.entry(kind).or_default() += 1;
            if out.seen.len() < 4 {
                out.seen.push(format!("({col},{row}) {kind:?}"));
            }
        }
    }
    out
}

/// Where a ray from `from` along `dir` first meets the meshes of `tile` as
/// uploaded, metres along it; `None` when it meets none of their triangles
/// (either face).
fn first_hit(pump: &ContentPump, tile: TileId, from: DVec3, dir: DVec3) -> Option<f64> {
    let prepared = pump.prepared(tile)?;
    let origin = prepared.origin_ecef();
    let mut best: Option<f64> = None;
    for mesh in prepared.uploaded_meshes() {
        let at = |i: u32| origin + Vec3::from(mesh.positions[i as usize]).as_dvec3();
        for t in mesh.indices.as_chunks::<3>().0 {
            let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
            let (e1, e2) = (b - a, c - a);
            let p = dir.cross(e2);
            let det = e1.dot(p);
            if det.abs() < 1e-12 {
                continue;
            }
            let s = from - a;
            let u = s.dot(p) / det;
            let q = s.cross(e1);
            let v = dir.dot(q) / det;
            let d = e2.dot(q) / det;
            if (0.0..=1.0).contains(&u) && v >= 0.0 && u + v <= 1.0 && d > 0.0 {
                best = Some(best.map_or(d, |b: f64| b.min(d)));
            }
        }
    }
    best
}

/// The mesh serving the ground under the eye, and what a ray straight down
/// and one down the middle of the picture's lower half meet of it: its
/// level, role, the drop to it (negative: the eye is under it, the ray
/// up meets it) and the distance along the middle ray.
fn under_the_eye(cam: &Camera, pump: &ContentPump) -> Option<String> {
    let g = ecef_to_geodetic(cam.eye);
    let at = (g.lon.to_degrees(), g.lat.to_degrees());
    let item = pump
        .draw_set()
        .items
        .iter()
        .find(|item| item.serves.iter().any(|s| inside(*s, at)))?;
    let tile = item.mesh.tile();
    let down = first_hit(pump, tile, cam.eye, -cam.zenith);
    let up = first_hit(pump, tile, cam.eye, cam.zenith);
    let middle = first_hit(pump, tile, cam.eye, ray(cam, WIDTH / 2, HEIGHT * 3 / 4));
    let vertices: usize = pump.prepared(tile).map_or(0, |p| {
        p.uploaded_meshes().iter().map(|m| m.positions.len()).sum()
    });
    Some(format!(
        " under the eye: level-{} {:?} ({vertices} vertices), down {down:.1?}, up {up:.1?}, middle ray {middle:.0?}",
        tile.terrain_coord().0,
        item.role,
    ))
}

/// What each of a few pixels shows: the nearest drawn mesh its ray meets
/// (level, role, metres along the ray), the relief's own distance, and
/// the tile serving the relief there.
fn probe_pixels(cam: &Camera, pump: &ContentPump) {
    for row in (64..=88).step_by(6) {
        for col in (10..=170).step_by(20) {
            let dir = ray(cam, col, row);
            let mut hits: Vec<(f64, u32, Role)> = pump
                .draw_set()
                .items
                .iter()
                .filter_map(|item| {
                    let tile = item.mesh.tile();
                    first_hit(pump, tile, cam.eye, dir)
                        .map(|d| (d, tile.terrain_coord().0, item.role))
                })
                .collect();
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            let relief = ground_hit(cam, dir).map(|at| {
                let served = pump
                    .draw_set()
                    .items
                    .iter()
                    .find(|item| item.serves.iter().any(|s| inside(*s, at)))
                    .map(|item| (item.mesh.tile().terrain_coord().0, item.role));
                let d = (geodetic_to_ecef(Geodetic {
                    lon: at.0.to_radians(),
                    lat: at.1.to_radians(),
                    height: Hills.height(at.0, at.1),
                }) - cam.eye)
                    .length();
                (d.round(), served)
            });
            println!(
                "probe ({col},{row}): meets {:?}; relief {relief:?}",
                hits.iter()
                    .take(3)
                    .map(|h| (h.0.round(), h.1, h.2))
                    .collect::<Vec<_>>()
            );
        }
    }
}

/// **No frame opens the ground**, the eye close to it, tiles landing late
/// and some never landing.
#[test]
#[ignore = "slow: gpu: hundreds of frames close to the ground"]
fn close_to_the_ground_nothing_opens() {
    let Some(gpu) = gpu() else { return };
    let renderer = renderer(&gpu);
    let mut s = session();
    if std::env::var("CLOSE_UNSTITCHED").is_ok() {
        s.pump.set_stitching(None);
    }
    // Counted from the first frame that draws every wanted tile, as itself
    // or by an ancestor: before it the viewer covers the planet with its
    // shell, which this picture leaves out.
    let mut landed = false;
    let mut open: Vec<(u32, u64)> = Vec::new();
    for k in 0..DRIFT_FRAMES + STILL_FRAMES {
        let north = DRIFT * (f64::from(k) / f64::from(DRIFT_FRAMES)).min(1.0);
        // Turning: up to `CLOSE_TURN` degrees right and back, twice over.
        let turn = env("CLOSE_TURN", 0) as f64
            * (std::f64::consts::PI * f64::from(k) / f64::from(DRIFT_FRAMES))
                .sin()
                .abs()
            * f64::from(u8::from(k < 2 * DRIFT_FRAMES));
        let cam = camera_turned(north, turn);
        step(
            &mut s,
            &gpu,
            &cam,
            Micros(u64::from(k) * 1_000_000 / u64::from(HZ)),
        );
        let pixels = picture(&gpu, &renderer, &mut s.pump, &cam);
        let c = census(&pixels, &cam, &s.pump);
        if env("CLOSE_PROBE_FRAME", u64::MAX) == u64::from(k) {
            probe_pixels(&cam, &s.pump);
        }
        if let Ok(dir) = std::env::var("CLOSE_PNG_DIR") {
            if k % 30 == 0 {
                image::save_buffer(
                    format!("{dir}/close-{k:03}.png"),
                    &pixels,
                    WIDTH,
                    HEIGHT,
                    image::ColorType::Rgba8,
                )
                .expect("png");
            }
        }
        let drawn = s.pump.drawn_tiles();
        let levels = drawn.iter().map(|t| s.pump.level(*t));
        let levels = levels.clone().min().zip(levels.max());
        let m = tuile_core::metrics::metrics();
        let under = (c.open > 0)
            .then(|| under_the_eye(&cam, &s.pump))
            .flatten()
            .unwrap_or_default();
        println!(
            "close frame {k:3}: open {:6} px{under} {:?}, drawn {:3} at levels {levels:?}, wanted exact {} coarser {} lost {} {:?}",
            c.open,
            c.kinds,
            drawn.len(),
            m.frame_exact.get(),
            m.frame_coarser.get(),
            m.frame_lost.get(),
            c.seen,
        );
        landed |= !drawn.is_empty() && m.frame_lost.get() == 0;
        if landed && c.open > 0 {
            open.push((k, c.open));
        }
    }
    assert!(
        open.is_empty(),
        "frames with ground open (frame, pixels): {open:?}"
    );
}
