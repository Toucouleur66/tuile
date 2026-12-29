// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A camera that is an author's module (`pose-signal`): declared in
//! `define`, given what the document names, run by the host's registered
//! implementation, and read at any instant as the pose it gives.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use glam::DVec3;
use tuile_scene::camera::{ecef, place};
use tuile_scene::compile::ResolvedScene;
use tuile_scene::{
    from_yaml, NotGiven, Place, PoseSignal, PoseSignalFactory, SignalFrame, SignalInit,
    SignalInput, SignalPose, SignalRefused, Signals,
};

const DIGEST: &str = "sha256:7f1c3a5e9b2d4f6081a3c5e7f9b1d3f5a7c9e1b3d5f7a9c1e3b5d7f9a1c3e5b7";

/// A scene whose camera is the module `rig`, `rest` added at the root.
fn document(camera_rest: &str, rest: &str) -> String {
    format!(
        "scene: 0\n\
         time: {{ at: \"2026-06-21T06:00:00Z\", chapters: {{ end: 24 }} }}\n\
         define:\n  \
           route: {{ line: [[6.20, 45.80, 500], [6.21, 45.80, 600], [6.21, 45.81, 700]] }}\n  \
           walk: {{ timed: {{ of: {{ ref: route }}, stops: [[0, 0], [1, 100]] }} }}\n  \
           rig:\n    \
             module: {{ from: {{ url: \"https://example.org/rig.wasm\" }}, digest: \"{DIGEST}\", implements: pose-signal, params: {{ passages: data, back_m: number }} }}\n\
         camera:\n  \
           use: rig\n  \
           with: {{ passages: [{{ at: 0.25, ease: smooth, hold_s: 2 }}, {{ at: 0.75 }}], back_m: 400 }}\n  \
           inputs: {{ subject: {{ ref: walk }} }}\n  \
           until: end\n\
         {camera_rest}{rest}"
    )
}

fn scene(text: &str) -> ResolvedScene {
    from_yaml(text).unwrap_or_else(|e| panic!("{e}")).compile()
}

/// The module's eye at `shown_s`: east along the 45th parallel, 1000 m up,
/// looking at a point 500 m below and ahead of it, its up the radial; the
/// instant ten scene seconds a shown second after `time.at`.
fn pose_at(shown_s: f64) -> SignalPose {
    let eye = ecef(Place {
        lon: 6.2 + shown_s * 1e-4,
        lat: 45.8,
        height_m: 1000.0,
    });
    let target = ecef(Place {
        lon: 6.21 + shown_s * 1e-4,
        lat: 45.8,
        height_m: 500.0,
    });
    let forward = (target - eye).normalize();
    let radial = eye.normalize();
    let up = (radial - forward * radial.dot(forward)).normalize();
    SignalPose {
        eye_ecef: eye.to_array(),
        forward: forward.to_array(),
        up: up.to_array(),
        fovy_deg: 50.0,
    }
}

struct Rig {
    at_unix: Option<f64>,
}

impl PoseSignal for Rig {
    fn at(&self, shown_s: f64) -> Result<SignalFrame, String> {
        let mark = place(DVec3::from_array(pose_at(shown_s).eye_ecef));
        if shown_s.is_nan() {
            return Err("no picture at NaN".to_owned());
        }
        Ok(SignalFrame {
            pose: pose_at(shown_s),
            places: BTreeMap::from([("mark".to_owned(), [mark.lon, mark.lat, 0.0])]),
            at_unix: self.at_unix.map(|at| at + 10.0 * shown_s),
        })
    }
}

/// The rig, keeping what it was given.
#[derive(Default)]
struct RigFactory {
    given: Mutex<Option<SignalInit>>,
}

impl PoseSignalFactory for RigFactory {
    fn init(&self, init: &SignalInit) -> Result<Box<dyn PoseSignal>, String> {
        *self.given.lock().unwrap() = Some(init.clone());
        Ok(Box::new(Rig {
            at_unix: init.at_unix,
        }))
    }
}

/// **The view is the module's pose, to the bit**: the picture is taken
/// from the eye, along the line of sight and with the up it gives, at the
/// field it gives; and the module was given the document's arguments, its
/// inputs as authored, and the film's pictures.
#[test]
fn a_module_camera_gives_the_view_as_its_pose() {
    let compiled = scene(&document("", ""));
    assert_eq!(compiled.signal_wanted().unwrap().digest, DIGEST);
    assert!(matches!(
        compiled.view_at(1.0),
        Err(NotGiven::Module { .. })
    ));
    let factory = Arc::new(RigFactory::default());
    let ready = compiled
        .with_signals(&Signals::default().with(DIGEST, factory.clone()), 30.0)
        .unwrap();
    for t in [0.0, 1.0, 7.5, 24.0] {
        let camera = ready.view_at(t).unwrap().unwrap().camera();
        let pose = pose_at(t);
        assert_eq!(camera.position.to_array(), pose.eye_ecef, "at {t}");
        assert_eq!(camera.direction.to_array(), pose.forward, "at {t}");
        let up = DVec3::from_array(pose.up);
        assert!(camera.up.distance(up) < 1e-15, "at {t}");
        assert!((camera.fovy - 50f64.to_radians()).abs() < 1e-15);
    }
    // Past the end, the last picture holds.
    assert_eq!(ready.view_at(30.0), ready.view_at(24.0));
    let given = factory.given.lock().unwrap().clone().unwrap();
    assert_eq!(given.frame_rate, 30.0);
    assert_eq!(given.frame_count, 721);
    assert_eq!(given.length_s, 24.0);
    assert_eq!(given.chapters.get("end"), Some(&24.0));
    assert_eq!(given.params["back_m"], serde_json::json!(400.0));
    assert_eq!(given.params["passages"][0]["ease"], "smooth");
    let Some(SignalInput::Timed { points, timed }) = given.inputs.get("subject") else {
        panic!("{:?}", given.inputs)
    };
    assert_eq!(
        points,
        &vec![
            [6.20, 45.80, 500.0],
            [6.21, 45.80, 600.0],
            [6.21, 45.81, 700.0]
        ]
    );
    assert_eq!(timed.stops.len(), 2);
    assert_eq!(
        ready.signal_place("mark", 10.0).map(|p| p.height_m),
        Some(0.0)
    );
    assert_eq!(ready.length_s(), Some(24.0));
}

