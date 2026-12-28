// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

use super::*;
use tuile_scene::camera::ecef;

const FILM: &str = include_str!("../../../tuile-scene/tests/shared/film.json");
const PICTURE: [f64; 2] = [1920.0, 1080.0];

fn read(text: &str) -> Result<SceneFilm, Refusal> {
    SceneFilm::of(&tuile_scene::from_json(text).expect("a scene"), 25.0)
}

/// The film over a plane at 1 500 m, which its first eyes are under.
fn film() -> SceneFilm {
    let film = read(FILM).expect("a film");
    let places = film.ground_wanted().expect("a clearance").places.len();
    film.over_ground(&vec![Some(1_500.0); places])
        .expect("a ground")
}

/// The frames' cameras are the scene's own views, one for one, held over
/// the ground given.
#[test]
fn a_films_cameras_are_the_scenes_views() {
    let film = film();
    let views = film.views(PICTURE).expect("a ground");
    assert_eq!((film.frames(), views.len()), (600, 600));
    for (frame, seen) in (1..).zip(&views) {
        let view = film.scene().view_at(film.shown_s(frame));
        let view = view.expect("a ground").expect("a camera");
        assert!(view.eye.height_m >= 1_560.0 - 1e-6);
        assert!(ecef(view.eye).distance(DVec3::from_array(seen.position)) < 1e-6);
        assert!(view.forward().distance(DVec3::from_array(seen.direction)) < 1e-9);
        assert_eq!(
            Some(seen.fovy_rad),
            view.field_deg.map(f64::to_radians),
            "frame {frame}"
        );
    }
}

/// No camera is given before the ground the scene is held over was.
#[test]
fn a_film_whose_ground_was_not_given_has_no_cameras() {
    assert!(read(FILM).expect("a film").views(PICTURE).is_err());
}

/// The light follows the scene's keyed clock: no one step a frame says it.
#[test]
fn a_frame_is_lit_for_its_own_instant() {
    let film = film();
    let instant = |frame: u32| film.instant(frame).expect("a date");
    // 8 s in, an hour later; 14 s in, two and a half.
    assert!((instant(201) - instant(1) - 3_600.0).abs() < 1e-6);
    assert!((instant(351) - instant(1) - 9_000.0).abs() < 1e-6);
    let mut overlays = film.overlays(Look::default());
    for frame in [1, 201, 351] {
        let light = overlays.light(frame).expect("a light");
        assert_eq!(light.instant, Some(instant(frame)));
    }
}

/// The route is laid on every frame once it has left its start, and the
/// name is there while the walk passes: under a tenth of its em over its
/// place, and as tall as it says.
#[test]
fn a_frame_shows_its_route_and_its_name() {
    let film = film();
    let views = film.views(PICTURE).expect("a ground");
    let mut overlays = film.overlays(Look::default());
    let mut layers = Placer::default();
    let (mut routes, mut names) = (0, 0);
    for (frame, seen) in (1u32..).zip(&views).step_by(5) {
        let mut shapes = Vec::new();
        overlays.frame(frame, &OverlayCamera::of(*seen, 16.0 / 9.0), &mut shapes);
        overlays.grounded(frame, &mut layers);
        routes += u32::from(!layers.is_empty());
        let shown = film.scene().texts[0].shown_at(film.shown_s(frame));
        assert_eq!(!shapes.is_empty(), shown, "frame {frame}");
        names += shapes.len() as u32;
        for name in &shapes {
            let tall = height_px(name, seen);
            // 30 lines of 1080: 32.4 px an em, and a capital 0.73 of it.
            assert!((0.7 * 32.4..=32.4).contains(&tall), "{tall} px");
        }
    }
    assert!(routes >= 118, "the route is on {routes} of 120 frames");
    assert!((10..=20).contains(&names), "3 s of 24: {names} of 120");
}

fn height_px(mesh: &OverlayMesh, seen: &BakedView) -> f64 {
    let up = DVec3::from_array(seen.up);
    let origin = DVec3::from_array(mesh.origin_ecef);
    let away = (origin - DVec3::from_array(seen.position)).dot(DVec3::from_array(seen.direction));
    let (low, high) = mesh
        .positions
        .iter()
        .map(|p| DVec3::from_array(p.map(f64::from)).dot(up))
        .fold((f64::MAX, f64::MIN), |(low, high), y| {
            (low.min(y), high.max(y))
        });
    (high - low) / (2.0 * (seen.fovy_rad / 2.0).tan() * away) * seen.viewport_px[1]
}

/// The film is named by its document and its cadence.
#[test]
fn a_film_is_named_by_its_scene() {
    let name = |text: &str| format!("{:?}", read(text).expect("a film"));
    assert_eq!(name(FILM), name(FILM));
    assert_ne!(name(FILM), name(&FILM.replace("#f2c14e", "#f2c14f")));
}

