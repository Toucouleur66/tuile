// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A followed subject smoothed over a window of seconds: a camera calmer
//! than what it follows.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_scene::camera::ecef;
use tuile_scene::compile::ResolvedScene;
use tuile_scene::{from_yaml, SceneError, View};

/// A subject that goes east for five seconds, then turns north at a corner
/// for five more, followed from behind; `smooth` added to the follow.
fn corner(smooth: &str) -> String {
    format!(
        "scene: 0\ncamera:\n  follow:\n    subject: {{ keys: [[0, {{ lon: 6.0, lat: 45.0, height_m: 1000 }}], [5, {{ lon: 6.01, lat: 45.0, height_m: 1000 }}], [10, {{ lon: 6.01, lat: 45.01, height_m: 1000 }}]] }}\n    heading_deg: 0\n    pitch_deg: 30\n    distance_m: 800\n{smooth}"
    )
}

fn scene(text: &str) -> ResolvedScene {
    from_yaml(text).unwrap_or_else(|e| panic!("{e}")).compile()
}

fn view(scene: &ResolvedScene, shown_s: f64) -> View {
    scene.view_at(shown_s).unwrap().unwrap()
}

/// Metres between the eyes of two views.
fn apart(a: &View, b: &View) -> f64 {
    ecef(a.eye).distance(ecef(b.eye))
}

/// **A followed subject smoothed over `smooth_s` keeps a straight, even
/// path as it is, and cuts a corner**: on the straight, the window's
/// places average to the subject's own; at the corner the eye stands
/// inside the turn, by less than the window's half-length of travel. The
/// smoothed camera moves continuously.
#[test]
fn a_smoothed_subject_cuts_its_corners_and_keeps_its_straights() {
    let raw = scene(&corner(""));
    let calm = scene(&corner("    smooth_s: 2\n"));
    for t in [1.5, 3.0, 7.0, 8.5] {
        let off = apart(&view(&raw, t), &view(&calm, t));
        assert!(off < 0.05, "on a straight at {t}: {off} m");
    }
    let off = apart(&view(&raw, 5.0), &view(&calm, 5.0));
    // A second of travel is about 157 m each way.
    assert!(off > 20.0 && off < 160.0, "at the corner: {off} m");
    let mut last = view(&calm, 4.0);
    for i in 1..=200 {
        let now = view(&calm, 4.0 + f64::from(i) * 0.01);
        assert!(
            apart(&last, &now) < 3.0,
            "a jump at {}",
            4.0 + f64::from(i) * 0.01
        );
        last = now;
    }
}

/// A window is more than zero seconds.
#[test]
fn a_smoothing_window_is_more_than_zero() {
    let e: SceneError = from_yaml(&corner("    smooth_s: 0\n")).unwrap_err();
    assert_eq!(e.path.pointer(), "/camera/follow/smooth_s", "{e}");
    assert_eq!(e.kind.code(), "out-of-range");
}