/// **`time.pace: { use }` is the module's clock**: the scene's second at
/// each picture is the instant the module gives, and a scene second is
/// found back on the shown clock.
#[test]
fn a_module_gives_the_scenes_clock() {
    let compiled = scene(&document("", "").replace(
        "chapters: { end: 24 }",
        "chapters: { end: 24 }, pace: { use: rig }",
    ));
    let ready = compiled
        .with_signals(
            &Signals::default().with(DIGEST, Arc::new(RigFactory::default())),
            30.0,
        )
        .unwrap();
    for t in [0.0, 2.0, 12.5] {
        assert!((ready.scene_s(t) - 10.0 * t).abs() < 1e-6, "at {t}");
    }
    let found = ready.shown_s(50.0).unwrap();
    assert!((found - 5.0).abs() < 1e-6, "{found}");
    assert_eq!(ready.shown_s(10_000.0), None);
}

/// A host that offers no implementation of the module is refused by its
/// digest, and a module that refuses the scene says why.
#[test]
fn a_module_not_offered_is_refused_by_its_digest() {
    struct No;
    impl PoseSignalFactory for No {
        fn init(&self, _: &SignalInit) -> Result<Box<dyn PoseSignal>, String> {
            Err("no passages".to_owned())
        }
    }
    let compiled = scene(&document("", ""));
    assert_eq!(
        compiled
            .with_signals(&Signals::default(), 30.0)
            .unwrap_err(),
        SignalRefused::NotOffered {
            digest: DIGEST.to_owned()
        }
    );
    assert!(matches!(
        compiled.with_signals(&Signals::default().with(DIGEST, Arc::new(No)), 30.0),
        Err(SignalRefused::Refused { why, .. }) if why == "no passages"
    ));
    let document = from_yaml(&document("", "")).unwrap();
    assert!(document.needs().contains(&"modules".to_owned()));
    // The document writes and reads back as the same scene.
    assert_eq!(
        from_yaml(&document.to_yaml()).unwrap().digest(),
        document.digest()
    );
}

#[test]
fn a_module_camera_is_refused_at_its_nodes() {
    let base = document("", "");
    for (text, path, code) in [
        (base.replace("use: rig", "use: rug"), "/camera/use", "unknown-reference"),
        (base.replace("use: rig", "use: walk"), "/camera/use", "wrong-reference"),
        (
            base.replace("back_m: 400", "back_m: 400, front_m: 2"),
            "/camera/with/front_m",
            "unknown-parameter",
        ),
        (
            base.replace("back_m: 400", "back_m: far"),
            "/camera/with/back_m",
            "parameter-type",
        ),
        (
            base.replace("hold_s: 2", "hold_s: null"),
            "/camera/with/passages/0/hold_s",
            "wrong-type",
        ),
        (base.replace("  until: end\n", ""), "/camera", "missing"),
        (base.replace("until: end", "until: 0"), "/camera/until", "out-of-range"),
        (
            document("  field_deg: 40\n", ""),
            "/camera/field_deg",
            "conflict",
        ),
        (
            base.replace(
                "chapters: { end: 24 }",
                "chapters: { end: 24 }, settle_s: 4",
            ),
            "/time/settle_s",
            "conflict",
        ),
        (
            base.replace(
                "chapters: { end: 24 }",
                "chapters: { end: 24 }, pace: { use: walk }",
            ),
            "/time/pace/use",
            "wrong-reference",
        ),
        (
            base.replace("implements: pose-signal", "implements: body"),
            "/define/rig/module/implements",
            "not-in-this-version",
        ),
        (
            base.replace(DIGEST, "sha256:abc"),
            "/define/rig/module/digest",
            "bad-digest",
        ),
        (
            base.replace("subject: { ref: walk }", "subject: { ref: wallk }"),
            "/camera/inputs/subject/ref",
            "unknown-reference",
        ),
        (
            base.replace("subject: { ref: walk }", "subject: { ref: rig }"),
            "/camera/inputs/subject/ref",
            "wrong-reference",
        ),
        (
            "scene: 0\ncamera:\n  pose: { eye: { lon: 0, lat: 0, height_m: 900 }, heading_deg: 0, pitch_deg: 10 }\n  with: { a: 1 }\n".to_owned(),
            "/camera/with",
            "missing",
        ),
    ] {
        let e = from_yaml(&text).unwrap_err();
        assert_eq!(e.path.pointer(), path, "{e}");
        assert_eq!(e.kind.code(), code, "{e}");
    }
}
