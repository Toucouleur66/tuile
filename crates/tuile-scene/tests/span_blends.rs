// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A blend of one span, and a span that lasts no time: what an editor
//! writes when it sets each passage's handover, or shortens one to nothing.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_scene::compile::ResolvedScene;
use tuile_scene::{from_yaml, SceneError, View};

/// A pose at a longitude, to `until`, with what else the span says.
fn pose(lon: f64, until: f64, rest: &str) -> String {
    format!(
        "    - {{ pose: {{ eye: {{ lon: {lon}, lat: 45.0, height_m: 3000 }}, heading_deg: 0, pitch_deg: 20 }}, until: {until}{rest} }}\n"
    )
}

/// A document whose camera is `spans`, with what else it says.
fn camera(spans: &[String], rest: &str) -> String {
    format!("scene: 0\ncamera:\n  then:\n{}{rest}", spans.concat())
}

fn scene(text: &str) -> ResolvedScene {
    from_yaml(text).unwrap_or_else(|e| panic!("{e}")).compile()
}

fn view(scene: &ResolvedScene, t: f64) -> View {
    scene.view_at(t).unwrap().unwrap()
}

fn refused(text: &str) -> SceneError {
    from_yaml(text).unwrap_err()
}

/// Times through the three spans and their handovers, and past the end.
fn instants() -> impl Iterator<Item = f64> {
    (0..=320).map(|n| f64::from(n) / 10.0)
}

/// **A span's own `blend_s` is its handover, whatever the camera's**: the
/// second span blends in over its two seconds as the camera-wide blend
/// would, and the third, which states none, cuts. A span's `blend_s: 0`
/// cuts under a camera that blends.
#[test]
fn a_span_blends_in_over_its_own_seconds() {
    let three = |b: &str, c: &str, rest: &str| {
        scene(&camera(
            &[pose(6.0, 10.0, ""), pose(6.1, 20.0, b), pose(6.2, 30.0, c)],
            rest,
        ))
    };
    let own = three(", blend_s: 2", "", "");
    let wide = three("", "", "  blend_s: 2\n");
    let cut = three("", "", "");
    let overridden = three("", ", blend_s: 0", "  blend_s: 2\n");
    for t in instants() {
        if t < 20.0 {
            assert_eq!(own.view_at(t), wide.view_at(t), "at {t}");
        } else {
            assert_eq!(own.view_at(t), cut.view_at(t), "at {t}");
        }
        if (20.0..22.0).contains(&t) {
            assert_eq!(overridden.view_at(t), cut.view_at(t), "at {t}");
        }
    }
    // Midway through its blend, the eye is between the two.
    let lon = view(&own, 11.0).eye.lon;
    assert!(lon > 6.0 && lon < 6.1, "{lon}");
}

/// **A span that ends where the one before it ends is never on the
/// picture**: the film is the one without it, its blends included, and its
/// end holds on the last span that lasts.
#[test]
fn a_span_that_lasts_no_time_is_never_shown() {
    for rest in ["", "  blend_s: 2\n"] {
        let without = scene(&camera(&[pose(6.0, 10.0, ""), pose(6.1, 20.0, "")], rest));
        let between = scene(&camera(
            &[
                pose(6.0, 10.0, ""),
                pose(9.0, 10.0, ""),
                pose(6.1, 20.0, ""),
            ],
            rest,
        ));
        let last = scene(&camera(
            &[
                pose(6.0, 10.0, ""),
                pose(6.1, 20.0, ""),
                pose(9.0, 20.0, ""),
            ],
            rest,
        ));
        for t in instants() {
            assert_eq!(between.view_at(t), without.view_at(t), "{rest:?} at {t}");
            assert_eq!(last.view_at(t), without.view_at(t), "{rest:?} at {t}");
        }
        assert_eq!(last.length_s(), Some(20.0));
    }
}

/// The first span blends from nothing; a blend is no longer than its span;
/// a span never ends before the one before it.
#[test]
fn span_blends_are_refused_at_their_nodes() {
    for (text, path, code) in [
        (
            camera(&[pose(6.0, 10.0, ", blend_s: 1"), pose(6.1, 20.0, "")], ""),
            "/camera/then/0/blend_s",
            "nothing-to-blend-from",
        ),
        (
            camera(&[pose(6.0, 10.0, ""), pose(6.1, 20.0, ", blend_s: 11")], ""),
            "/camera/then/1/blend_s",
            "out-of-range",
        ),
        (
            camera(&[pose(6.0, 10.0, ""), pose(6.1, 9.0, "")], ""),
            "/camera/then/1/until",
            "keys-out-of-order",
        ),
    ] {
        let e = refused(&text);
        assert_eq!(e.path.pointer(), path, "{e}");
        assert_eq!(e.kind.code(), code, "{e}");
    }
}
