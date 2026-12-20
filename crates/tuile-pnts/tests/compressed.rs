// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **A compressed point-cloud tile decodes to the points of its uncompressed
//! twin.** Integers (colours, batch ids, integer properties) exactly; a
//! quantized value within half a step of its grid, plus the rounding of the
//! f32 arithmetic the encoder quantized with; a normal within the bound its
//! octahedral grid gives.
//!
//! Two sources of compressed tiles, so that an encoder and a decoder that
//! share a mistake cannot agree on it unseen:
//!
//! - **generated** here by `draco-core`'s own encoder from points this file
//!   writes, sequential and kd-tree, all attributes compressed or only some;
//! - **reference** files written by the standard's reference encoder
//!   (`tests/fixtures/reference`, source and licence in its README), checked
//!   against the plain twins written by the same generator.
//!
//! The same tests run natively (the `test` job) and in WebAssembly under
//! node (the `wasm` job, `wasm-bindgen-test-runner`): the web decodes what
//! the desktop decodes, point for point.

use draco_core::{
    DataType, EncoderBuffer, EncoderOptions, GeometryAttributeType, PointAttribute, PointCloud,
    PointCloudEncoder,
};
use tuile_pnts::compressed::{self, CompressedError, Limits};
use tuile_pnts::{Colours, Normals, Pnts, PntsError};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const POINTS: usize = 500;

/// A cloud the tests can rebuild exactly: positions spread over a 40 m
/// box about an offset, colours, unit normals, a batch of four, a float and
/// an integer property.
struct Cloud {
    positions: Vec<[f32; 3]>,
    rgb: Vec<[u8; 3]>,
    normals: Vec<[f32; 3]>,
    batch: Vec<u8>,
    temperature: Vec<f32>,
    id: Vec<u16>,
}

impl Cloud {
    fn new() -> Self {
        // A small linear congruential sequence: the same points on every
        // target, no dependency.
        let mut state = 0x2545_f491_u32;
        let mut next = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1u32 << 24) as f32
        };
        let mut c = Cloud {
            positions: Vec::new(),
            rgb: Vec::new(),
            normals: Vec::new(),
            batch: Vec::new(),
            temperature: Vec::new(),
            id: Vec::new(),
        };
        for i in 0..POINTS {
            c.positions
                .push([next() * 40.0 - 20.0, next() * 40.0 - 20.0, next() * 10.0]);
            c.rgb.push([
                (next() * 255.0) as u8,
                (next() * 255.0) as u8,
                (next() * 255.0) as u8,
            ]);
            let (a, b) = (next() * std::f32::consts::TAU, next() * 2.0 - 1.0);
            let r = (1.0 - b * b).sqrt();
            c.normals.push([r * a.cos(), r * a.sin(), b]);
            c.batch.push((i % 4) as u8);
            c.temperature.push(next() * 30.0 - 5.0);
            c.id.push((i * 7) as u16);
        }
        c
    }
}

