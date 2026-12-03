// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **A census of the ground a glide over relief does not have.**
//!
//! The real chain, end to end, as an interactive host runs it: a relief
//! served as quantized-mesh terrain ([`HeightfieldSource`], 77 vertices a
//! side), the globe's own loader (`tuile_planetary::globe`), the geometry
//! server's traversal and budget in process, the pump's uploads, stitches
//! and resolution, and the tile renderer. The camera glides over the relief
//! as a person does on a phone, first over ground it has never seen (tiles
//! arriving, ancestors standing in) and then again (tiles held).
//!
//! What is counted is on the picture, never on a list of what was selected:
//! the frame is drawn in the geometry view over a clear colour no ground
//! has, and a pixel of that colour under the horizon is ground the picture
//! does not have. Each such pixel's ray is then marched against the relief
//! itself, on the CPU, and the place it meets the ground says what kind of
//! opening it is: a place no drawn tile covers, the inside of a drawn tile,
//! or a seam — and, for a seam, the levels and roles of the tiles on both
//! sides, whether either band is part-way through a morph, and whether
//! either tile's plan holds more knots than its uniform does.
//!
//! A machine without a usable adapter skips, with a printed reason.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DVec2, DVec3, Vec3};

use support::{gpu, poll, Server};
use tuile_core::budget::{BudgetConfig, Bytes, Micros, Role};
use tuile_core::fetch::Fetched;
use tuile_core::geo::{ecef_to_geodetic, geodetic_to_ecef, Geodetic};
use tuile_core::raster::{ImageryCoord, ImageryProvider, RasterError, TilingScheme};
use tuile_core::runtime::in_process_with;
use tuile_core::source::TileId;
use tuile_core::stitch;
use tuile_core::traversal::{Config, ViewState};
use tuile_terrain::{
    GeoRect, GeographicTilingScheme, HeightfieldSource, Heights, Outside, TerrainSource,
    TerrainSourceError, TileCoord,
};
use tuile_wgpu::{
    ContentPump, GpuContext, TileRenderer, ViewUniform, DEPTH_FORMAT, SAMPLES, STITCH_ROWS,
    TEXTURE_FORMAT,
};

/// The picture counted: the phone's landscape frame, scaled down.
const WIDTH: u32 = 874;
const HEIGHT: u32 = 402;
/// The screen the traversal refines for: the phone's, in pixels.
const SCREEN: (f64, f64) = (2622.0, 1206.0);
/// The vertical field of view, radians.
const FOVY_DEG: f64 = 45.0;
/// The geometry view: a flat lit surface; black is nothing drawn.
const DIAGNOSTIC_GEOMETRY: f32 = 3.0;

/// The highest summit, degrees.
const SUMMIT: (f64, f64) = (6.865, 45.833);
/// How far the relief reaches from it, degrees: it fades to the ellipsoid
/// over the outer half.
const REACH: f64 = 6.0;

/// An alpine massif: a summit 4.7 km up, ridges a couple of kilometres
/// apart and half a kilometre high, and smaller ones on them.
struct Alps;