/// What a film cannot show as the scene says is refused at its node.
#[test]
fn what_a_film_cannot_show_is_refused_by_name() {
    let then = r##""camera":{"then":[{"pose":{"eye":{"lon":0,"lat":0,"height_m":900},"heading_deg":0,"pitch_deg":5},"until":4}]}"##;
    let asset = r##"{"asset-service":{"service":"ion","asset":7}}"##;
    for (body, at) in [
        (String::new(), "/camera"),
        (
            r##""camera":{"pose":{"eye":{"lon":0,"lat":0,"height_m":900},"heading_deg":0,"pitch_deg":5}}"##.to_owned(),
            "/camera",
        ),
        (format!(r##"{then},"sky":{{"sun":"off"}}"##), "/sky/sun"),
        (
            format!(r##"{then},"look":{{"contrast":{{"keys":[[0,1],[3,1.2]]}}}}"##),
            "/look/contrast",
        ),
        (
            format!(r##"{then},"look":{{"compensation_ev":{{"keys":[[0,0],[3,1]]}}}}"##),
            "/look/compensation_ev",
        ),
        (
            format!(r##"{then},"look":{{"photo_shade":{{}}}}"##),
            "/look/photo_shade",
        ),
        (
            format!(r##"{then},"layers":[{{"name":"a","kind":"imagery","from":{{"tiles":{{"template":"https://t.example/{{z}}/{{x}}/{{y}}.png","levels":[3,12]}}}}}}]"##),
            "/layers/0/from/tiles/levels/0",
        ),
        (
            format!(r##"{then},"ground":{{"from":{asset},"attribution":"x"}}"##),
            "/ground/attribution",
        ),
        (
            format!(r##"{then},"layers":[{{"name":"a","kind":"imagery","from":{asset}}},{{"name":"b","kind":"imagery","from":{asset}}}]"##),
            "/layers/1",
        ),
        (
            format!(r##"{then},"layers":[{{"name":"a","kind":"tileset","from":{asset},"ground":"kept"}}]"##),
            "/layers/0/ground",
        ),
    ] {
        let comma = if body.is_empty() { "" } else { "," };
        let e = read(&format!(r##"{{"scene":0{comma}{body}}}"##)).expect_err(at);
        assert_eq!(e.path, at, "{e}");
    }
    // And what it can: its sources, a hidden tileset left out.
    let film = read(&format!(
        r##"{{"scene":0,{then},"ground":{{"from":{asset}}},"layers":[{{"name":"a","kind":"tileset","from":{asset},"visible":false}},{{"name":"b","kind":"tileset","from":{asset},"detail":2}}]}}"##
    ))
    .expect("a film");
    let sources = film.sources();
    assert_eq!(
        sources
            .terrain
            .as_ref()
            .and_then(SceneSource::asset)
            .map(|a| a.asset),
        Some(7)
    );
    assert_eq!(sources.imagery, None);
    assert_eq!(sources.tileset.as_ref().map(|t| t.detail), Some(2.0));
}

/// **A film reads every source the model names**: a relief by its
/// `layer.json` or a catalogue entry, an imagery by a template of tiles or a
/// catalogue entry — each handed to the host as the scene says it.
#[test]
fn a_film_reads_its_sources_by_address_and_by_catalogue() {
    let then = r##""camera":{"then":[{"pose":{"eye":{"lon":0,"lat":0,"height_m":900},"heading_deg":0,"pitch_deg":5},"until":4}]}"##;
    let film = read(&format!(
        r##"{{"scene":0,{then},"ground":{{"from":{{"url":"https://t.example/relief/layer.json"}}}},"layers":[{{"name":"a","kind":"imagery","from":{{"tiles":{{"template":"https://t.example/{{z}}/{{x}}/{{y}}.webp","scheme":"geographic","levels":[0,17]}}}}}}]}}"##
    ))
    .expect("a film");
    let sources = film.sources();
    assert_eq!(
        sources.terrain,
        Some(SceneSource::Url(
            "https://t.example/relief/layer.json".to_owned()
        ))
    );
    assert_eq!(
        sources.imagery,
        Some(SceneSource::Tiles {
            template: "https://t.example/{z}/{x}/{y}.webp".to_owned(),
            geographic: true,
            max_level: Some(17),
        })
    );
    let film = read(&format!(
        r##"{{"scene":0,{then},"ground":{{"from":{{"catalogue":"example.relief"}}}},"layers":[{{"name":"a","kind":"imagery","from":{{"catalogue":"example.aerial"}}}}]}}"##
    ))
    .expect("a film");
    let sources = film.sources();
    assert_eq!(
        sources.terrain,
        Some(SceneSource::Catalogue("example.relief".to_owned()))
    );
    assert_eq!(
        sources.imagery,
        Some(SceneSource::Catalogue("example.aerial".to_owned()))
    );
}