fn floats(values: &[[f32; 3]]) -> Vec<u8> {
    values
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

/// What each compressed attribute is, in the order they are added: their
/// Draco ids are their indices.
#[derive(Clone, Copy, PartialEq)]
enum Squeeze {
    Position,
    Rgb,
    Normal,
    BatchId,
    Temperature,
    Id,
}

const POSITION_BITS: i32 = 14;
const NORMAL_BITS: i32 = 10;
const TEMPERATURE_BITS: i32 = 12;

/// The cloud's `which` attributes, compressed: sequential (`method` 0) or
/// kd-tree (1).
fn encode(cloud: &Cloud, which: &[Squeeze], method: i32) -> Vec<u8> {
    let mut pc = PointCloud::new();
    pc.set_num_points(POINTS);
    let mut options = EncoderOptions::new();
    options.set_encoding_method(method);
    for (id, s) in which.iter().enumerate() {
        let (kind, components, data_type, normalized, bytes, bits) = match s {
            Squeeze::Position => (
                GeometryAttributeType::Position,
                3,
                DataType::Float32,
                false,
                floats(&cloud.positions),
                Some(POSITION_BITS),
            ),
            Squeeze::Rgb => (
                GeometryAttributeType::Color,
                3,
                DataType::Uint8,
                true,
                cloud.rgb.iter().flatten().copied().collect(),
                None,
            ),
            Squeeze::Normal => (
                GeometryAttributeType::Normal,
                3,
                DataType::Float32,
                false,
                floats(&cloud.normals),
                Some(NORMAL_BITS),
            ),
            Squeeze::BatchId => (
                GeometryAttributeType::Generic,
                1,
                DataType::Uint8,
                false,
                cloud.batch.clone(),
                None,
            ),
            Squeeze::Temperature => (
                GeometryAttributeType::Generic,
                1,
                DataType::Float32,
                false,
                cloud
                    .temperature
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect(),
                Some(TEMPERATURE_BITS),
            ),
            Squeeze::Id => (
                GeometryAttributeType::Generic,
                1,
                DataType::Uint16,
                false,
                cloud.id.iter().flat_map(|v| v.to_le_bytes()).collect(),
                None,
            ),
        };
        let mut a = PointAttribute::new();
        a.init(kind, components, data_type, normalized, POINTS);
        a.buffer_mut().write(0, &bytes);
        let at = pc.add_attribute(a);
        assert_eq!(at as usize, id, "ids are the order of addition");
        if let Some(bits) = bits {
            options.set_attribute_int(at, "quantization_bits", bits);
        }
    }
    let mut encoder = PointCloudEncoder::new();
    encoder.set_point_cloud(pc);
    let mut out = EncoderBuffer::new();
    encoder.encode(&options, &mut out).expect("encode");
    out.data().to_vec()
}

/// A pnts tile holding `stream` for the semantics and properties `which`
/// names, and every other attribute of the cloud plain.
fn tile(cloud: &Cloud, which: &[Squeeze], stream: &[u8]) -> Vec<u8> {
    let id_of = |s: Squeeze| which.iter().position(|w| *w == s);
    let mut binary = stream.to_vec();
    let mut plain = |bytes: Vec<u8>| -> usize {
        while !binary.len().is_multiple_of(4) {
            binary.push(0);
        }
        let at = binary.len();
        binary.extend_from_slice(&bytes);
        at
    };
    let mut ft = serde_json::Map::new();
    let mut squeezed = serde_json::Map::new();
    let mut feature = |name: &str, s: Squeeze, bytes: Vec<u8>, extra: serde_json::Value| {
        let mut entry = serde_json::json!({ "byteOffset": 0 });
        match id_of(s) {
            Some(id) => {
                squeezed.insert(name.into(), id.into());
            }
            None => entry["byteOffset"] = plain(bytes).into(),
        }
        if let (Some(e), Some(x)) = (entry.as_object_mut(), extra.as_object()) {
            e.extend(x.clone());
        }
        ft.insert(name.into(), entry);
    };
    feature(
        "POSITION",
        Squeeze::Position,
        floats(&cloud.positions),
        serde_json::json!({}),
    );
    feature(
        "RGB",
        Squeeze::Rgb,
        cloud.rgb.iter().flatten().copied().collect(),
        serde_json::json!({}),
    );
    feature(
        "NORMAL",
        Squeeze::Normal,
        floats(&cloud.normals),
        serde_json::json!({}),
    );
    feature(
        "BATCH_ID",
        Squeeze::BatchId,
        cloud.batch.clone(),
        serde_json::json!({ "componentType": "UNSIGNED_BYTE" }),
    );
    ft.insert("POINTS_LENGTH".into(), POINTS.into());
    ft.insert("BATCH_LENGTH".into(), 4.into());
    if !which.is_empty() {
        ft.insert(
            "extensions".into(),
            serde_json::json!({ "3DTILES_draco_point_compression": {
                "properties": squeezed, "byteOffset": 0, "byteLength": stream.len() } }),
        );
    }
    // The batch table is per batch here (four rows), so its properties stay
    // plain: a compressed property is one value a point.
    let bt = serde_json::json!({ "name": ["a", "b", "c", "d"] });
    tuile_pnts::encode(
        &serde_json::Value::Object(ft).to_string(),
        &binary,
        &bt.to_string(),
        &[],
    )
}

/// A per-point tile (no batches) whose batch table compresses `temperature`
/// and `id`, the feature table only its positions.
fn per_point_tile(stream: &[u8]) -> Vec<u8> {
    let ft = serde_json::json!({
        "POSITION": { "byteOffset": 0 },
        "POINTS_LENGTH": POINTS,
        "extensions": { "3DTILES_draco_point_compression": {
            "properties": { "POSITION": 0 }, "byteOffset": 0, "byteLength": stream.len() } }
    });
    let bt = serde_json::json!({
        "temperature": { "byteOffset": 0, "componentType": "FLOAT", "type": "SCALAR" },
        "id": { "byteOffset": 0, "componentType": "UNSIGNED_SHORT", "type": "SCALAR" },
        "extensions": { "3DTILES_draco_point_compression": {
            "properties": { "temperature": 1, "id": 2 } } }
    });
    tuile_pnts::encode(&ft.to_string(), stream, &bt.to_string(), &[])
}

/// Half a step of a grid of `bits` over `range`, and the rounding of the
/// encoder's f32 arithmetic: three operations (subtract the minimum, scale,
/// round), each off by at most one ulp of the largest magnitude it handles.
fn quantization_bound(bits: i32, range: f64, magnitude: f64) -> f64 {
    let step = range / f64::from((1u32 << bits) - 1);
    step / 2.0 + 3.0 * f64::from(f32::EPSILON) * (magnitude + range)
}

/// An octahedral grid of `bits` per coordinate: each coordinate rounded by
/// half a step s/2, s = 2 / (2^bits − 1), moves the point on the L1 sphere
/// by at most s/2, s/2 and s (the third coordinate takes both); normalising
/// from the L1 sphere (whose points are at least 1/√3 from the centre)
/// stretches a move by at most 2√3. So |n − n'| ≤ 2√3 · √(1.5) · s = 3√2 · s.
fn octahedral_bound(bits: i32) -> f64 {
    let s = 2.0 / f64::from((1u32 << bits) - 1);
    3.0 * std::f64::consts::SQRT_2 * s
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// For each decoded point, the twin's point it is: same colour, nearest
/// position, each twin point taken once. The kd-tree coding reorders the
/// points, so the pairing is by content, not by index.
fn pairs(decoded: &Pnts, twin: &Pnts, max_position: f64) -> Vec<(usize, usize)> {
    let n = decoded.positions.len();
    assert_eq!(n, twin.positions.len(), "as many points as the twin");
    let mut taken = vec![false; n];
    (0..n)
        .map(|i| {
            let p = decoded.positions.get(i).expect("position");
            let c = decoded.colours.rgba8(i);
            let (j, d) = (0..n)
                .filter(|j| !taken[*j] && twin.colours.rgba8(*j) == c)
                .map(|j| (j, distance(p, twin.positions.get(j).expect("twin"))))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .expect("a twin point of the same colour");
            assert!(
                d <= max_position * 3f64.sqrt(),
                "point {i}: {d} m from its twin"
            );
            taken[j] = true;
            (i, j)
        })
        .collect()
}

fn plain_twin(cloud: &Cloud) -> Pnts {
    tuile_pnts::parse(&tile(cloud, &[], &[])).expect("plain twin")
}

fn largest(cloud: &Cloud) -> f64 {
    cloud
        .positions
        .iter()
        .flatten()
        .fold(0.0f64, |m, v| m.max(f64::from(v.abs())))
}

/// Every semantic compressed, sequential: the same points, in the same
/// order, as the plain twin.
#[test]
fn a_sequential_stream_decodes_to_its_twin() {
    let cloud = Cloud::new();
    let which = [
        Squeeze::Position,
        Squeeze::Rgb,
        Squeeze::Normal,
        Squeeze::BatchId,
    ];
    let decoded =
        tuile_pnts::parse(&tile(&cloud, &which, &encode(&cloud, &which, 0))).expect("decoded");
    let twin = plain_twin(&cloud);
    let bound = quantization_bound(POSITION_BITS, 40.0, largest(&cloud));
    for i in 0..POINTS {
        let (p, q) = (
            decoded.positions.get(i).expect("present"),
            twin.positions.get(i).expect("present"),
        );
        for k in 0..3 {
            assert!(
                (p[k] - q[k]).abs() <= bound,
                "point {i}: {p:?} against {q:?}"
            );
        }
        assert_eq!(decoded.colours.rgba8(i), twin.colours.rgba8(i), "point {i}");
        let (n, m) = (
            decoded.normals.get(i).expect("present"),
            twin.normals.get(i).expect("present"),
        );
        let gap = distance(n.map(f64::from), m.map(f64::from));
        assert!(gap <= octahedral_bound(NORMAL_BITS), "normal {i}: {gap}");
    }
    assert_eq!(decoded.batch, twin.batch, "batch ids exactly");
    assert!(
        decoded.unread.is_empty(),
        "the extension is read: {:?}",
        decoded.unread
    );
    assert!(matches!(decoded.positions, tuile_pnts::Positions::Exact(_)));
}

/// Positions and colours compressed by kd-tree, which reorders the points:
/// each decoded point is one of the twin's, within the same bound.
#[test]
fn a_kd_tree_stream_decodes_to_its_twins_points() {
    let cloud = Cloud::new();
    let which = [Squeeze::Position, Squeeze::Rgb];
    let decoded =
        tuile_pnts::parse(&tile(&cloud, &which, &encode(&cloud, &which, 1))).expect("decoded");
    let twin = plain_twin(&cloud);
    let bound = quantization_bound(POSITION_BITS, 40.0, largest(&cloud));
    assert_eq!(pairs(&decoded, &twin, bound).len(), POINTS);
}

/// Some attributes compressed, the others plain beside the stream: each
/// read from where the tile puts it.
#[test]
fn compressed_and_plain_attributes_mix() {
    let cloud = Cloud::new();
    let which = [Squeeze::Position, Squeeze::BatchId];
    let decoded =
        tuile_pnts::parse(&tile(&cloud, &which, &encode(&cloud, &which, 0))).expect("decoded");
    let twin = plain_twin(&cloud);
    assert_eq!(decoded.colours, twin.colours, "plain colours untouched");
    assert_eq!(decoded.normals, twin.normals, "plain normals untouched");
    assert_eq!(decoded.batch, twin.batch);
    assert!(matches!(decoded.colours, Colours::Rgb(_)));
    assert!(matches!(decoded.normals, Normals::Float(_)));
}

/// Batch-table properties compressed in a per-point tile: the integer
/// exactly, the float within its grid.
#[test]
fn compressed_properties_decode_to_their_values() {
    let cloud = Cloud::new();
    let which = [Squeeze::Position, Squeeze::Temperature, Squeeze::Id];
    let decoded = tuile_pnts::parse(&per_point_tile(&encode(&cloud, &which, 0))).expect("decoded");
    let temperature = decoded.property("temperature").expect("temperature");
    let id = decoded.property("id").expect("id");
    let (lo, hi) = cloud
        .temperature
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), t| (lo.min(*t), hi.max(*t)));
    let bound = quantization_bound(
        TEMPERATURE_BITS,
        f64::from(hi - lo),
        f64::from(lo.abs().max(hi.abs())),
    );
    for i in 0..POINTS {
        let t = decoded.value(temperature, i, 0).expect("temperature");
        assert!(
            (t - f64::from(cloud.temperature[i])).abs() <= bound,
            "row {i}"
        );
        assert_eq!(
            decoded.value(id, i, 0),
            Some(f64::from(cloud.id[i])),
            "row {i}"
        );
    }
}

