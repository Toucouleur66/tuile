// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Every fixture is written here from the formats' descriptions: a pnts
//! tile through `tuile_pnts::encode`, a glb chunk by chunk. No file of
//! anyone's is read.

use super::*;
use crate::content::{decode, ContentHints, DecodedTileContent};
use glam::dvec3;

fn hints(world: DMat4, origin: DVec3, geometric_error: f64) -> ContentHints {
    ContentHints {
        world_transform: world,
        origin_ecef: origin,
        geometric_error,
    }
}

fn f32s(body: &mut Vec<u8>, v: &[f32]) -> usize {
    let at = body.len();
    for x in v {
        body.extend_from_slice(&x.to_le_bytes());
    }
    at
}

fn local(p: [f32; 3]) -> DVec3 {
    DVec3::from_array(p.map(f64::from))
}

/// An ECEF position, millions of metres from the centre, stated as an RTC
/// centre and a tile transform: the decoded point is where they put it, to
/// the millimetre — composed in f64, rebased, then cast.
#[test]
fn a_pnts_tile_lands_where_its_rtc_centre_and_transform_put_it() {
    let rtc = dvec3(
        4_624_583.441_704_027,
        116_507.929_162_296,
        4_376_484.187_169_384,
    );
    let shift = dvec3(0.25, -0.5, 1.0);
    let mut body = Vec::new();
    let pos = f32s(&mut body, &[1.0, 2.0, 3.0, -1.0, 0.0, 0.5]);
    let normal = f32s(&mut body, &[0.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
    let rgb = body.len();
    body.extend_from_slice(&[10, 20, 30, 40, 50, 60]);
    let tile = tuile_pnts::encode(
        &format!(
            r#"{{"POINTS_LENGTH":2,"POSITION":{{"byteOffset":{pos}}},"NORMAL":{{"byteOffset":{normal}}},
                "RGB":{{"byteOffset":{rgb}}},"RTC_CENTER":[{},{},{}]}}"#,
            rtc.x, rtc.y, rtc.z
        ),
        &body,
        "",
        &[],
    );
    // A quarter turn about Z, then a shift: the tile's transform.
    let world =
        DMat4::from_translation(shift) * DMat4::from_rotation_z(std::f64::consts::FRAC_PI_2);
    // The tile's local origin is near the tile, as a loader places it (its
    // bounding volume's centre in ECEF): the quarter turn carries the tile
    // across the globe, so an origin taken before the turn would leave the
    // points millions of metres from it, beyond what an f32 offset holds.
    let origin = world.transform_point3(rtc).round();
    let content = decode(&tile, &hints(world, origin, 2.0)).expect("decode");
    assert!(content.meshes.is_empty());
    assert_eq!(content.local_origin_ecef, origin);
    let points = &content.points[0];
    assert_eq!(points.len(), 2);
    for (i, stated) in [dvec3(1.0, 2.0, 3.0), dvec3(-1.0, 0.0, 0.5)]
        .into_iter()
        .enumerate()
    {
        let expected = world.transform_point3(rtc + stated) - origin;
        let got = local(points.positions[i]);
        assert!(
            (got - expected).length() < 1e-3,
            "point {i}: {got:?} for {expected:?}"
        );
        // Back in ECEF, in f64: the point lands within a millimetre of where
        // the RTC centre and the transform put it, at planetary magnitude.
        let landed = origin + got;
        let stated_world = world.transform_point3(rtc + stated);
        assert!(stated_world.length() > 6.0e6, "a point at ECEF magnitude");
        assert!(
            (landed - stated_world).length() < 1e-3,
            "point {i} landed at {landed:?} for {stated_world:?}"
        );
    }
    let normals = points.normals.as_ref().expect("normals");
    assert!((local(normals[0]) - dvec3(0.0, 0.0, 1.0)).length() < 1e-6);
    assert!(
        (local(normals[1]) - dvec3(0.0, 1.0, 0.0)).length() < 1e-6,
        "turned with the tile"
    );
    assert_eq!(
        points.colours,
        Some(vec![[10, 20, 30, 255], [40, 50, 60, 255]])
    );
    assert!(!points.translucent);
    assert_eq!(points.spacing, 2.0, "the tile's geometric error");
}