impl Heights for Alps {
    fn height(&self, lon: f64, lat: f64) -> f64 {
        let (dl, dp) = (lon - SUMMIT.0, lat - SUMMIT.1);
        let fade = |d: f64| {
            let t = ((REACH - d.abs()) / (REACH / 2.0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let (e, n) = (dl * 77_600.0, dp * 111_150.0);
        let massif = 3_400.0 * (-(e * e + n * n) / (2.0 * 7_000.0 * 7_000.0)).exp();
        let ridges = 450.0 * (e / 1_100.0).sin() * (n / 1_500.0).cos()
            + 160.0 * (e / 260.0 + 1.0).sin() * (n / 330.0).sin();
        (1_300.0 + massif + ridges) * fade(dl) * fade(dp)
    }

    fn footprint(&self) -> GeoRect {
        GeoRect::from_degrees(
            SUMMIT.0 - REACH,
            SUMMIT.1 - REACH,
            SUMMIT.0 + REACH,
            SUMMIT.1 + REACH,
        )
    }
}

/// The relief as a terrain source serves it.
struct Relief(HeightfieldSource<Alps>);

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
        _coord: ImageryCoord,
    ) -> Result<Fetched<bytes::Bytes>, RasterError> {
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

    /// Resolves once the clock has reached frame `until`.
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

/// How many frames resource `key` is withheld: anything from none to
/// `hold`, by a hash of the key, so that tiles asked for together arrive in
/// every order.
fn withheld(key: u64, salt: u64, hold: u64) -> u64 {
    let mut z = key ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) % (hold + 1)
}

/// The globe's loader, each mesh and drape withheld for frames of its own,
/// and one load in `fail` (none at 0) failing the first time it is asked.
struct Late {
    inner: Arc<dyn tuile_core::source::TileLoader>,
    clock: Arc<FrameClock>,
    hold: u64,
    fail: u64,
    failed: std::sync::Mutex<std::collections::HashSet<u64>>,
}

impl Late {
    /// Whether the load of `key` fails this time: the first time only, for
    /// one key in `fail`.
    fn fails(&self, key: u64) -> bool {
        self.fail > 0
            && withheld(key, 3, self.fail - 1) == 0
            && self.failed.lock().expect("failed").insert(key)
    }
}

#[async_trait::async_trait]
impl tuile_core::source::TileLoader for Late {
    async fn load(
        &self,
        id: TileId,
    ) -> Result<tuile_core::source::Loaded, tuile_core::source::LoadError> {
        let until = self.clock.now() + withheld(id.0, 1, self.hold);
        self.clock.until(until).await;
        if self.fails(id.0) {
            return Err(tuile_core::source::LoadError::Failed("withheld".into()));
        }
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
        let until = self.clock.now() + withheld(key, 2, self.hold);
        self.clock.until(until).await;
        if self.fails(key) {
            return Err(tuile_core::source::LoadError::Failed("withheld".into()));
        }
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

/// Where the camera is and where it looks.
#[derive(Clone, Copy, Debug)]
struct Pose {
    lon: f64,
    lat: f64,
    height: f64,
    heading: f64,
    pitch: f64,
}

/// The glide the phone was filmed on: 24 s towards the summit.
const FROM: Pose = Pose {
    lon: 6.86,
    lat: 46.13,
    height: 7_500.0,
    heading: 180.0,
    pitch: -15.0,
};
const TO: Pose = Pose {
    lon: 6.865,
    lat: 45.935,
    height: 5_500.0,
    heading: 180.0,
    pitch: -22.0,
};
const SECONDS: f64 = 24.0;
const HZ: u32 = 30;

fn along(t: f64) -> Pose {
    let mix = |a: f64, b: f64| a + (b - a) * t;
    Pose {
        lon: mix(FROM.lon, TO.lon),
        lat: mix(FROM.lat, TO.lat),
        height: mix(FROM.height, TO.height),
        heading: mix(FROM.heading, TO.heading),
        pitch: mix(FROM.pitch, TO.pitch),
    }
}

/// The eye, the direction it looks, and the camera's up.
struct Camera {
    eye: DVec3,
    forward: DVec3,
    up: DVec3,
    right: DVec3,
    /// The local vertical at the eye.
    zenith: DVec3,
    height: f64,
}

fn camera(pose: Pose) -> Camera {
    let (lon, lat) = (pose.lon.to_radians(), pose.lat.to_radians());
    let eye = geodetic_to_ecef(Geodetic {
        lon,
        lat,
        height: pose.height,
    });
    let zenith = DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin());
    let east = DVec3::new(-lon.sin(), lon.cos(), 0.0);
    let north = zenith.cross(east);
    let (h, p) = (pose.heading.to_radians(), pose.pitch.to_radians());
    let level = north * h.cos() + east * h.sin();
    let forward = (level * p.cos() + zenith * p.sin()).normalize();
    let right = forward.cross(zenith).normalize();
    let up = right.cross(forward).normalize();
    Camera {
        eye,
        forward,
        up,
        right,
        zenith,
        height: pose.height,
    }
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

/// A session over the relief: the server and the pump that draws for it.
struct Session {
    server: Server,
    stream: tuile_core::protocol::InProcessStream,
    pump: ContentPump,
    clock: Arc<FrameClock>,
}

/// How a session's loads come.
#[derive(Clone, Copy)]
struct Loads {
    /// Each withheld up to this many frames.
    hold: u64,
    /// One in this many failing the first time (none at 0).
    fail: u64,
    /// The GPU budget, MiB: small enough, it evicts and loads again.
    gpu_mib: u64,
}

/// A session whose loads come as `loads` says.
fn session(loads: Loads) -> Session {
    let mut source = HeightfieldSource::new(Alps, 16);
    source.outside = Outside::Ellipsoid;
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
        hold: loads.hold,
        fail: loads.fail,
        failed: Default::default(),
    });
    let (stream, server) = in_process_with(
        tree,
        loader,
        Config::interactive_globe(),
        BudgetConfig::interactive(Bytes::mib(loads.gpu_mib)),
    )
    .expect("a valid budget");
    let mut pump = ContentPump::new(camera(FROM).eye);
    pump.keep_contents(true);
    Session {
        server: Box::pin(server.run()),
        stream,
        pump,
        clock,
    }
}

/// One frame of the host's loop, without its picture.
fn step(s: &mut Session, gpu: &GpuContext, cam: &Camera, at: Micros) {
    s.clock.tick();
    poll(&mut s.server);
    s.pump.set_time(at);
    let deadline = s.pump.deadline(60);
    s.pump
        .advance(&mut s.stream, gpu, &[view_of(cam)], cam.eye, deadline);
    poll(&mut s.server);
}

/// One frame drawn as the viewer draws it — the tiles that own their ground,
/// then the ancestors standing in — with nothing behind them, in the
/// geometry view: `WIDTH × HEIGHT` RGBA8, row by row.
fn picture(gpu: &GpuContext, pump: &mut ContentPump, cam: &Camera) -> Vec<u8> {
    let make = |label, format, usage, samples| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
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
        "census msaa",
        TEXTURE_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        SAMPLES,
    );
    let msaa_view = msaa.create_view(&wgpu::TextureViewDescriptor::default());
    let target = make(
        "census target",
        TEXTURE_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        1,
    );
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth = make(
        "census depth",
        DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        SAMPLES,
    );
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());

