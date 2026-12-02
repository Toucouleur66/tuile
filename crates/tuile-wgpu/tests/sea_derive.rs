// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The sea texture a drape derives over its tile's water mask from the
//! imagery it carries (`tuile_sea::derive_wgsl`), worn by the tile dressed
//! with it: the waterline is the imagery's within a band about the mask's,
//! the depth leaves the beach gently and follows the water's colour, land
//! along the waterline borrows the sea's colour, the same drape derives the
//! same bytes twice, and a tile standing in for finer ones in an ancestor's
//! drape wears that drape's sea through the same uv transform.

mod support;

use glam::{DVec3, Mat4};
use support::{gpu, painted, whole_drape};
use tuile_core::budget::{ResourceId, TileId, UvTransform};
use tuile_core::content::{DecodedMesh, DecodedTileContent, MaterialDesc};
use tuile_core::ground::WaterMask;
use tuile_sea::SeaNeighbour;
use tuile_sea::DERIVED_SIDE_COARSE as SIDE;
use tuile_wgpu::{prepare, prepare_drape, GpuContext, Levels, PreparedDrape, PreparedTile};

/// Five kilometres across: a quad is no tile of the quadtree, so it derives
/// at the coarse side, 256 texels, nineteen and a half metres each.
const HALF: f32 = 2_500.0;
const ORIGIN: DVec3 = DVec3::new(0.0, 0.0, 6_400_000.0);
const MASK_SIDE: u32 = 32;

/// Where the imagery changes, as a share of the tile west to east: sand,
/// then a lagoon the mask calls land, a strip of sand the mask calls water,
/// the lagoon again, then deep water. The mask's shoreline is at a half.
const LAGOON_FROM: f32 = 0.46;
const SAND_STRIP: (f32, f32) = (0.50, 0.52);
const DEEP_FROM: f32 = 0.60;
const SAND: [u8; 3] = [210, 200, 170];
/// Darker than a bright lagoon on purpose: five metres by its colour, so
/// the shore's cap is seen to bite under it.
const LAGOON: [u8; 3] = [80, 120, 160];
const DEEP: [u8; 3] = [20, 60, 120];

/// A flat quad in the local XY plane, u east, v south, west half land in
/// its mask and east half water.
fn coast() -> DecodedTileContent {
    let coverage: Vec<u8> = (0..MASK_SIDE * MASK_SIDE)
        .map(|i| {
            if i % MASK_SIDE < MASK_SIDE / 2 {
                WaterMask::LAND
            } else {
                WaterMask::WATER
            }
        })
        .collect();
    DecodedTileContent {
        shed: Vec::new(),
        apart: None,
        water: Some(WaterMask::grid(MASK_SIDE, coverage).expect("a grid")),
        withheld_drape: None,
        copyright: None,
        meshes: vec![DecodedMesh {
            positions: vec![
                [-HALF, HALF, 0.0],
                [HALF, HALF, 0.0],
                [-HALF, -HALF, 0.0],
                [HALF, -HALF, 0.0],
            ],
            normals: Some(vec![[0.0, 0.0, 1.0]; 4]),
            uvs: Some(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]),
            indices: vec![0, 2, 1, 1, 2, 3],
            material: MaterialDesc {
                base_color_factor: [1.0; 4],
                base_color_texture: None,
                unlit: false,
            },
        }],
        textures: Vec::new(),
        imagery: Vec::new(),
        local_origin_ecef: ORIGIN,
        transform_local: Mat4::IDENTITY,
    }
}

fn imagery_at(u: f32) -> [u8; 3] {
    if u < LAGOON_FROM || (u >= SAND_STRIP.0 && u < SAND_STRIP.1) {
        SAND
    } else if u < DEEP_FROM {
        LAGOON
    } else {
        DEEP
    }
}

/// A drape of the imagery above over `id`, or — `with_imagery` false — a
/// drape carrying no imagery tile at all, which derives from the mask alone.
fn drape_of(gpu: &GpuContext, id: TileId, with_imagery: bool) -> (ResourceId, PreparedDrape) {
    let texture = painted(gpu, 256, 256, |x, _| {
        let [r, g, b] = imagery_at((x as f32 + 0.5) / 256.0);
        [r, g, b, 255]
    });
    let mut content = whole_drape(id, 5, texture);
    if !with_imagery {
        content.tiles.clear();
    }
    let resource = ResourceId::drape(id, content.layer, content.level);
    (resource, prepare_drape(gpu, &content))
}