/// Every cut of a stream short of its end is refused by name, never a
/// panic; a cut of the stream inside the tile is the tile's `Truncated`.
#[test]
fn a_truncated_stream_is_refused_by_name() {
    let cloud = Cloud::new();
    let which = [Squeeze::Position, Squeeze::Rgb];
    let stream = encode(&cloud, &which, 0);
    let limits = Limits::of(POINTS as u64, 0, 6);
    let mut truncated = 0;
    for len in 0..stream.len() {
        match compressed::decode(&stream[..len], limits) {
            Err(CompressedError::Truncated(_)) => truncated += 1,
            Err(_) => {}
            // A cut through padding the decoder never reads.
            Ok(d) => assert_eq!(d.points, POINTS),
        }
    }
    assert!(truncated > 0, "short reads are named Truncated");
    // The tile says the stream is longer than its binary body.
    let mut short = tile(&cloud, &which, &stream);
    let at = short.len() - 8;
    short.truncate(at);
    assert!(tuile_pnts::parse(&short).is_err());
}

/// Corrupted bytes are refused by name or decoded to something, never a
/// panic, never an allocation the tile does not state.
#[test]
fn a_corrupted_stream_never_panics() {
    let cloud = Cloud::new();
    let which = [Squeeze::Position, Squeeze::Rgb];
    let stream = encode(&cloud, &which, 0);
    let limits = Limits::of(POINTS as u64, 0, 6);
    for at in (0..stream.len()).step_by(3) {
        let mut bad = stream.clone();
        bad[at] ^= 0x5a;
        if let Ok(d) = compressed::decode(&bad, limits) {
            assert!(d.points as u64 <= limits.points);
        }
    }
}