/// A quantized volume offset in ECEF keeps its millimetres: it is decoded
/// in f64 and only the rebased remainder is an f32.
#[test]
fn quantized_ecef_positions_keep_the_millimetre() {
    let offset = dvec3(6_378_137.0, 12_345.678_9, -1_000.123_4);
    let mut body = Vec::new();
    for q in [0u16, 0, 0, 65535, 32768, 1] {
        body.extend_from_slice(&q.to_le_bytes());
    }
    let tile = tuile_pnts::encode(
        &format!(
            r#"{{"POINTS_LENGTH":2,"POSITION_QUANTIZED":{{"byteOffset":0}},
                "QUANTIZED_VOLUME_OFFSET":[{},{},{}],"QUANTIZED_VOLUME_SCALE":[100,100,100]}}"#,
            offset.x, offset.y, offset.z
        ),
        &body,
        "",
        &[],
    );
    let origin = offset + dvec3(50.0, 50.0, 0.0);
    let content = decode(&tile, &hints(DMat4::IDENTITY, origin, 0.0)).expect("decode");
    let p = &content.points[0];
    let far = offset + dvec3(100.0, 100.0 * 32768.0 / 65535.0, 100.0 / 65535.0) - origin;
    assert!((local(p.positions[0]) - (offset - origin)).length() < 1e-3);
    assert!((local(p.positions[1]) - far).length() < 1e-3);
    assert!(p.colours.is_none(), "no colour stated");
}

/// Batched points carry their batch's properties as per-point typed
/// columns; a JSON column of numbers is carried as f64, one of strings is
/// left out.
#[test]
fn batch_table_properties_become_per_point_columns() {
    let mut body = Vec::new();
    let pos = f32s(&mut body, &[0.0; 9]);
    let ids = body.len();
    body.extend_from_slice(&[1, 0, 1]);
    let mut bt = Vec::new();
    let height = f32s(&mut bt, &[10.0, 20.0]);
    let tile = tuile_pnts::encode(
        &format!(
            r#"{{"POINTS_LENGTH":3,"POSITION":{{"byteOffset":{pos}}},
                "BATCH_ID":{{"byteOffset":{ids},"componentType":"UNSIGNED_BYTE"}},"BATCH_LENGTH":2}}"#
        ),
        &body,
        &format!(
            r#"{{"height":{{"byteOffset":{height},"componentType":"FLOAT","type":"SCALAR"}},
                "rank":[3,4],"name":["a","b"]}}"#
        ),
        &bt,
    );
    let content = decode(&tile, &hints(DMat4::IDENTITY, DVec3::ZERO, 0.0)).expect("decode");
    let p = &content.points[0];
    assert_eq!(p.columns.len(), 2, "the string column is left out");
    let height = p.column("height").expect("height");
    assert_eq!(height.values, Values::F32(vec![20.0, 10.0, 20.0]));
    let rank = p.column("rank").expect("rank");
    assert_eq!(rank.values, Values::F64(vec![4.0, 3.0, 4.0]));
    assert_eq!(rank.range(), Some([3.0, 4.0]));
}

/// A tile whose compressed stream is broken is an error naming the
/// stream, never an empty cloud.
#[test]
fn a_broken_compressed_tile_is_an_error() {
    let tile = tuile_pnts::encode(
        r#"{"POINTS_LENGTH":1,"POSITION":{"byteOffset":0},
            "extensions":{"3DTILES_draco_point_compression":{"properties":{"POSITION":0},"byteOffset":0,"byteLength":4}}}"#,
        &[0; 12],
        "",
        &[],
    );
    let err = decode(&tile, &hints(DMat4::IDENTITY, DVec3::ZERO, 0.0)).expect_err("refused");
    assert!(err.to_string().contains("compressed"), "{err}");
}

