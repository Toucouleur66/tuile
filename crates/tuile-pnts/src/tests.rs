// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Every fixture is written here, byte by byte, from the format's own
//! description: no file of anyone's is read.

use super::*;

/// A binary body, written a value at a time.
#[derive(Default)]
struct Body(Vec<u8>);

impl Body {
    fn at(&self) -> usize {
        self.0.len()
    }
    fn f32s(&mut self, v: &[f32]) -> usize {
        let at = self.at();
        for x in v {
            self.0.extend_from_slice(&x.to_le_bytes());
        }
        at
    }
    fn u16s(&mut self, v: &[u16]) -> usize {
        let at = self.at();
        for x in v {
            self.0.extend_from_slice(&x.to_le_bytes());
        }
        at
    }
    fn u8s(&mut self, v: &[u8]) -> usize {
        let at = self.at();
        self.0.extend_from_slice(v);
        at
    }
    /// Pads to `n` bytes, as the format asks of a component's offset.
    fn align(&mut self, n: usize) {
        while !self.0.len().is_multiple_of(n) {
            self.0.push(0);
        }
    }
}

#[test]
fn float_positions_and_rgb_round_trip() {
    let mut b = Body::default();
    let pos = b.f32s(&[0.0, 0.0, 0.0, 1.5, -2.0, 3.25]);
    let rgb = b.u8s(&[255, 0, 0, 0, 128, 255]);
    let bytes = encode(
        &format!(
            r#"{{"POINTS_LENGTH":2,"POSITION":{{"byteOffset":{pos}}},"RGB":{{"byteOffset":{rgb}}}}}"#
        ),
        &b.0,
        "",
        &[],
    );
    let p = parse(&bytes).expect("parse");
    assert_eq!(p.points_length, 2);
    assert_eq!(p.positions.len(), 2);
    assert_eq!(p.positions.get(1), Some([1.5, -2.0, 3.25]));
    assert_eq!(p.positions.get(2), None);
    assert_eq!(p.colours.rgba8(0), Some([255, 0, 0, 255]));
    assert_eq!(p.colours.rgba8(1), Some([0, 128, 255, 255]));
    assert!(!p.colours.translucent());
    assert_eq!(p.normals, Normals::None);
    assert_eq!(p.rtc_center, None);
    assert!(p.batch.is_none() && p.properties.is_empty() && p.unread.is_empty());
}

/// A quantized position is `offset + q × scale / 65535`, in f64: an offset
/// of the Earth's radius keeps its millimetres.
#[test]
fn quantized_positions_decode_in_f64() {
    let mut b = Body::default();
    let q = b.u16s(&[0, 0, 0, 65535, 65535, 65535, 32768, 0, 65535]);
    let offset = [6_378_137.123_4, -1_234_567.891_2, 42.5];
    let scale = [10.0, 20.0, 30.0];
    let bytes = encode(
        &format!(
            r#"{{"POINTS_LENGTH":3,"POSITION_QUANTIZED":{{"byteOffset":{q}}},
                "QUANTIZED_VOLUME_OFFSET":[{},{},{}],"QUANTIZED_VOLUME_SCALE":[10,20,30]}}"#,
            offset[0], offset[1], offset[2]
        ),
        &b.0,
        "",
        &[],
    );
    let p = parse(&bytes).expect("parse");
    // The JSON's decimals are read to within an ulp: a nanometre here.
    let near = |a: f64, b: f64| (a - b).abs() < 1e-8;
    let origin = p.positions.get(0).expect("point 0");
    assert!((0..3).all(|k| near(origin[k], offset[k])), "{origin:?}");
    let far = p.positions.get(1).expect("point 1");
    for k in 0..3 {
        assert!(near(far[k], offset[k] + scale[k]), "{far:?}");
    }
    let mid = p.positions.get(2).expect("point 2");
    assert!(near(mid[0], offset[0] + 10.0 * 32768.0 / 65535.0));
    assert!(near(mid[1], offset[1]));
}