    let renderer = TileRenderer::new(gpu, TEXTURE_FORMAT);
    pump.rebase(&gpu.queue, cam.eye);
    let view_m =
        glam::camera::rh::view::look_to_mat4(Vec3::ZERO, cam.forward.as_vec3(), cam.up.as_vec3());
    let proj = glam::camera::rh::proj::directx::perspective(
        (FOVY_DEG as f32).to_radians(),
        WIDTH as f32 / HEIGHT as f32,
        20.0,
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
            label: Some("census pass"),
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
        renderer.render(&mut pass, drawn.exact.into_iter(), false);
        renderer.render_fallback(&mut pass, drawn.fallback.into_iter());
    }
    let row_bytes = WIDTH * 4;
    let padded = row_bytes.div_ceil(256) * 256;
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("census readback"),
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

/// The direction of pixel `(col, row)`'s ray.
fn ray(cam: &Camera, col: u32, row: u32) -> DVec3 {
    let tan = (FOVY_DEG.to_radians() / 2.0).tan();
    let aspect = f64::from(WIDTH) / f64::from(HEIGHT);
    let x = ((f64::from(col) + 0.5) / f64::from(WIDTH) * 2.0 - 1.0) * tan * aspect;
    let y = (1.0 - (f64::from(row) + 0.5) / f64::from(HEIGHT) * 2.0) * tan;
    (cam.forward + cam.right * x + cam.up * y).normalize()
}

/// Whether a ray is under the horizon by a margin: it meets the ground
/// within the reach of the relief's tiles.
fn under_the_horizon(cam: &Camera, dir: DVec3) -> bool {
    let radius = 6_371_000.0f64;
    let dip = (radius / (radius + cam.height)).acos();
    dir.dot(cam.zenith) < -(dip + 1.0f64.to_radians()).sin()
}

/// Where a ray first meets the relief: marched, then halved down to a
/// metre. `None` past 400 km.
fn meets(cam: &Camera, dir: DVec3) -> Option<(f64, f64)> {
    let above = |t: f64| {
        let g = ecef_to_geodetic(cam.eye + dir * t);
        g.height - Alps.height(g.lon.to_degrees(), g.lat.to_degrees())
    };
    let (mut low, mut t) = (0.0f64, 0.0f64);
    while t < 400_000.0 {
        let next: f64 = t + (t * 0.002f64).max(10.0);
        if above(next) < 0.0 {
            low = t;
            t = next;
            break;
        }
        t = next;
    }
    if t >= 400_000.0 {
        return None;
    }
    let mut high = t;
    while high - low > 1.0 {
        let mid = 0.5 * (low + high);
        if above(mid) < 0.0 {
            high = mid;
        } else {
            low = mid;
        }
    }
    let g = ecef_to_geodetic(cam.eye + dir * high);
    Some((g.lon, g.lat))
}

/// A tile drawn this frame.
#[derive(Clone, Copy, Debug)]
struct Drawn {
    level: u32,
    role: Role,
    rect: GeoRect,
    /// Its band is part-way through a morph.
    sliding: bool,
    /// Its plan has more knots than its uniform holds.
    overflows: bool,
}

/// Where `(lon, lat)` is in `rect`, from 0 to 1 each way.
fn inside(rect: &GeoRect, lon: f64, lat: f64) -> Option<(f64, f64)> {
    let (u, v) = (
        (lon - rect.west) / rect.width(),
        (lat - rect.south) / rect.height(),
    );
    ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some((u, v))
}

/// The plans the pump's tiles would be drawn with, as `tuile_core::stitch`
/// makes them from the draw set: whether each holds more knots than a
/// tile's uniform does.
fn overflowing(pump: &ContentPump) -> std::collections::HashSet<TileId> {
    let drawn: std::collections::HashSet<TileId> = pump
        .draw_set()
        .items
        .iter()
        .map(|i| i.mesh.tile())
        .collect();
    let held: Vec<(TileId, stitch::Edges)> = pump
        .resident_contents()
        .filter(|(t, _, _)| drawn.contains(t))
        .map(|(t, _, c)| (t, stitch::Edges::of(c)))
        .collect();
    let located: Vec<(TileId, (u32, u64, u64), &stitch::Edges)> = held
        .iter()
        .filter_map(|(t, e)| Some((*t, e.cell()?, e)))
        .collect();
    let tiles: Vec<stitch::Tile<'_>> = located
        .iter()
        .map(|(_, c, e)| stitch::Tile {
            level: c.0,
            x: c.1,
            y: c.2,
            source: c.0,
            edges: e,
        })
        .collect();
    let plans = stitch::plan(&tiles, (2, 1), stitch::BAND);
    located
        .iter()
        .zip(&plans)
        .filter(|(_, p)| p.packed().len() > STITCH_ROWS)
        .map(|((t, _, _), _)| *t)
        .collect()
}

fn drawn_now(pump: &ContentPump) -> Vec<Drawn> {
    let over = overflowing(pump);
    let scheme = GeographicTilingScheme::default();
    pump.draw_set()
        .items
        .iter()
        .filter(|i| pump.drawn_tiles().contains(&i.mesh.tile()))
        .map(|i| {
            let tile = i.mesh.tile();
            let (z, x, y) = tile.terrain_coord();
            Drawn {
                level: z,
                role: i.role,
                rect: scheme.tile_rect(TileCoord::new(z, x, y)),
                sliding: pump.band_morph(tile).is_some_and(|m| m < 1.0),
                overflows: over.contains(&tile),
            }
        })
        .collect()
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Exact => "exact",
        Role::Held => "held",
        Role::Fallback => "stand-in",
    }
}

