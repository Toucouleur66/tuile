// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Imagery layers stacked over the ground, each laid at its opacity.

#![allow(clippy::unwrap_used)]

use tuile_scene::{from_yaml, ResolvedScene};

fn scene(layers: &str) -> ResolvedScene {
    let text = format!(
        "scene: 0\ntime:\n  chapters: {{ snow: 10 }}\nlayers:\n  - {{ name: ground, kind: imagery, from: {{ catalogue: g }} }}\n{layers}"
    );
    from_yaml(&text).unwrap().compile()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// **A layer above the ground is laid at its opacity, in its window,
/// coming in and going out over its fade**: the ground is whole throughout,
/// a constant opacity holds, keyed opacity follows its keys, and a window
/// rises over `fade_s` from its start and falls over the `fade_s` before its
/// end, the two multiplied.
#[test]
fn a_stacked_layer_is_laid_at_its_opacity_in_its_window() {
    let scene = scene(
        "  - { name: slopes, kind: imagery, from: { catalogue: s }, opacity: 0.6 }\n  - { name: snow, kind: imagery, from: { catalogue: n }, opacity: { keys: [[0, 0.5], [20, 1]] }, visible: { from: snow, for_s: 8, fade_s: 2 } }\n  - { name: off, kind: imagery, from: { catalogue: o }, visible: false }\n",
    );
    assert_eq!(scene.imagery.len(), 4);
    for t in [0.0, 7.0, 30.0] {
        assert_eq!(scene.imagery_opacity(0, t), 1.0, "the ground at {t}");
        assert!(close(scene.imagery_opacity(1, t), 0.6), "slopes at {t}");
        assert_eq!(scene.imagery_opacity(3, t), 0.0, "not drawn at {t}");
    }
    assert!(scene.imagery_opacity_is_constant(0));
    assert!(scene.imagery_opacity_is_constant(1));
    assert!(!scene.imagery_opacity_is_constant(2));

    // The window, from the chapter at 10 s for 8 s, with 2 s fades.
    assert_eq!(scene.imagery_opacity(2, 9.9), 0.0, "before");
    assert_eq!(
        scene.imagery_opacity(2, 10.0),
        0.0,
        "it starts from nothing"
    );
    let at = |t: f64| 0.5 + 0.5 * t / 20.0;
    assert!(
        close(scene.imagery_opacity(2, 11.0), 0.5 * at(11.0)),
        "half in"
    );
    assert!(close(scene.imagery_opacity(2, 14.0), at(14.0)), "whole");
    assert!(
        close(scene.imagery_opacity(2, 17.0), 0.5 * at(17.0)),
        "half out"
    );
    assert_eq!(scene.imagery_opacity(2, 18.0), 0.0, "after");
    assert_eq!(scene.imagery_opacity(9, 1.0), 0.0, "no such layer");
}

/// A window with no fade is a cut, in and out.
#[test]
fn a_window_without_a_fade_is_a_cut() {
    let scene = scene(
        "  - { name: snow, kind: imagery, from: { catalogue: n }, visible: { from: 4, for_s: 2 } }\n",
    );
    assert_eq!(scene.imagery_opacity(1, 3.99), 0.0);
    assert_eq!(scene.imagery_opacity(1, 4.0), 1.0);
    assert_eq!(scene.imagery_opacity(1, 5.99), 1.0);
    assert_eq!(scene.imagery_opacity(1, 6.0), 0.0);
}
