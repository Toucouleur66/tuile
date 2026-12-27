// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The camera a view is, and what the film's layers draw on its pictures.

#![allow(clippy::unwrap_used)]

use tuile_overlay::name::Letters;
use tuile_overlay::OverlayMesh;
use tuile_scene::camera::ecef;
use tuile_scene::{from_json, picture, Marks, ResolvedScene};

const FILM: &str = include_str!("shared/film.json");

fn scene(text: &str) -> ResolvedScene {
    let scene = from_json(text).unwrap().compile();
    let places = scene.ground_wanted().unwrap().places.len();
    scene.over_ground(&vec![Some(400.0); places]).unwrap()
}

/// A block as tall as the em asked: what a layer asks of the host's font.
fn block(_: &str, em: f32) -> Letters {
    let side = em.round() as u32;
    Letters {
        width: side,
        height: side,
        coverage: vec![255; (side * side) as usize],
    }
}

fn marks(scene: &ResolvedScene, t: f64, size: [f64; 2]) -> Marks {
    let camera = scene.view_at(t).unwrap().unwrap().camera();
    scene.marks(t, &picture(&camera, size), &block)
}

/// The camera is the view: its eye, its line of sight and its field.
#[test]
fn the_camera_is_the_view() {
    let scene = scene(FILM);
    for t in [0.0, 9.5, 15.0, 24.0] {
        let view = scene.view_at(t).unwrap().unwrap();
        let camera = view.camera();
        assert!(camera.position.distance(ecef(view.eye)) < 1e-6);
        assert!(camera.direction.distance(view.forward()) < 1e-9);
        assert_eq!(camera.fovy, view.field_deg.unwrap().to_radians());
    }
}

/// The film's route is on its pictures once it has left its start, its
/// place's name while the walk passes it; a size in lines is the same share
/// of any picture; a place with no name has none written.
#[test]
fn the_films_layers_are_drawn_when_it_says() {
    let film = scene(FILM);
    let unnamed = scene(&FILM.replace(r#", "name": "The pass""#, ""));
    let (mut routes, mut names) = (0, 0);
    for n in 1..=240 {
        let t = f64::from(n) / 10.0;
        let small = marks(&film, t, [960.0, 540.0]);
        let large = marks(&film, t, [3840.0, 2160.0]);
        routes += small.routes.len();
        assert!(small.routes.iter().all(|(name, _)| name == "way"));
        assert_eq!(small.names.len(), large.names.len());
        assert_eq!(!small.names.is_empty(), film.texts[0].shown_at(t));
        names += small.names.len();
        for ((name, a), (_, b)) in small.names.iter().zip(&large.names) {
            assert_eq!(name, "names");
            // 16 and 65 pixels of 540 and 2160: the em to its rounding.
            let extent = |m: &OverlayMesh| {
                let far = |p: &[f32; 3]| p.iter().map(|x| x * x).sum::<f32>().sqrt();
                m.positions.iter().map(far).fold(0.0, f32::max)
            };
            let share = extent(a) / extent(b);
            assert!((share - 1.0).abs() < 0.03, "{share}");
        }
        assert!(marks(&unnamed, t, [960.0, 540.0]).names.is_empty());
    }
    assert!(routes >= 236, "the route is on {routes} of 240 pictures");
    assert!((25..=32).contains(&names), "3 s of it: {names} tenths");
}