fn traits(d: &Drawn) -> String {
    format!(
        "L{} {}{}{}",
        d.level,
        role_name(d.role),
        if d.sliding { " sliding" } else { "" },
        if d.overflows { " OVERFLOW" } else { "" }
    )
}

/// What kind of opening a hole pixel is, from where its ray meets the
/// relief and what is drawn there.
fn classify(drawn: &[Drawn], at: Option<(f64, f64)>) -> String {
    let Some((lon, lat)) = at else {
        return "ray meets no relief".into();
    };
    let covering = |lon: f64, lat: f64| -> Option<(&Drawn, (f64, f64))> {
        drawn
            .iter()
            .filter_map(|d| inside(&d.rect, lon, lat).map(|uv| (d, uv)))
            .filter(|(d, _)| d.role != Role::Fallback)
            .max_by_key(|(d, _)| d.level)
            .or_else(|| {
                drawn
                    .iter()
                    .filter_map(|d| inside(&d.rect, lon, lat).map(|uv| (d, uv)))
                    .max_by_key(|(d, _)| d.level)
            })
    };
    let Some((here, (u, v))) = covering(lon, lat) else {
        return "no drawn tile covers it (outside the draw set)".into();
    };
    // The nearest side, as a part of the tile.
    let sides = [(u, 0usize), (v, 1), (1.0 - u, 2), (1.0 - v, 3)];
    let (near, side) = sides
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .expect("four sides");
    if near > 0.06 {
        return format!("inside a drawn tile ({})", traits(here));
    }
    let r = &here.rect;
    let step = 0.02;
    let (ol, op) = match side {
        0 => (r.west - step * r.width(), lat),
        1 => (lon, r.south - step * r.height()),
        2 => (r.east + step * r.width(), lat),
        _ => (lon, r.north + step * r.height()),
    };
    match covering(ol, op) {
        Some((there, _)) => {
            let gap = here.level.abs_diff(there.level);
            format!(
                "seam, {} level(s) apart: {} | {}",
                gap,
                traits(here),
                traits(there)
            )
        }
        None => format!("edge with nothing drawn across ({})", traits(here)),
    }
}