/// A compressed tile written by the standard's reference encoder decodes
/// to a cloud like any other: its points rebased, its colours, normals and
/// compressed per-point properties carried, its decoded bytes the cloud's.
#[test]
fn a_compressed_tile_decodes_to_a_cloud() {
    let tile = include_bytes!("../../tuile-pnts/tests/fixtures/reference/pointCloudDraco.pnts");
    let content = decode(tile, &hints(DMat4::IDENTITY, DVec3::ZERO, 0.0)).expect("decode");
    let p = &content.points[0];
    assert_eq!(p.len(), 1000);
    assert_eq!(p.colours.as_ref().map(Vec::len), Some(1000));
    assert_eq!(p.normals.as_ref().map(Vec::len), Some(1000));
    for name in ["temperature", "secondaryColor", "id"] {
        assert!(p.column(name).is_some(), "{name} carried");
    }
    assert!(p.byte_size() > 1000 * 12);
}

/// A glb of `json` with `bin` as its binary chunk.
fn glb(json: &serde_json::Value, bin: &[u8]) -> Vec<u8> {
    let mut json_bytes = serde_json::to_vec(json).expect("json");
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut bin = bin.to_vec();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

/// Two points as a glTF POINTS primitive: positions quantized to
/// normalized int16 (`KHR_mesh_quantization`) in a node that scales them
/// back, colours as normalized uint8, a custom `_INTENSITY` attribute, and
/// `primitive` merged over the primitive.
fn points_glb(primitive: serde_json::Value, view_extensions: serde_json::Value) -> Vec<u8> {
    let mut bin = Vec::new();
    // Positions: (32767, 0, 0) and (0, 32767, −32767), VEC3 int16, padded
    // to a stride of 8 as quantized attributes are.
    for v in [[32767i16, 0, 0, 0], [0, 32767, -32767, 0]] {
        for c in v {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let colours = bin.len();
    bin.extend_from_slice(&[255, 0, 0, 255, 0, 128, 255, 0]);
    let intensity = bin.len();
    for v in [100u16, 300] {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let mut prim = serde_json::json!({
        "mode": 0,
        "attributes": { "POSITION": 0, "COLOR_0": 1, "_INTENSITY": 2 }
    });
    if let (Some(p), Some(extra)) = (prim.as_object_mut(), primitive.as_object()) {
        p.extend(extra.clone());
    }
    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["KHR_mesh_quantization"],
        "extensionsRequired": ["KHR_mesh_quantization"],
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "scale": [4.0, 4.0, 4.0] }],
        "meshes": [{ "primitives": [prim] }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 16, "byteStride": 8, "extensions": view_extensions },
            { "buffer": 0, "byteOffset": colours, "byteLength": 8 },
            { "buffer": 0, "byteOffset": intensity, "byteLength": 4 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5122, "normalized": true, "count": 2, "type": "VEC3" },
            { "bufferView": 1, "componentType": 5121, "normalized": true, "count": 2, "type": "VEC4" },
            { "bufferView": 2, "componentType": 5123, "count": 2, "type": "SCALAR" }
        ]
    });
    glb(&json, &bin)
}

/// A glTF POINTS primitive is a point cloud: positions dequantized,
/// scaled by their node, turned Y-up to Z-up; colours linear in the glTF,
/// carried sRGB-encoded; its custom attribute a typed column.
#[test]
fn a_gltf_points_primitive_is_a_point_cloud() {
    let content = decode(
        &points_glb(serde_json::json!({}), serde_json::json!({})),
        &hints(DMat4::IDENTITY, DVec3::ZERO, 0.0),
    )
    .expect("decode");
    assert!(content.meshes.is_empty());
    let p = &content.points[0];
    // (4, 0, 0) stays; (0, 4, −4) Y-up becomes (0, 4, 4) Z-up.
    assert!((local(p.positions[0]) - dvec3(4.0, 0.0, 0.0)).length() < 1e-5);
    assert!(
        (local(p.positions[1]) - dvec3(0.0, 4.0, 4.0)).length() < 1e-5,
        "{:?}",
        p.positions[1]
    );
    let colours = p.colours.as_ref().expect("colours");
    assert_eq!(colours[0], [255, 0, 0, 255]);
    // Linear 128/255 is sRGB 188.
    assert_eq!(colours[1], [0, 188, 255, 0]);
    assert!(p.translucent, "a COLOR_0 of four components");
    let intensity = p.column("_INTENSITY").expect("custom attribute");
    assert_eq!(intensity.values, Values::U16(vec![100, 300]));
    assert_eq!(intensity.components, 1);
}