/// A drape of imagery that is black everywhere over `id`: what Bing serves
/// over the open sea at many levels.
fn drape_black(gpu: &GpuContext, id: TileId) -> (ResourceId, PreparedDrape) {
    let texture = painted(gpu, 256, 256, |_, _| [0, 0, 0, 255]);
    let content = whole_drape(id, 5, texture);
    let resource = ResourceId::drape(id, content.layer, content.level);
    (resource, prepare_drape(gpu, &content))
}

/// The tile, dressed with a drape of the imagery above whose sea was
/// derived over it, and that sea read back: RGBA8, `SIDE` square.
fn derived(gpu: &GpuContext, with_imagery: bool) -> (PreparedTile, Vec<u8>) {
    let mut tile = prepare(gpu, &coast(), ORIGIN);
    let (resource, drape) = drape_of(gpu, TileId::from_terrain(5, 3, 7), with_imagery);
    let charged = drape.derive_sea(gpu, &tile, [None; 4]);
    assert_eq!(
        charged,
        (SIDE * SIDE * 4) as isize,
        "charged once, at the coarse side"
    );
    assert_eq!(
        drape.derive_sea(gpu, &tile, [None; 4]),
        0,
        "and never again"
    );
    tile.dress(
        gpu,
        &[(resource, &drape, UvTransform::IDENTITY)],
        Levels::default(),
    );
    let texture = tile
        .sea_texture()
        .expect("a derived sea texture on a device with compute");
    assert_eq!(texture.width(), SIDE, "a quad is no tile: the coarse side");
    let bytes = read_back(gpu, texture);
    (tile, bytes)
}

fn read_back(gpu: &GpuContext, texture: &wgpu::Texture) -> Vec<u8> {
    let side = texture.width();
    let bytes_per_row = side * 4;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("sea derive readback"),
        size: u64::from(bytes_per_row * side),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(side),
            },
        },
        wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback"));
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    slice.get_mapped_range().expect("map range").to_vec()
}

