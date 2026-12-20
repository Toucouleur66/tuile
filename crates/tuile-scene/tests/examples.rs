// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Real documents: the design's own examples, and scenes written for this
//! crate, read, digested, compiled and mapped to the engine.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_atmosphere::AtmosphereParams;
use tuile_scene::compile::{AerosolAmount, Composition, ResolvedAtmosphere, ResolvedSun};
use tuile_scene::engine::air_at;
use tuile_scene::sky::Ephemeris;
use tuile_scene::{from_json, from_yaml, At, Document, ErrorKind, Switch};

/// A fragment of the design, made a document.
fn fragment(text: &str) -> Result<Document, tuile_scene::SceneError> {
    from_yaml(&format!("scene: 0\n{text}"))
}

#[test]
fn the_designs_sky_reads() {
    let document = fragment(include_str!("examples/design-7-sky.yaml")).unwrap();
    let sky = document.compile().sky;
    assert_eq!(sky.sun, ResolvedSun::Real);
    assert_eq!(sky.moon, Ephemeris::Real);
    assert_eq!(sky.stars, Switch::On);
}

#[test]
fn the_designs_look_reads() {
    let document = fragment(include_str!("examples/design-7-look.yaml")).unwrap();
    let look = document.compile().look;
    assert_eq!(look.contrast.at(0.0), 1.05);
    assert_eq!(look.saturation.at(0.0), 0.95);
    assert_eq!(look.white_balance, [1.0; 3]);
}

/// The design's `time` example holds `pace` and `chapters`, which this
/// version does not read: refused by capability, naming the first.
#[test]
fn the_designs_time_is_refused_for_its_pace_and_chapters() {
    let error = fragment(include_str!("examples/design-7-time.yaml")).unwrap_err();
    assert_eq!(error.path.pointer(), "/time/chapters");
    assert!(
        matches!(error.kind, ErrorKind::NotInThisVersion { .. }),
        "{error}"
    );
    // Its date alone reads.
    let document = fragment("time:\n  at: \"2026-06-21T13:05:00Z\"\n").unwrap();
    assert_eq!(
        document.compile().at,
        At::Instant {
            text: "2026-06-21T13:05:00Z".to_owned(),
            unix_seconds: 1_782_047_100.0,
        }
    );
}

/// The design's `atmosphere` example starts from `looks.alpine-evening`, an
/// atmosphere from an import, which nothing in a single document can
/// resolve: refused by capability. Without that line it reads, and its haze
/// and towns are what the engine does not take.
#[test]
fn the_designs_atmosphere_needs_an_import_and_reads_without_it() {
    let text = include_str!("examples/design-7-atmosphere.yaml");
    let error = fragment(text).unwrap_err();
    assert_eq!(error.path.pointer(), "/atmosphere/use");
    assert!(
        matches!(error.kind, ErrorKind::NotInThisVersion { .. }),
        "{error}"
    );

    let without: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("use:"))
        .map(|line| format!("{line}\n"))
        .collect();
    let scene = fragment(&without).unwrap().compile();
    let air = air_at(&scene, 0.0, 0.0);
    let not_taken: Vec<String> = air.not_taken.iter().map(|n| n.path.pointer()).collect();
    assert_eq!(
        not_taken,
        [
            "/atmosphere/refraction",
            "/atmosphere/haze",
            "/atmosphere/towns"
        ]
    );
    // Clarity 0.8: four fifths of the way from the hazy preset to the clear.
    let params = air.params.unwrap();
    assert!((params.turbidity() - (0.8 * 1.3 + 0.2 * 4.0)).abs() < 1e-12);
}

/// Section 5b's atmosphere is `use` of a part named in `define`, with its
/// arguments: neither is in this version.
#[test]
fn the_designs_brought_atmosphere_needs_define() {
    let error = fragment(include_str!("examples/design-5b-atmosphere.yaml")).unwrap_err();
    assert!(
        matches!(error.kind, ErrorKind::NotInThisVersion { .. }),
        "{error}"
    );
}

/// Section 5b's sky lists the shipped Sun among the bodies, where this model
/// keeps it under `sky.sun`.
#[test]
fn the_designs_bodies_list_the_sun_twice() {
    let error = fragment(include_str!("examples/design-5b-sky-bodies.yaml")).unwrap_err();
    assert_eq!(error.path.pointer(), "/sky/bodies/0");
    assert_eq!(
        error.kind,
        ErrorKind::Conflict {
            other: "/sky/sun".to_owned()
        }
    );
}

