// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a route and a name measure on the picture they are made for: over a
//! plane at zero, x eastward, y northward, z up.

#![allow(clippy::unwrap_used)]

use glam::DVec3;
use tuile_overlay::ground::GroundedMesh;
use tuile_overlay::name::{facing, Letters};
use tuile_overlay::route::{ribbons, Foot, Stroke};
use tuile_overlay::{OverlayMesh, Picture};

/// Three kilometres straight above the origin, north up.
const ABOVE: Picture = Picture {
    eye: DVec3::new(0.0, 0.0, 3_000.0),
    forward: DVec3::NEG_Z,
    up: DVec3::Y,
    fovy: 0.8,
    width_px: 1920.0,
    height_px: 1080.0,
};
const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

fn plane(at: DVec3) -> Foot {
    Foot {
        at: DVec3::new(at.x, at.y, 0.0),
        up: DVec3::Z,
    }
}

fn drawn(line: &[DVec3], width_px: f64) -> Vec<GroundedMesh> {
    let stroke = Stroke {
        width_px,
        colour: RED,
    };
    ribbons(line, &plane, stroke, &ABOVE)
}

fn places(mesh: &OverlayMesh) -> Vec<DVec3> {
    let origin = DVec3::from_array(mesh.origin_ecef);
    let offsets = mesh.positions.iter();
    offsets
        .map(|p| origin + DVec3::from_array(p.map(f64::from)))
        .collect()
}

/// A ribbon is as wide as stated wherever it is seen from, and stated clear
/// of the ground: by half its own width, never in the ground's plane.
#[test]
fn a_route_is_as_wide_as_it_says() {
    let line = [
        DVec3::new(-2_000.0, 0.0, 0.0),
        DVec3::new(0.0, 200.0, 0.0),
        DVec3::new(700.0, 1_000.0, 0.0),
    ];
    for width in [2.0, 6.0, 20.0] {
        let meshes = drawn(&line, width);
        let [mesh] = meshes.as_slice() else {
            panic!("one stretch")
        };
        assert_eq!(mesh.fault(), None);
        for pair in places(&mesh.mesh).as_chunks::<2>().0 {
            let [a, b] = [pair[0], pair[1]].map(|p| ABOVE.project(p).unwrap());
            let wide = (a[0] - b[0]).hypot(a[1] - b[1]);
            assert!((wide - width).abs() < 0.02 * width, "{wide} px of {width}");
            let half = pair[0].distance(pair[1]) / 2.0;
            assert!((pair[0].z - half).abs() < 0.01 * half);
        }
    }
}

/// A route is laid where the picture shows it, a stretch at a time, whatever
/// its length: what is out of it costs nothing.
#[test]
fn a_route_keeps_to_the_picture() {
    // Out of the picture between two passes through it.
    let line = [
        DVec3::new(-900.0, 0.0, 0.0),
        DVec3::new(0.0, 0.0, 0.0),
        DVec3::new(0.0, 60_000.0, 0.0),
        DVec3::new(300.0, 60_000.0, 0.0),
        DVec3::new(300.0, -900.0, 0.0),
    ];
    let meshes = drawn(&line, 8.0);
    assert_eq!(meshes.len(), 2);
    let points: Vec<DVec3> = meshes.iter().flat_map(|m| places(&m.mesh)).collect();
    assert!(points.len() <= 2 * 2_100, "{}", points.len());
    // The picture is 1 268 m from its middle to its top.
    assert!(points.iter().all(|p| p.y < 1_500.0));
    assert!(drawn(&line[2..4], 8.0).is_empty());
    assert!(drawn(&line[..1], 8.0).is_empty());
}

/// A name is one pixel of its letters to one of the picture's, centred over
/// its place with its foot on it, whatever the distance.
#[test]
fn a_name_is_as_tall_as_its_letters() {
    // An L: a stem of four rows, a foot of three pixels, half covered.
    let letters = Letters {
        width: 3,
        height: 4,
        coverage: vec![255, 0, 0, 255, 0, 0, 255, 0, 0, 255, 128, 128],
    };
    for at in [
        DVec3::new(100.0, 50.0, 0.0),
        DVec3::new(-400.0, 0.0, 1_500.0),
    ] {
        let mesh = facing(at, &letters, RED, &ABOVE).unwrap();
        assert_eq!(mesh.fault(), None);
        // Four stems and one run of the half-covered foot.
        assert_eq!(mesh.indices.len(), 5 * 6);
        assert!(mesh
            .colors
            .contains(&[128.0 / 255.0, 0.0, 0.0, 128.0 / 255.0]));
        let foot = ABOVE.project(at).unwrap();
        let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
        for place in places(&mesh) {
            let seen = ABOVE.project(place).unwrap();
            for axis in 0..2 {
                low[axis] = low[axis].min(seen[axis] - foot[axis]);
                high[axis] = high[axis].max(seen[axis] - foot[axis]);
            }
        }
        for (measured, stated) in [(low, [-1.5, 0.0]), (high, [1.5, 4.0])] {
            for axis in 0..2 {
                assert!((measured[axis] - stated[axis]).abs() < 0.01, "{measured:?}");
            }
        }
    }
}

/// Nothing is drawn behind the eye, out of the picture, or of no letters.
#[test]
fn a_name_out_of_the_picture_is_not_drawn() {
    let dot = Letters {
        width: 1,
        height: 1,
        coverage: vec![255],
    };
    let here = DVec3::ZERO;
    assert!(facing(here, &dot, RED, &ABOVE).is_some());
    for at in [DVec3::new(0.0, 0.0, 4_000.0), DVec3::new(9_000.0, 0.0, 0.0)] {
        assert_eq!(facing(at, &dot, RED, &ABOVE), None);
    }
    assert_eq!(facing(here, &Letters::default(), RED, &ABOVE), None);
}