/// One pass of the glide: the open pixels of each picture, by kind.
struct Census {
    frames: Vec<(f64, u64, usize, usize, usize, usize)>,
    kinds: BTreeMap<String, (u64, u32)>,
    overflow_tiles: usize,
}

fn glide(gpu: &GpuContext, s: &mut Session, every: u32, back: bool, label: &str) -> Census {
    let frames = (SECONDS * f64::from(HZ)) as u32;
    let mut census = Census {
        frames: Vec::new(),
        kinds: BTreeMap::new(),
        overflow_tiles: 0,
    };
    let overflows_before = tuile_core::metrics::metrics().stitch_overflows.get();
    for k in 0..=frames {
        let t = f64::from(k) / f64::from(frames);
        let cam = camera(along(if back { 1.0 - t } else { t }));
        step(
            s,
            gpu,
            &cam,
            Micros(u64::from(k) * 1_000_000 / u64::from(HZ)),
        );
        if k % every != 0 {
            let _ = s.pump.resolve(gpu);
            continue;
        }
        let pixels = picture(gpu, &mut s.pump, &cam);
        let drawn = drawn_now(&s.pump);
        let mut open = 0u64;
        let mut here: BTreeMap<String, u64> = BTreeMap::new();
        for row in 0..HEIGHT {
            for col in 0..WIDTH {
                let i = ((row * WIDTH + col) * 4) as usize;
                if pixels[i] >= 8 || pixels[i + 1] >= 8 || pixels[i + 2] >= 8 {
                    continue;
                }
                let dir = ray(&cam, col, row);
                if !under_the_horizon(&cam, dir) {
                    continue;
                }
                open += 1;
                *here.entry(classify(&drawn, meets(&cam, dir))).or_default() += 1;
            }
        }
        let count = |r: Role| drawn.iter().filter(|d| d.role == r).count();
        let over = drawn.iter().filter(|d| d.overflows).count();
        census.overflow_tiles = census.overflow_tiles.max(over);
        census.frames.push((
            t * SECONDS,
            open,
            count(Role::Exact) + count(Role::Held),
            count(Role::Fallback),
            drawn.iter().filter(|d| d.sliding).count(),
            over,
        ));
        for (kind, n) in here {
            let e = census.kinds.entry(kind).or_default();
            e.0 += n;
            e.1 += 1;
        }
    }
    let overflowed = tuile_core::metrics::metrics().stitch_overflows.get() - overflows_before;
    println!("== {label}: {overflowed} plans the pump dropped for overflow");
    println!("   t (s)   open px   exact+held  stand-ins  sliding  overflowing");
    for (t, open, exact, fallback, sliding, over) in &census.frames {
        println!("   {t:5.1}   {open:7}   {exact:10}  {fallback:9}  {sliding:7}  {over:11}");
    }
    println!("   by kind (pixels over all pictures, pictures it was in):");
    for (kind, (n, frames)) in &census.kinds {
        println!("   {n:8} px in {frames:3} pictures  {kind}");
    }
    census
}