/// Both position semantics: the float one wins, being the more precise.
#[test]
fn float_positions_win_over_quantized() {
    let mut b = Body::default();
    let pos = b.f32s(&[7.0, 8.0, 9.0]);
    let q = b.u16s(&[1, 2, 3]);
    let bytes = encode(
        &format!(
            r#"{{"POINTS_LENGTH":1,"POSITION":{{"byteOffset":{pos}}},
                "POSITION_QUANTIZED":{{"byteOffset":{q}}},
                "QUANTIZED_VOLUME_OFFSET":[0,0,0],"QUANTIZED_VOLUME_SCALE":[1,1,1]}}"#
        ),
        &b.0,
        "",
        &[],
    );
    assert_eq!(
        parse(&bytes).expect("parse").positions.get(0),
        Some([7.0, 8.0, 9.0])
    );
}

#[test]
fn rtc_centre_inline_and_in_the_binary_body() {
    let mut b = Body::default();
    let pos = b.f32s(&[0.0, 0.0, 0.0]);
    let inline = encode(
        &format!(
            r#"{{"POINTS_LENGTH":1,"POSITION":{{"byteOffset":{pos}}},"RTC_CENTER":[1215012.8828876738,-4736313.051199594,4081605.22126042]}}"#
        ),
        &b.0,
        "",
        &[],
    );
    let centre = parse(&inline)
        .expect("inline")
        .rtc_center
        .expect("a centre");
    let stated = [1215012.8828876738, -4736313.051199594, 4081605.22126042];
    // Inline, the JSON's decimals in f64: to within an ulp, never an f32's
    // half metre.
    assert!(
        (0..3).all(|k| (centre[k] - stated[k]).abs() < 1e-8),
        "{centre:?}"
    );
    let centre = b.f32s(&[1.0, 2.0, 3.0]);
    let binary = encode(
        &format!(
            r#"{{"POINTS_LENGTH":1,"POSITION":{{"byteOffset":{pos}}},"RTC_CENTER":{{"byteOffset":{centre}}}}}"#
        ),
        &b.0,
        "",
        &[],
    );
    assert_eq!(
        parse(&binary).expect("binary").rtc_center,
        Some([1.0, 2.0, 3.0])
    );
}