/// A stream claiming more points than its tile states is refused before
/// anything is allocated for them: the claim is checked against the
/// tile's POINTS_LENGTH, not against what the stream says.
#[test]
fn a_claim_beyond_the_tile_is_refused() {
    let cloud = Cloud::new();
    let which = [Squeeze::Position];
    let stream = encode(&cloud, &which, 0);
    let err = compressed::decode(&stream, Limits::of(POINTS as u64 - 1, 0, 3))
        .expect_err("more points than the tile states");
    assert!(matches!(err, CompressedError::BeyondTheTile(_)), "{err}");
    // And through a tile that says fewer points than its stream holds.
    let mut ft_short = tile(&cloud, &which, &stream);
    let needle = format!("\"POINTS_LENGTH\":{POINTS}");
    let at = ft_short
        .windows(needle.len())
        .position(|w| w == needle.as_bytes())
        .expect("POINTS_LENGTH");
    let fewer = format!(
        "\"POINTS_LENGTH\":{:<width$}",
        POINTS - 1,
        width = POINTS.to_string().len()
    );
    ft_short[at..at + needle.len()].copy_from_slice(fewer.as_bytes());
    let err = tuile_pnts::parse(&ft_short).expect_err("refused");
    assert!(
        matches!(
            err,
            PntsError::Compressed(CompressedError::BeyondTheTile(_))
        ),
        "{err}"
    );
}