/// A compressed point primitive is refused by its extension's name,
/// whether the compression sits on the primitive or on a buffer view.
#[test]
fn compressed_gltf_points_are_refused_by_name() {
    let draco = points_glb(
        serde_json::json!({ "extensions": { "KHR_draco_mesh_compression": { "bufferView": 0, "attributes": {} } } }),
        serde_json::json!({}),
    );
    let err = decode(&draco, &hints(DMat4::IDENTITY, DVec3::ZERO, 0.0)).expect_err("refused");
    assert!(
        err.to_string().contains("KHR_draco_mesh_compression"),
        "{err}"
    );
    let meshopt = points_glb(
        serde_json::json!({}),
        serde_json::json!({ "EXT_meshopt_compression": { "buffer": 0, "byteLength": 16, "byteStride": 8, "count": 2, "mode": "ATTRIBUTES" } }),
    );
    let err = decode(&meshopt, &hints(DMat4::IDENTITY, DVec3::ZERO, 0.0)).expect_err("refused");
    assert!(err.to_string().contains("EXT_meshopt_compression"), "{err}");
}

#[test]
fn spacing_is_the_geometric_error_else_the_points_own() {
    assert_eq!(spacing_of(3.5, &[[0.0; 3]]), 3.5);
    // Eight points in a 2 m cube: one cubic metre each.
    let cube: Vec<[f32; 3]> = (0..8)
        .map(|i| {
            [
                (i & 1) as f32 * 2.0,
                ((i >> 1) & 1) as f32 * 2.0,
                ((i >> 2) & 1) as f32 * 2.0,
            ]
        })
        .collect();
    assert!((spacing_of(0.0, &cube) - 1.0).abs() < 1e-6);
    // Four points over a flat 4 m square: four square metres each.
    let flat = [
        [0.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [0.0, 4.0, 0.0],
        [4.0, 4.0, 0.0],
    ];
    assert!((spacing_of(0.0, &flat) - 2.0).abs() < 1e-6);
    assert_eq!(spacing_of(0.0, &[[1.0, 2.0, 3.0]]), 0.0);
    assert_eq!(spacing_of(0.0, &[]), 0.0);
}

fn cloud() -> DecodedPoints {
    DecodedPoints {
        positions: vec![[0.0; 3]; 3],
        colours: None,
        normals: None,
        columns: vec![PointColumn {
            name: Arc::from("Intensity"),
            components: 1,
            values: Values::U16(vec![0, 50, 100]),
        }],
        spacing: 1.0,
        translucent: false,
    }
}

#[test]
fn points_are_coloured_as_stated_or_by_a_property() {
    let c = cloud();
    assert_eq!(
        c.colours_by(&PointColour::Stated),
        vec![[255; 4]; 3],
        "white where none is stated"
    );
    let by = |range| PointColour::Property {
        name: Arc::from("Intensity"),
        range,
    };
    assert_eq!(
        c.colours_by(&by(None)),
        vec![[0, 0, 0, 255], [128, 128, 128, 255], [255, 255, 255, 255]],
        "across the column's own range"
    );
    assert_eq!(
        c.colours_by(&by(Some([50.0, 150.0]))),
        vec![[0, 0, 0, 255], [0, 0, 0, 255], [128, 128, 128, 255]],
        "across the range stated, clamped"
    );
    let missing = PointColour::Property {
        name: Arc::from("nope"),
        range: None,
    };
    assert_eq!(
        c.colours_by(&missing),
        vec![[255; 4]; 3],
        "no point dropped"
    );
}

/// A point cloud is charged its vertex buffer and its uniform beside the
/// tile's, never a CPU copy; its decoded copy counts every column.
#[test]
fn a_point_cloud_is_charged_what_it_uploads() {
    let content = DecodedTileContent::of_points(cloud(), DVec3::ZERO);
    let bare = DecodedTileContent {
        points: Vec::new(),
        ..content.clone()
    };
    let points = crate::budget::cost::points_cost(3, POINT_STRIDE);
    assert_eq!(content.cost_held(false), bare.cost_held(false).plus(points));
    assert_eq!(content.cost_held(true), bare.cost_held(true).plus(points));
    assert_eq!(content.byte_size(), 3 * 12 + 3 * 2);
}
