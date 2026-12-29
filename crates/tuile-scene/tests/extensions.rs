// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A host's extension named in a scene: declared in `define`, used by a
//! layer of kind `extension`, well formed without the host and playable
//! with it.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::borrow::Cow;
use std::sync::Arc;

use tuile_extension::{
    Extension, Instance, Manifest, Offered, ParamDecl, ParamValue, Refusal, Setup, Version,
};
use tuile_scene::{from_json, from_yaml, Document};

const PARAMS: &[ParamDecl] = &[
    ParamDecl::number("coverage")
        .at_least(0.0)
        .at_most(1.0)
        .default(&[0.35])
        .over_time(),
    ParamDecl::point("anchor"),
    ParamDecl::one("heading", tuile_extension::ParamType::Angle).default(&[0.0]),
    ParamDecl::colour("tint").default(&[1.0, 1.0, 1.0, 1.0]),
    ParamDecl::numbers("wind_m_s", 2)
        .default(&[0.0, 0.0])
        .over_time(),
];

/// An extension of a host, as far as the scene sees it: its manifest.
struct Veil(Manifest);

impl Extension for Veil {
    fn manifest(&self) -> &Manifest {
        &self.0
    }

    fn instance(&self, _: &mut Setup<'_>) -> Result<Box<dyn Instance>, Refusal> {
        Err(Refusal("not drawn here".to_owned()))
    }
}

fn host() -> Offered {
    let veil = Veil(Manifest {
        id: Cow::Borrowed("example.veil"),
        version: Version(1, 2, 0),
        prefix: Cow::Borrowed("veil"),
        params: Cow::Borrowed(PARAMS),
        geometry: true,
        pass: None,
        scales: false,
    });
    Offered(vec![Arc::new(veil) as Arc<dyn Extension>])
}

const VEIL: &str = "define:\n  \
     veil: { extension: { id: example.veil, version: \"1\" } }\n  \
     summit: { lon: 6.86, lat: 45.83, height_m: 4800 }\n\
     layers:\n  \
     - name: mist\n    \
       kind: extension\n    \
       use: veil\n    \
       with:\n      \
         anchor: { lon: 6.86, lat: 45.92, height_m: 1000 }\n      \
         coverage: { keys: [[0, 0.6], [10, 0.2]] }\n      \
         heading: 90\n";

fn document(body: &str) -> Document {
    from_yaml(&format!("scene: 0\n{body}")).unwrap_or_else(|e| panic!("{e}\n{body}"))
}

/// The scene with `from` replaced by `to`, which must be in it.
fn veil_with(from: &str, to: &str) -> String {
    assert!(VEIL.contains(from), "{from}");
    VEIL.replacen(from, to, 1)
}

/// Each body is refused at its node, by its name.
fn refused(cases: &[(String, &str, &str)]) {
    for (body, at, code) in cases {
        let e = from_yaml(&format!("scene: 0\n{body}")).expect_err(body);
        assert_eq!(e.path.pointer(), *at, "{body}\n{e}");
        assert_eq!(e.kind.code(), *code, "{body}\n{e}");
    }
}

/// Refused only with the host: well formed, not playable there.
fn not_playable(cases: &[(String, &str, &str, &str)]) {
    for (body, at, code, said) in cases {
        let e = document(body).validate_with(&host()).expect_err(body);
        assert_eq!(e.path.pointer(), *at, "{body}\n{e}");
        assert_eq!(e.kind.code(), *code, "{body}\n{e}");
        assert!(e.to_string().contains(said), "{body}\n{e}");
    }
}

/// Read, written back the same in both notations, and part of the scene:
/// its digest moves with an argument, and its needs are derived.
#[test]
fn a_scene_names_a_hosts_extension() {
    let veil = document(VEIL);
    assert_eq!(from_yaml(&veil.to_yaml()).unwrap(), veil);
    assert_eq!(from_json(&veil.to_canonical_json()).unwrap(), veil);
    assert_eq!(veil.needs(), ["extension/example.veil@1"]);
    let other = document(&veil_with("heading: 90", "heading: 91"));
    assert_ne!(other.digest(), veil.digest());
    let scene = veil.compile();
    let [layer] = scene.extensions.as_slice() else {
        panic!("one extension layer")
    };
    assert_eq!(layer.name, "mist");
    assert_eq!(layer.extension.id, "example.veil");
    assert_eq!(layer.node(), "/layers/0");
    assert!(layer.drawn);
    assert_eq!(document("layers: []\n").needs(), Vec::<String>::new());
}