// ---- Reference files ------------------------------------------------------

const DRACO: &[u8] = include_bytes!("fixtures/reference/pointCloudDraco.pnts");
const DRACO_PARTIAL: &[u8] = include_bytes!("fixtures/reference/pointCloudDracoPartial.pnts");
const DRACO_BATCHED: &[u8] = include_bytes!("fixtures/reference/pointCloudDracoBatched.pnts");
const NORMALS: &[u8] = include_bytes!("fixtures/reference/pointCloudNormals.pnts");
const BATCHED: &[u8] = include_bytes!("fixtures/reference/pointCloudBatched.pnts");

/// A reference tile's compressed stream and the grids it states: the
/// positions' (bits, range, largest magnitude) and the normals' bits, read
/// with the decoder's transforms left undone.
struct Grids {
    position: (i32, f64, f64),
    normal_bits: Option<i32>,
}

fn grids(pnts: &[u8]) -> Grids {
    use draco_core::attribute_transform::AttributeTransformType;
    let len = |o: usize| u32::from_le_bytes(pnts[o..o + 4].try_into().expect("present")) as usize;
    let (fj, fb) = (len(12), len(16));
    let ft: serde_json::Value = serde_json::from_slice(&pnts[28..28 + fj]).expect("ft");
    let ext = &ft["extensions"]["3DTILES_draco_point_compression"];
    let off = 28 + fj + ext["byteOffset"].as_u64().expect("present") as usize;
    let stream = &pnts[off..off + ext["byteLength"].as_u64().expect("present") as usize];
    assert!(off + stream.len() <= 28 + fj + fb);
    let mut mesh = draco_core::Mesh::new();
    let mut decoder = draco_core::MeshDecoder::new();
    decoder.set_skip_attribute_transform(GeometryAttributeType::Position);
    decoder.set_skip_attribute_transform(GeometryAttributeType::Normal);
    decoder
        .decode(&mut draco_core::DecoderBuffer::new(stream), &mut mesh)
        .expect("reference stream");
    let mut out = Grids {
        position: (0, 0.0, 0.0),
        normal_bits: None,
    };
    for i in 0..mesh.num_attributes() {
        let a = mesh.attribute(i);
        let Some(t) = a.attribute_transform_data() else {
            continue;
        };
        let bits = t.get_parameter_value::<i32>(0).expect("bits");
        match (a.attribute_type(), t.transform_type()) {
            (GeometryAttributeType::Position, AttributeTransformType::QuantizationTransform) => {
                let min: Vec<f64> = (0..3)
                    .map(|c| f64::from(t.get_parameter_value::<f32>(4 + 4 * c).expect("present")))
                    .collect();
                let range = f64::from(t.get_parameter_value::<f32>(16).expect("present"));
                let magnitude = min.iter().fold(0.0f64, |m, v| m.max(v.abs())) + range;
                out.position = (bits, range, magnitude);
            }
            (GeometryAttributeType::Normal, AttributeTransformType::OctahedronTransform) => {
                out.normal_bits = Some(bits);
            }
            _ => {}
        }
    }
    out
}