fn one_point_with(extra: &str, body: &mut Body) -> Vec<u8> {
    let pos = body.f32s(&[0.0, 0.0, 0.0]);
    encode(
        &format!(r#"{{"POINTS_LENGTH":1,"POSITION":{{"byteOffset":{pos}}}{extra}}}"#),
        &body.0,
        "",
        &[],
    )
}

#[test]
fn rgba_rgb565_and_constant_colours() {
    let mut b = Body::default();
    let at = b.u8s(&[10, 20, 30, 40]);
    let p = parse(&one_point_with(
        &format!(r#","RGBA":{{"byteOffset":{at}}}"#),
        &mut b,
    ))
    .expect("rgba");
    assert_eq!(p.colours.rgba8(0), Some([10, 20, 30, 40]));
    assert!(p.colours.translucent());

    let mut b = Body::default();
    b.align(2);
    let at = b.u16s(&[0xf800]);
    let p = parse(&one_point_with(
        &format!(r#","RGB565":{{"byteOffset":{at}}}"#),
        &mut b,
    ))
    .expect("rgb565");
    assert_eq!(p.colours.rgba8(0), Some([255, 0, 0, 255]));
    assert_eq!(rgb565_to_rgb8(0x07e0), [0, 255, 0]);
    assert_eq!(rgb565_to_rgb8(0x001f), [0, 0, 255]);
    assert_eq!(rgb565_to_rgb8(0xffff), [255, 255, 255]);
    assert_eq!(rgb565_to_rgb8(0), [0, 0, 0]);

    let mut b = Body::default();
    let p = parse(&one_point_with(r#","CONSTANT_RGBA":[1,2,3,4]"#, &mut b)).expect("constant");
    assert_eq!(p.colours, Colours::Constant([1, 2, 3, 4]));
    assert_eq!(p.colours.rgba8(0), Some([1, 2, 3, 4]));
}

/// RGBA, RGB, RGB565, then the constant: the specification's precedence.
#[test]
fn colour_precedence_is_the_specifications() {
    let mut b = Body::default();
    let rgba = b.u8s(&[1, 1, 1, 1]);
    let rgb = b.u8s(&[2, 2, 2]);
    let extra = format!(
        r#","RGB":{{"byteOffset":{rgb}}},"RGBA":{{"byteOffset":{rgba}}},"CONSTANT_RGBA":[3,3,3,3]"#
    );
    let p = parse(&one_point_with(&extra, &mut b)).expect("parse");
    assert_eq!(p.colours.rgba8(0), Some([1, 1, 1, 1]));

    let mut b = Body::default();
    let rgb = b.u8s(&[2, 2, 2]);
    let extra = format!(r#","RGB":{{"byteOffset":{rgb}}},"CONSTANT_RGBA":[3,3,3,3]"#);
    let p = parse(&one_point_with(&extra, &mut b)).expect("parse");
    assert_eq!(p.colours.rgba8(0), Some([2, 2, 2, 255]));
}

#[test]
fn plain_and_oct_encoded_normals() {
    let mut b = Body::default();
    let at = b.f32s(&[0.0, 1.0, 0.0]);
    let p = parse(&one_point_with(
        &format!(r#","NORMAL":{{"byteOffset":{at}}}"#),
        &mut b,
    ))
    .expect("normal");
    assert_eq!(p.normals.get(0), Some([0.0, 1.0, 0.0]));

    // The corners of the octahedron's lower half fold onto −Z exactly.
    assert_eq!(oct16p_decode([0, 0]), [0.0, 0.0, -1.0]);
    assert_eq!(oct16p_decode([255, 255]), [0.0, 0.0, -1.0]);
    // ±X and ±Y sit at the middle of the square's edges.
    for (encoded, expected) in [
        ([255u8, 128u8], [1.0f32, 0.0, 0.0]),
        ([0, 128], [-1.0, 0.0, 0.0]),
        ([128, 255], [0.0, 1.0, 0.0]),
        ([128, 128], [0.0, 0.0, 1.0]),
    ] {
        let n = oct16p_decode(encoded);
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        assert!((length - 1.0).abs() < 1e-6, "unit: {n:?}");
        for k in 0..3 {
            // One step of eight bits off the centre: under a hundredth.
            assert!((n[k] - expected[k]).abs() < 0.01, "{encoded:?} → {n:?}");
        }
    }

    let mut b = Body::default();
    let f = b.f32s(&[1.0, 0.0, 0.0]);
    let o = b.u8s(&[0, 0]);
    let extra = format!(r#","NORMAL_OCT16P":{{"byteOffset":{o}}},"NORMAL":{{"byteOffset":{f}}}"#);
    let p = parse(&one_point_with(&extra, &mut b)).expect("both");
    assert_eq!(
        p.normals.get(0),
        Some([1.0, 0.0, 0.0]),
        "the plain one wins"
    );
}

/// Batched points read the batch table by their batch; binary columns of
/// any component type and width, and JSON columns, are kept as typed.
#[test]
fn batch_ids_and_properties_as_typed_columns() {
    let mut b = Body::default();
    let pos = b.f32s(&[0.0; 9]);
    let ids = b.u8s(&[1, 0, 1]);
    let bytes_ft = format!(
        r#"{{"POINTS_LENGTH":3,"POSITION":{{"byteOffset":{pos}}},
            "BATCH_ID":{{"byteOffset":{ids},"componentType":"UNSIGNED_BYTE"}},"BATCH_LENGTH":2}}"#
    );
    let mut bt = Body::default();
    let height = bt.f32s(&[10.0, 20.0]);
    bt.align(2);
    let rgb = bt.u16s(&[1, 2, 3, 4, 5, 6]);
    let bytes_bt = format!(
        r#"{{"height":{{"byteOffset":{height},"componentType":"FLOAT","type":"SCALAR"}},
            "triple":{{"byteOffset":{rgb},"componentType":"UNSIGNED_SHORT","type":"VEC3"}},
            "name":["roof","wall"],"pair":[[1,2],[3,4]],"lit":[true,false],
            "extensions":{{"3DTILES_batch_table_hierarchy":{{}}}}}}"#
    );
    let p = parse(&encode(&bytes_ft, &b.0, &bytes_bt, &bt.0)).expect("parse");
    let batch = p.batch.as_ref().expect("batched");
    assert_eq!(batch.ids, vec![1, 0, 1]);
    assert_eq!(batch.length, 2);
    assert_eq!(p.properties.len(), 5, "extensions is no property");
    assert_eq!(p.unread, vec!["3DTILES_batch_table_hierarchy".to_owned()]);

    let height = p.property("height").expect("height");
    assert!(
        matches!(&height.column, Column::Binary { components: 1, values: Values::F32(v) } if v == &[10.0, 20.0])
    );
    assert_eq!(p.value(height, 0, 0), Some(20.0), "point 0 is in batch 1");
    assert_eq!(p.value(height, 1, 0), Some(10.0));

    let triple = p.property("triple").expect("triple");
    assert_eq!(triple.column.components(), 3);
    assert_eq!(p.value(triple, 0, 2), Some(6.0));
    assert_eq!(p.value(triple, 1, 1), Some(2.0));
    assert_eq!(p.value(triple, 1, 3), None, "past the row's width");

    let name = p.property("name").expect("name");
    assert_eq!(p.value(name, 0, 0), None, "a string is no number");
    assert!(matches!(&name.column, Column::Json(rows) if rows[1] == "wall"));
    let pair = p.property("pair").expect("pair");
    assert_eq!(pair.column.components(), 2);
    assert_eq!(p.value(pair, 0, 1), Some(4.0));
    assert_eq!(p.value(p.property("lit").expect("lit"), 1, 0), Some(1.0));
}

/// Without batch ids, the batch table's rows are the points'.
#[test]
fn unbatched_properties_are_per_point() {
    let mut b = Body::default();
    let pos = b.f32s(&[0.0; 6]);
    let mut bt = Body::default();
    let at = bt.u8s(&[7, 9]);
    let bytes = encode(
        &format!(r#"{{"POINTS_LENGTH":2,"POSITION":{{"byteOffset":{pos}}}}}"#),
        &b.0,
        &format!(
            r#"{{"classification":{{"byteOffset":{at},"componentType":"UNSIGNED_BYTE","type":"SCALAR"}}}}"#
        ),
        &bt.0,
    );
    let p = parse(&bytes).expect("parse");
    let c = p.property("classification").expect("column");
    assert_eq!(p.value(c, 1, 0), Some(9.0));
    assert_eq!(p.value(c, 2, 0), None);
    assert_eq!(p.row_of(1), Some(1));
}

/// A compressed stream that is not one is a named error of the stream,
/// never an empty or a zeroed cloud.
#[test]
fn a_broken_compressed_stream_is_a_named_error() {
    let bytes = encode(
        r#"{"POINTS_LENGTH":8,"POSITION":{"byteOffset":0},
            "extensions":{"3DTILES_draco_point_compression":{"properties":{"POSITION":0},"byteOffset":0,"byteLength":4}}}"#,
        &[0; 8],
        "",
        &[],
    );
    let err = parse(&bytes).expect_err("refused");
    assert!(matches!(err, PntsError::Compressed(_)), "{err}");
}

#[test]
fn what_a_tile_lacks_is_a_typed_error() {
    let missing = |ft: &str, body: &[u8]| parse(&encode(ft, body, "", &[])).expect_err("refused");
    assert!(matches!(
        missing(r#"{"POSITION":{"byteOffset":0}}"#, &[0; 12]),
        PntsError::Missing("POINTS_LENGTH")
    ));
    assert!(matches!(
        missing(r#"{"POINTS_LENGTH":1}"#, &[]),
        PntsError::Missing(_)
    ));
    assert!(matches!(
        missing(
            r#"{"POINTS_LENGTH":1,"POSITION_QUANTIZED":{"byteOffset":0}}"#,
            &[0; 8]
        ),
        PntsError::Missing("QUANTIZED_VOLUME_OFFSET")
    ));
    assert!(matches!(
        missing(
            r#"{"POINTS_LENGTH":4,"POSITION":{"byteOffset":0}}"#,
            &[0; 24]
        ),
        PntsError::Malformed { .. }
    ));
    assert!(matches!(
        missing(r#"{"POINTS_LENGTH":1,"POSITION":[0,0,0]}"#, &[]),
        PntsError::Malformed { .. }
    ));
    assert!(matches!(
        missing(
            r#"{"POINTS_LENGTH":1,"POSITION":{"byteOffset":0},"BATCH_ID":{"byteOffset":0}}"#,
            &[0; 16]
        ),
        PntsError::Missing(_)
    ));
    assert!(matches!(
        missing(
            r#"{"POINTS_LENGTH":1,"POSITION":{"byteOffset":0},"RTC_CENTER":[1,2]}"#,
            &[0; 16]
        ),
        PntsError::Malformed { .. }
    ));
}

#[test]
fn bad_magic_version_and_lengths() {
    assert!(matches!(parse(b"pnts"), Err(PntsError::Truncated(_))));
    assert!(matches!(
        parse(&[b'x'; HEADER_LEN]),
        Err(PntsError::BadMagic)
    ));
    let mut b = Body::default();
    let mut bytes = one_point_with("", &mut b);
    bytes[4] = 2;
    assert!(matches!(
        parse(&bytes),
        Err(PntsError::UnsupportedVersion(2))
    ));
    let mut bytes = one_point_with("", &mut b);
    bytes[12..16].copy_from_slice(&9999u32.to_le_bytes());
    assert!(matches!(parse(&bytes), Err(PntsError::Truncated(_))));
}

/// Every prefix of a valid tile, and every single byte flipped, is an
/// error or a tile: never a panic.
#[test]
fn any_bytes_give_a_tile_or_an_error() {
    let mut b = Body::default();
    let rgb = b.u8s(&[1, 2, 3, 4, 5, 6]);
    b.align(4);
    let pos = b.f32s(&[0.0; 6]);
    let bytes = encode(
        &format!(
            r#"{{"POINTS_LENGTH":2,"POSITION":{{"byteOffset":{pos}}},"RGB":{{"byteOffset":{rgb}}}}}"#
        ),
        &b.0,
        r#"{"v":[1,2]}"#,
        &[],
    );
    assert!(parse(&bytes).is_ok());
    for len in 0..bytes.len() {
        let _ = parse(&bytes[..len]);
    }
    for i in 0..bytes.len() {
        let mut flipped = bytes.clone();
        flipped[i] ^= 0xff;
        let _ = parse(&flipped);
    }
}

/// The container is laid out as the format asks: every part on an 8-byte
/// boundary of the file, the byte length the whole.
#[test]
fn encode_pads_to_eight_bytes() {
    let bytes = encode(
        r#"{"POINTS_LENGTH":0,"POSITION":{"byteOffset":0}}"#,
        &[1, 2, 3],
        r#"{}"#,
        &[4],
    );
    let u32_at = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().expect("4")) as usize;
    assert_eq!(u32_at(8), bytes.len());
    let mut at = HEADER_LEN;
    for o in [12, 16, 20, 24] {
        at += u32_at(o);
        assert!(at.is_multiple_of(8), "part ending at {at}");
    }
    let p = parse(&bytes).expect("an empty tile parses");
    assert_eq!(p.points_length, 0);
    assert!(p.positions.is_empty());
}
