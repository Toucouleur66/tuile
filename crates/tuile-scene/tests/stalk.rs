// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A name written in parts, with its altitude, a second line under it, and
//! raised on a stalk over its place.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_overlay::name::Letters;
use tuile_overlay::OverlayMesh;
use tuile_scene::{from_json, picture, ResolvedScene, SceneError};

const FILM: &str = include_str!("shared/film.json");
const TEXT: &str = r#""text": {"get": "name"},"#;

fn scene(text: &str) -> ResolvedScene {
    let scene = from_json(text).unwrap_or_else(|e| panic!("{e}")).compile();
    let places = scene.ground_wanted().unwrap().places.len();
    scene.over_ground(&vec![Some(400.0); places]).unwrap()
}

fn refused(text: &str) -> SceneError {
    from_json(text).unwrap_err()
}

/// A block as wide as the line has letters and as tall as the em asked.
fn block(words: &str, em: f32) -> Letters {
    let side = em.round() as u32;
    let width = side * words.chars().count() as u32;
    Letters {
        width,
        height: side,
        coverage: vec![255; (width * side) as usize],
    }
}

/// The name's mesh on a 960 by 540 picture, at the first instant it is
/// shown.
fn name_mesh(scene: &ResolvedScene) -> OverlayMesh {
    for n in 1..=240 {
        let t = f64::from(n) / 10.0;
        let camera = scene.view_at(t).unwrap().unwrap().camera();
        let marks = scene.marks(t, &picture(&camera, [960.0, 540.0]), &block);
        if let Some((_, mesh)) = marks.names.into_iter().next() {
            return mesh;
        }
    }
    panic!("the name is never shown")
}

/// How far the mesh reaches from its place, along the picture's up and
/// across it: the highest point and the widest.
fn reach(mesh: &OverlayMesh) -> f32 {
    let far = |p: &[f32; 3]| p.iter().map(|x| x * x).sum::<f32>().sqrt();
    mesh.positions.iter().map(far).fold(0.0, f32::max)
}

/// **A text in parts writes each one after the other, a field read from
/// the place**: its name, and its height above the sea — the ellipsoid's
/// 1180 m less the geoid's 48 to 54 m over the western Alps. `under` is a
/// second line. A part whose field the place lacks writes nothing at all.
#[test]
fn a_text_writes_its_parts_and_its_altitude() {
    let parts = FILM.replace(
        TEXT,
        r#""text": [{"get": "name"}, ", ", {"get": "altitude_m"}], "under": "a col","#,
    );
    let s = scene(&parts);
    let [text] = s.texts.as_slice() else {
        panic!("one text")
    };
    let altitude = text
        .words
        .strip_prefix("The pass, ")
        .and_then(|rest| rest.strip_suffix(" m"))
        .and_then(|metres| metres.parse::<f64>().ok())
        .unwrap_or_else(|| panic!("{:?}", text.words));
    assert!((1126.0..=1132.0).contains(&altitude), "{altitude} m");
    assert_eq!(text.under.as_deref(), Some("a col"));
    let unnamed = scene(&parts.replace(r#", "name": "The pass""#, ""));
    assert!(unnamed.texts.is_empty(), "a part with nothing to read");
}

/// **A stalk raises the name over its place by its length, and stands
/// under it**: the stalk's four corners are added, and the name's top is
/// its length higher. A second line makes the block taller by three
/// quarters of an em.
#[test]
fn a_stalk_raises_the_name_and_a_second_line_sits_under_it() {
    let plain = name_mesh(&scene(FILM));
    let raised = name_mesh(&scene(
        &FILM.replace(TEXT, &format!(r#"{TEXT} "stalk": {{"length_ln": 100}},"#)),
    ));
    assert_eq!(raised.positions.len(), plain.positions.len() + 4);
    // 30 lines of 540 pixels: an em of 16; "The pass" is 8 ems wide. A
    // stalk of 100 lines is 54 pixels.
    let pixel = reach(&plain) / 64.0f32.hypot(16.0);
    let expected = 64.0f32.hypot(16.0 + 54.0) * pixel;
    assert!(
        (reach(&raised) / expected - 1.0).abs() < 0.02,
        "{} for {expected}",
        reach(&raised)
    );
    let two_lines = name_mesh(&scene(
        &FILM.replace(TEXT, &format!(r#"{TEXT} "under": "a col","#)),
    ));
    let expected = 64.0f32.hypot(16.0 + 12.0) * pixel;
    assert!(
        (reach(&two_lines) / expected - 1.0).abs() < 0.02,
        "{} for {expected}",
        reach(&two_lines)
    );
}

/// A stalk is longer and wider than nothing, and only a text has one or a
/// second line.
#[test]
fn a_stalk_and_a_second_line_are_a_texts() {
    for (text, path, code) in [
        (
            FILM.replace(TEXT, &format!(r#"{TEXT} "stalk": {{"length_ln": 0}},"#)),
            "/layers/1/stalk/length_ln",
            "out-of-range",
        ),
        (
            FILM.replace(
                TEXT,
                &format!(r#"{TEXT} "stalk": {{"length_ln": 9, "width_ln": 0}},"#),
            ),
            "/layers/1/stalk/width_ln",
            "out-of-range",
        ),
        (
            FILM.replace(r#""width_ln": 4,"#, r#""width_ln": 4, "under": "x","#),
            "/layers/0/under",
            "not-for-this-kind",
        ),
        (
            FILM.replace(
                r#""width_ln": 4,"#,
                r#""width_ln": 4, "stalk": {"length_ln": 9},"#,
            ),
            "/layers/0/stalk",
            "not-for-this-kind",
        ),
    ] {
        let e = refused(&text);
        assert_eq!(e.path.pointer(), path, "{e}");
        assert_eq!(e.kind.code(), code, "{e}");
    }
}