/// **The census.** Every picture of the glide, under every way tiles can
/// come — as they load, held, late and out of order, failing once, evicted
/// and loaded again on the way back — has no open pixel under the horizon;
/// and the control, the same glide with no stitching at all, has some (the
/// fixture opens the seams a stitch has to close). Prints, per picture, how
/// many pixels are open and by kind.
#[test]
#[ignore = "slow: gpu: a census of a glide over relief, minutes under lavapipe"]
fn census_of_a_glide_over_relief() {
    let Some(gpu) = gpu() else { return };
    // One picture in `TUILE_CENSUS_EVERY` frames (two by default).
    let every = std::env::var("TUILE_CENSUS_EVERY")
        .ok()
        .and_then(|e| e.parse().ok())
        .unwrap_or(2);
    let total = |c: &Census| c.frames.iter().map(|f| f.1).sum::<u64>();
    let at_once = Loads {
        hold: 0,
        fail: 0,
        gpu_mib: 1024,
    };
    let mut s = session(at_once);
    let first = glide(
        &gpu,
        &mut s,
        every,
        false,
        "first visit, loads as they come",
    );
    let again = glide(&gpu, &mut s, every, false, "again, tiles held");
    s.pump.set_stitching(None);
    let bare = glide(&gpu, &mut s, every, false, "again, unstitched (control)");
    // Every load withheld up to half a second, each its own: tiles asked
    // for together land in every order, ancestors standing in meanwhile.
    let mut late = session(Loads {
        hold: u64::from(HZ) / 2,
        ..at_once
    });
    let delayed = glide(&gpu, &mut late, every, false, "loads withheld 0-15 frames");
    // One load in five failing the first time, late as well.
    let mut failing = session(Loads {
        hold: u64::from(HZ) / 2,
        fail: 5,
        ..at_once
    });
    let failed = glide(
        &gpu,
        &mut failing,
        every,
        false,
        "one load in five failing once",
    );
    // A budget that cannot hold the way there: evicted on the way, loaded
    // again on the way back.
    let mut small = session(Loads {
        hold: u64::from(HZ) / 4,
        fail: 0,
        gpu_mib: 48,
    });
    let there = glide(&gpu, &mut small, every, false, "small budget, there");
    let back = glide(&gpu, &mut small, every, true, "small budget, back");
    let summary = [
        ("first visit", &first),
        ("again", &again),
        ("withheld", &delayed),
        ("failing", &failed),
        ("small budget there", &there),
        ("small budget back", &back),
    ];
    let mut open = Vec::new();
    for (name, c) in summary.iter().chain([("unstitched", &bare)].iter()) {
        println!(
            "== total {name}: {} px; most tiles overflowing in one picture: {}",
            total(c),
            c.overflow_tiles
        );
    }
    for (name, c) in summary {
        if total(c) > 0 {
            open.push(format!(
                "{name}: {} px over {} pictures",
                total(c),
                c.frames.iter().filter(|f| f.1 > 0).count()
            ));
        }
    }
    assert!(total(&bare) > 0, "the fixture opens no seam unstitched");
    assert!(open.is_empty(), "ground open under the horizon: {open:#?}");
}