/// Well formed needs no host: each fault at its node.
#[test]
fn an_extension_is_refused_where_it_is_not_well_formed() {
    refused(&[
        (
            veil_with("id: example.veil", "id: Example.veil"),
            "/define/veil/extension/id",
            "bad-extension-id",
        ),
        (
            veil_with("id: example.veil", "id: veil"),
            "/define/veil/extension/id",
            "bad-extension-id",
        ),
        (
            veil_with("version: \"1\"", "version: \"v1\""),
            "/define/veil/extension/version",
            "bad-version",
        ),
        (
            veil_with("use: veil", "use: fog"),
            "/layers/0/use",
            "unknown-reference",
        ),
        (
            veil_with("use: veil", "use: summit"),
            "/layers/0/use",
            "wrong-reference",
        ),
        (
            veil_with("use: veil", "use: veil\n    from: { ref: summit }"),
            "/layers/0/from",
            "not-in-this-version",
        ),
        (
            veil_with("use: veil", "visible: { from: 2, for_s: 3 }"),
            "/layers/0/visible",
            "not-in-this-version",
        ),
        (
            veil_with("    use: veil\n", ""),
            "/layers/0",
            "missing",
        ),
        (
            "layers:\n  - { name: a, kind: imagery, from: { catalogue: example }, with: { x: 1 } }\n"
                .to_owned(),
            "/layers/0/with",
            "not-for-this-kind",
        ),
        (
            "layers:\n  - { name: a, kind: imagery }\n".to_owned(),
            "/layers/0",
            "missing",
        ),
    ]);
    let null = r#"{"scene": 0, "define": {"veil": {"extension": {"id": "example.veil", "version": "1"}}},
        "layers": [{"name": "mist", "kind": "extension", "use": "veil", "with": {"wind_m_s": [1, null]}}]}"#;
    let e = from_json(null).expect_err("a null");
    assert_eq!(e.path.pointer(), "/layers/0/with/wind_m_s/1", "{e}");
    assert_eq!(e.kind.code(), "wrong-type", "{e}");
}

/// Playable here needs the host's: the extension there, at a version the
/// scene takes, each argument of its type, keys only where it changes, and
/// every value — at the first picture and at each key — in its range.
#[test]
fn an_extension_is_refused_where_the_host_cannot_play_it() {
    document(VEIL).validate_with(&host()).unwrap();
    let none = document(VEIL)
        .validate_with(&Offered::default())
        .expect_err("a host with none");
    assert_eq!(none.path.pointer(), "/define/veil/extension");
    assert!(none.to_string().contains("none"), "{none}");
    not_playable(&[
        (
            veil_with("version: \"1\"", "version: \"2\""),
            "/define/veil/extension",
            "extension-refused",
            "1.2.0",
        ),
        (
            veil_with("version: \"1\"", "version: \"1.3\""),
            "/define/veil/extension",
            "extension-refused",
            "1.3",
        ),
        (
            veil_with("heading: 90", "cover: 1"),
            "/layers/0/with/cover",
            "unknown-parameter",
            "cover",
        ),
        (
            veil_with("heading: 90", "heading: { keys: [[0, 0], [5, 90]] }"),
            "/layers/0/with/heading",
            "constant-parameter",
            "heading",
        ),
        (
            veil_with("heading: 90", "heading: north"),
            "/layers/0/with/heading",
            "parameter-type",
            "number",
        ),
        (
            veil_with("[10, 0.2]", "[10, 1.4]"),
            "/layers/0/with",
            "extension-refused",
            "1.4",
        ),
        (
            veil_with("heading: 90", "tint: \"#zz0000\""),
            "/layers/0/with/tint",
            "bad-colour",
            "zz0000",
        ),
        (
            veil_with(
                "      anchor: { lon: 6.86, lat: 45.92, height_m: 1000 }\n",
                "",
            ),
            "/layers/0/with",
            "extension-refused",
            "anchor",
        ),
    ]);
}

/// A use is made of what the host has, its arguments at an instant: keys
/// read on the shown clock, an angle in radians, a place on the Earth, what
/// is left out at its default.
#[test]
fn a_use_carries_the_arguments_at_an_instant() {
    let scene = document(&veil_with(
        "heading: 90",
        "heading: 90\n      wind_m_s: [{ keys: [[0, 0], [10, 4]] }, 1]",
    ))
    .compile();
    let [used] = scene.uses(&host(), 5.0).unwrap().try_into().ok().unwrap();
    assert_eq!(used.extension.manifest().id, "example.veil");
    let with = &used.with;
    assert!((with.number("coverage") - 0.4).abs() < 1e-12);
    assert!((with.number("heading") - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    assert_eq!(with.numbers("wind_m_s"), [2.0, 1.0]);
    assert_eq!(with.colour("tint"), [1.0, 1.0, 1.0, 1.0]);
    let anchor = with.point("anchor").unwrap();
    let expected = tuile_scene::camera::ecef(tuile_scene::Place {
        lon: 6.86,
        lat: 45.92,
        height_m: 1000.0,
    });
    assert!(anchor.distance(expected) < 1e-6);
    let later = scene.uses(&host(), 20.0).unwrap();
    assert_eq!(
        later[0].with.get("coverage"),
        Some(&ParamValue::Number(0.2))
    );
    // A layer that is not drawn is no use.
    let hidden = document(&veil_with("use: veil", "use: veil\n    visible: false")).compile();
    assert!(hidden.uses(&host(), 0.0).unwrap().is_empty());
    // A host without it refuses, naming the declaration.
    let e = scene.uses(&Offered::default(), 0.0).err().unwrap();
    assert_eq!(e.path.pointer(), "/define/veil/extension");
}