#[test]
fn one_scene_in_two_notations_has_one_digest() {
    let yaml = from_yaml(include_str!("examples/evening.yaml")).unwrap();
    let json = from_json(include_str!("examples/evening.json")).unwrap();
    assert_eq!(yaml, json);
    assert_eq!(yaml.digest(), json.digest());
    assert_eq!(yaml.to_canonical_json(), json.to_canonical_json());
}

/// The digest is pinned: a change to the canonical form, the model's
/// serialisation or the hash moves it, and every film named by a digest
/// with it. Computed independently of this crate, by RFC 8785 over the JSON
/// file and SHA-256.
#[test]
fn the_evening_digest_is_stable() {
    let document = from_json(include_str!("examples/evening.json")).unwrap();
    assert_eq!(
        document.to_canonical_json(),
        concat!(
            r#"{"atmosphere":{"aerial_perspective":"on","clarity":{"keys":[[0,0.4],[3600,0.85]]},"#,
            r#""physical":{"medium":{"aerosol":{"anisotropy":0.76,"scale_height_m":1500},"#,
            r#""ozone":{"absorption_per_m":[6.5e-7,0.000001881,8.5e-8]}},"#,
            r#""planet":{"ground_albedo":0.25},"schema":"tuile-air-defaults/1"},"#,
            r#""refraction":"off","use":"clear"},"#,
            r#""look":{"contrast":1.05,"exposure_ev":{"keys":[[0,0.5],[20,1]]},"ground":"lit","#,
            r#""saturation":0.95,"white_balance":"daylight"},"#,
            r#""scene":0,"sky":{"moon":"real","stars":"on","sun":"real"},"#,
            r#""time":{"at":"2026-06-21T18:30:00+02:00"}}"#
        )
    );
    assert_eq!(
        document.digest().to_string(),
        "sha256:57641efa49ba111462f6010355e6c0e8688f925be80ea877bbb2edde3cf05189"
    );
}

#[test]
fn the_evening_compiles_and_maps_to_the_engine() {
    let scene = from_yaml(include_str!("examples/evening.yaml"))
        .unwrap()
        .compile();
    assert_eq!(
        scene.at,
        At::Instant {
            text: "2026-06-21T18:30:00+02:00".to_owned(),
            unix_seconds: 1_782_059_400.0,
        }
    );
    let start = air_at(&scene, 0.0, 0.0);
    assert!(start.not_taken.is_empty(), "{:?}", start.not_taken);
    let params = start.params.unwrap();
    assert!((params.turbidity() - (0.4 * 1.3 + 0.6 * 4.0)).abs() < 1e-12);
    assert_eq!(params.mie_scale_height, 1500.0);
    assert_eq!(params.mie_anisotropy, 0.76);
    assert_eq!(params.ground_albedo, 0.25);
    assert_eq!(params.rayleigh_scale_height, 8000.0);
    assert_eq!(start.look.exposure_ev, Some(0.5));
    assert_eq!(start.look.contrast, Some(1.05f64 as f32));

    let later = air_at(&scene, 3600.0, 10.0);
    let params = later.params.unwrap();
    assert!((params.turbidity() - (0.85 * 1.3 + 0.15 * 4.0)).abs() < 1e-12);
    assert_eq!(later.look.exposure_ev, Some(0.75));
}

/// The engine's own constants, written out as a document, give the engine's
/// default atmosphere back, but for the aerosols' amount it states.
#[test]
fn the_engines_constants_as_a_document_are_the_engines_air() {
    let scene = from_yaml(include_str!("examples/physical.yaml"))
        .unwrap()
        .compile();
    let air = air_at(&scene, 0.0, 0.0);
    assert_eq!(
        air.params,
        Some(AtmosphereParams::default().with_aerosol_depth(0.06))
    );
    // Its refraction numbers have nowhere to go on this commit.
    let not_taken: Vec<String> = air.not_taken.iter().map(|n| n.path.pointer()).collect();
    assert_eq!(not_taken, ["/atmosphere/physical/medium/refraction"]);
    let ResolvedAtmosphere::Air(resolved) = &scene.atmosphere else {
        panic!("an air");
    };
    let Composition::Shipped(medium) = &resolved.composition else {
        panic!("the shipped medium");
    };
    assert!(matches!(medium.aerosol_amount, AerosolAmount::Aod550(_)));
}