fn reference_pairs(decoded: &Pnts, twin: &Pnts, g: &Grids) -> Vec<(usize, usize)> {
    let (bits, range, magnitude) = g.position;
    let bound = quantization_bound(bits, range, magnitude);
    // Pair by position alone: the twin may have no colour.
    let n = decoded.positions.len();
    assert_eq!(n, twin.positions.len());
    let mut taken = vec![false; n];
    (0..n)
        .map(|i| {
            let p = decoded.positions.get(i).expect("present");
            let (j, d) = (0..n)
                .filter(|j| !taken[*j])
                .map(|j| (j, distance(p, twin.positions.get(j).expect("present"))))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .expect("present");
            assert!(d <= bound * 3f64.sqrt(), "point {i}: {d} m from its twin");
            taken[j] = true;
            (i, j)
        })
        .collect()
}

/// The reference encoder's tile with position, colour and normal
/// compressed decodes to its plain twin's points.
#[test]
fn the_reference_compressed_tile_decodes_to_its_twin() {
    let decoded = tuile_pnts::parse(DRACO).expect("reference tile");
    let twin = tuile_pnts::parse(NORMALS).expect("twin");
    let g = grids(DRACO);
    let bound = octahedral_bound(g.normal_bits.expect("normals on a grid"));
    for (i, j) in reference_pairs(&decoded, &twin, &g) {
        assert_eq!(decoded.colours.rgba8(i), twin.colours.rgba8(j), "point {i}");
        let gap = distance(
            decoded.normals.get(i).expect("present").map(f64::from),
            twin.normals.get(j).expect("present").map(f64::from),
        );
        assert!(gap <= bound, "normal {i}: {gap}");
    }
    assert_eq!(decoded.rtc_center, twin.rtc_center);
    // Its batch table compresses three per-point properties.
    for name in ["temperature", "secondaryColor", "id"] {
        let p = decoded.property(name).expect(name);
        assert_eq!(
            p.column.components(),
            if name == "secondaryColor" { 3 } else { 1 }
        );
        assert!(
            decoded.value(p, 999, 0).is_some(),
            "{name}: a value per point"
        );
    }
}

/// Positions compressed, colours and normals plain beside them: the plain
/// ones are the twin's byte for byte, and each decoded position is the
/// twin's at the same index (a partial stream keeps the points' order, or
/// the plain attributes would not line up).
#[test]
fn the_reference_partial_tile_keeps_the_points_order() {
    let decoded = tuile_pnts::parse(DRACO_PARTIAL).expect("reference tile");
    let twin = tuile_pnts::parse(NORMALS).expect("twin");
    assert_eq!(decoded.colours, twin.colours);
    assert_eq!(decoded.normals, twin.normals);
    let (bits, range, magnitude) = grids(DRACO_PARTIAL).position;
    let bound = quantization_bound(bits, range, magnitude);
    for i in 0..decoded.positions.len() {
        let (p, q) = (
            decoded.positions.get(i).expect("present"),
            twin.positions.get(i).expect("present"),
        );
        for k in 0..3 {
            assert!(
                (p[k] - q[k]).abs() <= bound,
                "point {i}: {p:?} against {q:?}"
            );
        }
    }
}

/// Batch ids compressed by the reference encoder: each point keeps its
/// twin's batch exactly.
#[test]
fn the_reference_batched_tile_keeps_its_batches() {
    let decoded = tuile_pnts::parse(DRACO_BATCHED).expect("reference tile");
    let twin = tuile_pnts::parse(BATCHED).expect("twin");
    let g = grids(DRACO_BATCHED);
    let (ids, twin_ids) = (
        &decoded.batch.as_ref().expect("batched").ids,
        &twin.batch.as_ref().expect("twin batched").ids,
    );
    for (i, j) in reference_pairs(&decoded, &twin, &g) {
        assert_eq!(ids[i], twin_ids[j], "point {i}'s batch");
    }
    assert_eq!(
        decoded.properties, twin.properties,
        "the batch table, plain"
    );
}
