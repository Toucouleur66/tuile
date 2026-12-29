// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A subject's progress along its line written on the shown clock, eased
//! key by key, while the world's clock goes its own way.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_scene::camera::{Timed, Track};
use tuile_scene::compile::ResolvedScene;
use tuile_scene::{from_yaml, SceneError};

/// A walk east along a straight line, timed by `timed`, the world's clock
/// running `pace` scene seconds a second; `layers` after it.
fn walk(timed: &str, pace: f64, layers: &str) -> String {
    format!(
        "scene: 0\n\
         time: {{ at: \"2026-06-21T08:00:00Z\", pace: {pace} }}\n\
         define:\n  \
           walk: {{ timed: {{ of: {{ line: [[6.0, 45.0, 1000], [6.01, 45.0, 1000]] }}, {timed} }} }}\n  \
           peak: {{ lon: 6.005, lat: 45.0, height_m: 1900, name: Peak }}\n\
         camera:\n  \
           then:\n    \
             - {{ follow: {{ subject: {{ ref: walk }}, heading_deg: 90, pitch_deg: 30, distance_m: 800 }}, until: 10 }}\n\
         {layers}"
    )
}

fn scene(text: &str) -> ResolvedScene {
    from_yaml(text).unwrap_or_else(|e| panic!("{e}")).compile()
}

fn refused(text: &str) -> SceneError {
    from_yaml(text).unwrap_err()
}

/// The walk's share of its line at `shown_s`.
fn share(scene: &ResolvedScene, shown_s: f64) -> f64 {
    let Some(spans) = scene.camera.as_ref().and_then(|c| c.then.as_ref()) else {
        panic!("a span")
    };
    let Some(follow) = &spans[0].follow else {
        panic!("a follow")
    };
    let Track::Timed(Timed { timed }) = &follow.subject else {
        panic!("a timed subject")
    };
    timed.metres_at(&scene.clocks(shown_s)) / timed.of.length_m()
}

/// **A subject's progress keyed on the shown clock follows its keys and
/// their eases**, held where a key repeats the one before, whatever the
/// world's clock does: the same walk under two paces stands at the same
/// places on the same pictures, while the scene's clock runs sixty times
/// faster under one of them.
#[test]
fn a_progress_keyed_on_the_shown_clock_follows_its_eases() {
    let keys = "along: { keys: [[0, 0], [2, 0, smooth], [6, 1]] }";
    let slow = scene(&walk(keys, 1.0, ""));
    let fast = scene(&walk(keys, 60.0, ""));
    assert_eq!(share(&slow, 0.0), 0.0);
    assert_eq!(
        share(&slow, 1.5),
        0.0,
        "held: the key repeats the one before"
    );
    assert!((share(&slow, 4.0) - 0.5).abs() < 1e-9, "half way mid-ease");
    let eased = share(&slow, 3.0);
    assert!(eased > 0.0 && eased < 0.25, "from rest: {eased}");
    assert_eq!(share(&slow, 6.0), 1.0);
    assert_eq!(share(&slow, 9.0), 1.0, "it stands at the last key");
    for t in [0.0, 3.0, 4.0, 7.5] {
        assert_eq!(share(&slow, t), share(&fast, t), "at {t}");
    }
    assert_eq!(fast.scene_s(4.0), 240.0, "the world keeps its own clock");

    // In metres, the same.
    let metres = scene(&walk("along_m: { keys: [[0, 0], [10, 500]] }", 1.0, ""));
    let s = share(&metres, 5.0);
    assert!((share(&metres, 10.0) / s - 2.0).abs() < 1e-9, "linear: {s}");
}

/// A name `near` a walk keyed on the shown clock is shown from the
/// picture the walk comes near it: half way along, at the fifth second,
/// less the 10 m it comes within, about 0.1 s before.
#[test]
fn a_name_near_a_shown_progress_comes_when_the_walk_does() {
    let scene = scene(&walk(
        "along: { keys: [[0, 0], [10, 1]] }",
        1.0,
        "layers:\n  - { name: p, kind: text, from: { ref: peak }, text: { get: name }, size_ln: 20, colour: \"#ffffff\", visible: { near: { ref: walk }, within_m: 10, for_s: 2 } }\n",
    ));
    let name = &scene.texts[0];
    assert!(!name.shown_at(4.8));
    assert!(name.shown_at(5.0));
    assert!(name.shown_at(6.8));
    assert!(!name.shown_at(7.0));
}

/// A line is timed one way: stops on the scene's clock, or a progress on
/// the shown one, a share within the line or metres within its length,
/// never going back.
#[test]
fn a_line_is_timed_one_way() {
    let at = "/define/walk/timed";
    let e = refused(&walk(
        "stops: [[0, 0], [1, 60]], along: { keys: [[0, 0], [5, 1]] }",
        1.0,
        "",
    ));
    assert_eq!(e.path.pointer(), format!("{at}/along"), "{e}");
    assert_eq!(e.kind.code(), "conflict");
    let e = refused(&walk("along: 0.2, along_m: 4", 1.0, ""));
    assert_eq!(e.path.pointer(), format!("{at}/along_m"), "{e}");
    let e = refused(&walk("along: 1.5", 1.0, ""));
    assert_eq!(e.path.pointer(), format!("{at}/along"), "{e}");
    assert_eq!(e.kind.code(), "out-of-range");
    let e = refused(&walk("along_m: { keys: [[0, 0], [5, 99999]] }", 1.0, ""));
    assert_eq!(e.path.pointer(), format!("{at}/along_m/keys/1/1"), "{e}");
    let e = refused(&walk("along: { keys: [[0, 0.5], [5, 0.2]] }", 1.0, ""));
    assert_eq!(e.path.pointer(), format!("{at}/along/keys/1/1"), "{e}");
    assert_eq!(e.kind.code(), "goes-back");
    let e = refused(&walk("stops: []", 1.0, ""));
    assert_eq!(e.kind.code(), "missing", "{e}");
}