#[test]
fn the_empty_document_is_todays_sky_and_air() {
    let scene = from_yaml("scene: 0\n").unwrap().compile();
    assert_eq!(scene.at, At::Now);
    assert_eq!(scene.sky.sun, ResolvedSun::Real);
    assert_eq!(scene.sky.moon, Ephemeris::Real);
    assert_eq!(scene.sky.stars, Switch::On);
    let air = air_at(&scene, 0.0, 0.0);
    // Bit for bit the engine's default atmosphere.
    assert_eq!(air.params, Some(AtmosphereParams::default()));
    assert_eq!(air.look.exposure_ev, None);
    assert_eq!(air.look.contrast, Some(1.0));
    assert_eq!(air.look.saturation, Some(1.0));
    assert!(air.not_taken.is_empty());
}

#[test]
fn the_presets_are_the_engines_presets() {
    for (name, params) in [
        ("clear", AtmosphereParams::clear()),
        ("hazy", AtmosphereParams::hazy()),
    ] {
        let scene = from_yaml(&format!("scene: 0\natmosphere:\n  use: {name}\n"))
            .unwrap()
            .compile();
        assert_eq!(air_at(&scene, 0.0, 0.0).params, Some(params), "{name}");
    }
}

#[test]
fn brought_parts_are_declared_and_not_taken() {
    let document = from_yaml(include_str!("examples/brought.yaml")).unwrap();
    let scene = document.compile();
    assert_eq!(scene.sky.bodies.len(), 2);
    assert_eq!(scene.sky.bodies[0].name(), "second-moon");
    // A backdrop replaces the stars.
    assert_eq!(scene.sky.stars, Switch::Off);
    assert!(scene.sky.backdrop.is_some());
    let air = air_at(&scene, 0.0, 0.0);
    assert_eq!(air.params, None);
    let not_taken: Vec<String> = air.not_taken.iter().map(|n| n.path.pointer()).collect();
    assert_eq!(not_taken, ["/atmosphere/medium"]);
}

#[test]
fn a_diagram_has_no_air_and_a_sun_that_turns() {
    let scene = from_yaml(include_str!("examples/diagram.yaml"))
        .unwrap()
        .compile();
    assert_eq!(scene.atmosphere, ResolvedAtmosphere::Off);
    // A Sun set by hand keeps no Moon unless the document sets one.
    assert_eq!(scene.sky.moon, Ephemeris::Off);
    let ResolvedSun::Fixed(direction) = &scene.sky.sun else {
        panic!("a Sun set by hand");
    };
    assert_eq!(direction.azimuth_deg.at(10.0).0, 60.0);
    assert_eq!(direction.azimuth_deg.at(50.0).0, 240.0 + 119.0 / 2.0);
    let air = air_at(&scene, 0.0, 0.0);
    assert_eq!(air.params, None);
    let not_taken: Vec<String> = air.not_taken.iter().map(|n| n.path.pointer()).collect();
    assert_eq!(not_taken, ["/look/ground"]);
}

/// Every example written for this crate reads back from its own canonical
/// form and from its own YAML to the same document.
#[test]
fn every_example_reads_back_from_both_notations() {
    for text in [
        include_str!("examples/evening.yaml"),
        include_str!("examples/physical.yaml"),
        include_str!("examples/brought.yaml"),
        include_str!("examples/diagram.yaml"),
    ] {
        let document = from_yaml(text).unwrap();
        assert_eq!(from_json(&document.to_canonical_json()).unwrap(), document);
        assert_eq!(from_yaml(&document.to_yaml()).unwrap(), document);
        document.validate().unwrap();
    }
}

/// The documents every surface builds (Rust, TypeScript, Python), with the
/// digest each must reach. The digests were computed outside this crate.
const SHARED: [(&str, &str); 5] = [
    ("empty", include_str!("shared/empty.json")),
    ("evening", include_str!("shared/evening.json")),
    ("physical", include_str!("shared/physical.json")),
    ("diagram", include_str!("shared/diagram.json")),
    ("bodies", include_str!("shared/bodies.json")),
];

#[test]
fn the_shared_documents_reach_their_digests() {
    let digests: serde_json::Value =
        serde_json::from_str(include_str!("shared/digests.json")).unwrap();
    assert_eq!(digests.as_object().unwrap().len(), SHARED.len());
    for (name, text) in SHARED {
        let document = from_json(text).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            document.digest().to_string(),
            digests[name].as_str().unwrap(),
            "{name}"
        );
        // Each is already canonical but for layout: the model keeps every key.
        let written: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            document.to_canonical_json(),
            tuile_scene::write::canonical(&written),
            "{name}"
        );
    }
}