/// The texel at `u` across, on the middle row.
fn texel(bytes: &[u8], u: f32) -> [u8; 4] {
    let x = ((u * SIDE as f32) as u32).min(SIDE - 1);
    let i = ((SIDE / 2 * SIDE + x) * 4) as usize;
    [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
}

/// The depth a texel's alpha says, metres: `sea_depth_of` in sea.wgsl.
fn depth_of(a: u8) -> f32 {
    if a == 0 {
        return -1.0;
    }
    0.1 * 2000f32.powf((f32::from(a) - 1.0) / 254.0)
}

fn close(c: [u8; 4], to: [u8; 3], tolerance: u8) -> bool {
    c[0].abs_diff(to[0]) <= tolerance
        && c[1].abs_diff(to[1]) <= tolerance
        && c[2].abs_diff(to[2]) <= tolerance
}

#[test]
fn the_waterline_is_the_imagerys_within_the_band_about_the_masks() {
    let Some(gpu) = gpu() else { return };
    let (_tile, bytes) = derived(&gpu, true);
    // Well inside the mask's land: land, whatever the imagery.
    assert_eq!(texel(&bytes, 0.20)[3], 0, "sand far from the shore is land");
    // The lagoon the mask called land, within the band: water, shallow, the
    // lagoon's own colour.
    let lagoon = texel(&bytes, 0.48);
    let d = depth_of(lagoon[3]);
    assert!(
        d > 0.0 && d < 8.0,
        "the lagoon is shallow water: {lagoon:?} = {d} m"
    );
    assert!(
        close(lagoon, LAGOON, 12),
        "the lagoon keeps its colour: {lagoon:?}"
    );
    // The strip of sand the mask called water, within the band: land, and
    // it borrows the water's colour so the filtered texture stays the sea's.
    let strip = texel(&bytes, 0.51);
    assert_eq!(strip[3], 0, "sand within the band is land: {strip:?}");
    assert!(
        close(strip, LAGOON, 30),
        "land at the waterline borrows the water's colour: {strip:?}"
    );
    // Past the band the mask decides, and the colour says the depth: the
    // deep blue reads deep.
    let deep = texel(&bytes, 0.85);
    let d = depth_of(deep[3]);
    assert!(d > 20.0, "deep blue water is deep: {deep:?} = {d} m");
    assert!(
        close(deep, DEEP, 12),
        "deep water keeps its colour: {deep:?}"
    );
}

#[test]
fn the_depth_leaves_the_beach_gently() {
    let Some(gpu) = gpu() else { return };
    let (_tile, bytes) = derived(&gpu, true);
    // The first water texel east of the sand strip is less than a metre
    // and a half deep whatever its colour says; a hundred metres on it is
    // not, and it only gets deeper to the lagoon's edge.
    let at = |x: u32| depth_of(texel(&bytes, (x as f32 + 0.5) / SIDE as f32)[3]);
    let strip_end = (SAND_STRIP.1 * SIDE as f32) as u32;
    let first = (strip_end - 2..strip_end + 3)
        .find(|x| at(*x) > 0.0)
        .expect("water east of the sand strip");
    assert_eq!(at(first - 1), -1.0, "and sand west of it");
    assert!(
        at(first) > 0.0 && at(first) <= 1.3,
        "a texel from the shore: {} m",
        at(first)
    );
    assert!(
        at(first + 5) > 2.0 * at(first),
        "deeper five texels on: {} then {}",
        at(first),
        at(first + 5)
    );
}

#[test]
fn without_imagery_the_mask_alone_gives_a_shore_that_deepens_to_open_water() {
    let Some(gpu) = gpu() else { return };
    let (_tile, bytes) = derived(&gpu, false);
    assert_eq!(texel(&bytes, 0.3)[3], 0);
    let near = depth_of(texel(&bytes, 0.505)[3]);
    let mid = depth_of(texel(&bytes, 0.53)[3]);
    let far = depth_of(texel(&bytes, 0.95)[3]);
    assert!(
        near > 0.0 && near < mid && mid < far,
        "deepening: {near} {mid} {far}"
    );
    assert!(far > 100.0, "open water without imagery is deep: {far}");
    let c = texel(&bytes, 0.7);
    assert_eq!([c[0], c[1], c[2]], [0, 0, 0], "no imagery, no local colour");
}

#[test]
fn the_same_tile_derives_the_same_bytes() {
    let Some(gpu) = gpu() else { return };
    let (_a, first) = derived(&gpu, true);
    let (_b, second) = derived(&gpu, true);
    assert_eq!(first, second);
}

#[test]
fn a_tile_standing_in_wears_its_ancestors_sea_through_the_same_transform() {
    let Some(gpu) = gpu() else { return };
    // The ancestor, its drape and the sea derived over it.
    let mut ancestor = prepare(&gpu, &coast(), ORIGIN);
    let (resource, drape) = drape_of(&gpu, TileId::from_terrain(5, 3, 7), true);
    drape.derive_sea(&gpu, &ancestor, [None; 4]);
    ancestor.dress(
        &gpu,
        &[(resource, &drape, UvTransform::IDENTITY)],
        Levels::default(),
    );
    // A finer tile with water of its own, dressed with the ancestor's drape
    // through the transform into its quadrant: it wears the ancestor's sea
    // — the very texture — not one of its own, and nothing more is charged.
    let mut finer = prepare(&gpu, &coast(), ORIGIN);
    let quadrant = UvTransform {
        scale: [0.5, 0.5],
        offset: [0.5, 0.0],
    };
    finer.dress(&gpu, &[(resource, &drape, quadrant)], Levels::default());
    let (a, b) = (
        ancestor.sea_texture().expect("the ancestor's sea"),
        finer.sea_texture().expect("the stand-in's sea"),
    );
    assert!(std::ptr::eq(a, b), "one texture, worn by both");
    assert_eq!(drape.sea_bytes(), (SIDE * SIDE * 4) as usize);
    // Undressed, it wears none.
    finer.undress(&gpu);
    assert!(finer.sea_texture().is_none());
}

/// A tile of open sea — a uniform mask, one texel across — under black
/// imagery, with a land neighbour lent: the band about the shoreline is
/// two texels of a full grid, so the tile stays water but for its very
/// edge. Measured against the mask's one texel, the band was the tile
/// twice over, every texel saw the neighbour's land, and the black imagery
/// made the whole tile land.
#[test]
fn open_sea_under_black_imagery_stays_water_beside_a_land_neighbour() {
    let Some(gpu) = gpu() else { return };
    let mut open = coast();
    open.water = Some(WaterMask::Uniform(WaterMask::WATER));
    let mut tile = prepare(&gpu, &open, ORIGIN);
    let mut shore = coast();
    shore.water = Some(WaterMask::Uniform(WaterMask::LAND));
    let land = prepare(&gpu, &shore, ORIGIN);
    let id = TileId::from_terrain(5, 3, 7);
    let (resource, drape) = drape_black(&gpu, id);
    let east = [None, Some((&land, SeaNeighbour::WHOLE)), None, None];
    drape.derive_sea(&gpu, &tile, east);
    tile.dress(
        &gpu,
        &[(resource, &drape, UvTransform::IDENTITY)],
        Levels::default(),
    );
    let texture = tile.sea_texture().expect("a sea");
    let side = texture.width();
    let bytes = read_back(&gpu, texture);
    for u in [0.1f32, 0.5, 0.9] {
        let x = ((u * side as f32) as u32).min(side - 1);
        let i = ((side / 2 * side + x) * 4) as usize;
        assert!(
            bytes[i + 3] > 0,
            "open sea is water at {u}: {:?}",
            &bytes[i..i + 4]
        );
    }
}

#[test]
fn a_drape_whose_tile_is_all_land_has_no_sea() {
    let Some(gpu) = gpu() else { return };
    let mut content = coast();
    content.water = Some(WaterMask::Uniform(WaterMask::LAND));
    let mut tile = prepare(&gpu, &content, ORIGIN);
    let (resource, drape) = drape_of(&gpu, TileId::from_terrain(5, 3, 7), true);
    assert_eq!(drape.derive_sea(&gpu, &tile, [None; 4]), 0);
    assert_eq!(drape.sea_bytes(), 0);
    tile.dress(
        &gpu,
        &[(resource, &drape, UvTransform::IDENTITY)],
        Levels::default(),
    );
    assert!(tile.sea_texture().is_none());
}

#[test]
fn a_shore_just_past_the_edge_is_seen_through_the_neighbours_mask() {
    let Some(gpu) = gpu() else { return };
    let id = TileId::from_terrain(5, 3, 7);
    // Deep blue water to the tile's east edge; the tile past it all land.
    let mut tile = prepare(&gpu, &coast(), ORIGIN);
    let mut land = coast();
    land.water = Some(WaterMask::Uniform(WaterMask::LAND));
    let land = prepare(&gpu, &land, ORIGIN);
    let (resource, drape) = drape_of(&gpu, id, true);
    // Without the neighbour the water at the edge is as deep as its colour.
    drape.derive_sea(&gpu, &tile, [None; 4]);
    assert_eq!(drape.sea_lacking(), 0b1111);
    tile.dress(
        &gpu,
        &[(resource, &drape, UvTransform::IDENTITY)],
        Levels::default(),
    );
    let alone = read_back(&gpu, tile.sea_texture().expect("a sea"));
    let at_edge = |bytes: &[u8]| depth_of(texel(bytes, 0.995)[3]);
    assert!(
        at_edge(&alone) > 20.0,
        "deep to the edge, alone: {} m",
        at_edge(&alone)
    );
    // With the east neighbour lent, the shore is a texel past the edge and
    // the sea bed leaves it gently; the other sides are still lacking.
    let east = [None, Some((&land, SeaNeighbour::WHOLE)), None, None];
    let delta = drape.derive_sea(&gpu, &tile, east);
    assert_eq!(
        delta, 0,
        "the same side derived again: nothing more charged"
    );
    assert_eq!(drape.sea_lacking(), 0b1101);
    tile.dress(
        &gpu,
        &[(resource, &drape, UvTransform::IDENTITY)],
        Levels::default(),
    );
    let lent = read_back(&gpu, tile.sea_texture().expect("a sea"));
    assert!(
        at_edge(&lent) > 0.0 && at_edge(&lent) < 3.0,
        "shallow at the edge with the neighbour lent: {} m",
        at_edge(&lent)
    );
    // Well inside, nothing changed.
    assert_eq!(texel(&lent, 0.7), texel(&alone, 0.7));
    // Asked again with the same neighbours, nothing is derived.
    assert_eq!(drape.derive_sea(&gpu, &tile, east), 0);
}

/// The seas derived for the drapes are in the budget's hands: reserved off
/// the drapes' limits beside the host's own reservation, given back when
/// the drape is replaced, evicted, or no sea is drawn — and none is derived
/// while none is.
#[test]
fn the_seas_derived_are_reserved_off_the_drapes() {
    use tuile_core::budget::{Bytes, Class, FrameDeadline};
    use tuile_core::protocol::{ClientMessage, ServerMessage};
    let Some(gpu) = gpu() else { return };
    const STEP: u64 = 8 << 20;
    const SCRATCH: u64 = 3 << 20;
    let id = TileId::from_terrain(5, 3, 7);
    let content = || {
        let texture = painted(&gpu, 256, 256, |_, _| [20, 60, 120, 255]);
        whole_drape(id, 5, texture)
    };
    let r = ResourceId::drape(id, content().layer, content().level);
    let drawn = |generation| {
        let item = support::exact(id);
        support::select(
            vec![support::wearing(item, r, 5, UvTransform::IDENTITY)],
            generation,
        )
    };
    let mut stream = support::Scripted::new([
        support::mesh(id, 1, coast()),
        support::drape(id, 1, content()),
        drawn(1),
    ]);
    let mut pump = tuile_wgpu::ContentPump::new(ORIGIN);
    pump.reserve_seas(Bytes(SCRATCH));
    let mut turn = |pump: &mut tuile_wgpu::ContentPump, message: Option<ServerMessage>| {
        stream.inbox.extend(message);
        for _ in 0..2 {
            pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
            let _ = pump.resolve(&gpu);
        }
        stream
            .sent
            .lock()
            .expect("sent")
            .iter()
            .rev()
            .find_map(|m| match m {
                ClientMessage::Reserve {
                    class: Class::Drape,
                    bytes,
                } => Some(*bytes),
                _ => None,
            })
    };
    assert_eq!(turn(&mut pump, None), Some(SCRATCH + STEP));
    let sea = pump.sea_bytes();
    assert!(sea > 0, "a sea derived");
    let held = pump.gpu_bytes;
    // Replaced in place: the old sea goes with the old drape.
    turn(&mut pump, Some(support::drape(id, 2, content())));
    assert_eq!((pump.sea_bytes(), pump.gpu_bytes), (sea, held));
    // Out of the draw set as the sea is cut: held, so it lets go as well.
    turn(&mut pump, Some(support::select(Vec::new(), 2)));
    pump.set_sea_drawn(&gpu, false);
    let held_tile = pump.prepared(id).expect("held, not drawn");
    assert!(held_tile.sea_texture().is_none());
    pump.set_sea_drawn(&gpu, true);
    turn(&mut pump, Some(drawn(3)));
    assert_eq!((pump.sea_bytes(), pump.gpu_bytes), (sea, held));
    // No sea drawn: none held, none derived, the scratch alone reserved.
    pump.set_sea_drawn(&gpu, false);
    assert_eq!(turn(&mut pump, None), Some(SCRATCH));
    assert_eq!((pump.sea_bytes(), pump.gpu_bytes), (0, held - sea));
    let worn = |pump: &mut tuile_wgpu::ContentPump| {
        let (drawn, _) = pump.resolve(&gpu);
        drawn.exact[0].sea_texture().is_some()
    };
    assert!(!worn(&mut pump));
    pump.set_sea_drawn(&gpu, true);
    assert_eq!(turn(&mut pump, None), Some(SCRATCH + STEP));
    assert!(worn(&mut pump));
    // Evicted: given back.
    let gone = ServerMessage::Evict { resources: vec![r] };
    assert_eq!(turn(&mut pump, Some(gone)), Some(SCRATCH));
    assert_eq!(pump.sea_bytes(), 0);
}

/// **What water adds to a mesh is acknowledged at its estimate**: its mask
/// and the sea of its mask alone, derived at prepare, are what its cost
/// counts, so a watery mesh's acknowledgement is its estimate, give or take
/// the byte a one-texel texture holds.
#[test]
fn a_watery_mesh_is_acknowledged_at_its_estimate() {
    use tuile_core::budget::FrameDeadline;
    use tuile_core::protocol::ClientMessage;
    let Some(gpu) = gpu() else { return };
    let id = TileId::from_terrain(5, 3, 7);
    let dry = DecodedTileContent {
        water: None,
        ..coast()
    };
    let open = DecodedTileContent {
        water: Some(WaterMask::Uniform(WaterMask::WATER)),
        ..coast()
    };
    let mut offsets = Vec::new();
    for content in [dry, coast(), open] {
        let estimate = content.cost_held(true).gpu.0;
        let mut stream = support::Scripted::new([support::mesh(id, 1, content)]);
        let mut pump = tuile_wgpu::ContentPump::new(ORIGIN);
        for _ in 0..3 {
            pump.pump(&mut stream, &gpu, FrameDeadline::UNBOUNDED);
            pump.acknowledge(&mut stream, &gpu);
        }
        let acked = stream
            .sent
            .lock()
            .expect("sent")
            .iter()
            .find_map(|m| match m {
                ClientMessage::Ack { bytes, .. } => Some(*bytes),
                _ => None,
            })
            .expect("acknowledged");
        offsets.push(acked as i64 - estimate as i64);
    }
    // A byte or so: the one-texel textures a mesh binds when it has no
    // mask, or one of a single value, which the estimate leaves out. The
    // sea of the mask alone is 256² or 64² texels of four bytes.
    assert!(offsets.iter().all(|o| o.abs() <= 4), "{offsets:?}");
}
