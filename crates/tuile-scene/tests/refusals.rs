// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Every refusal, each at the node it names.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_scene::{from_json, from_yaml, ErrorKind, Notation, SceneError};

fn yaml(text: &str) -> SceneError {
    match from_yaml(text) {
        Ok(document) => panic!("accepted: {document:?}"),
        Err(error) => error,
    }
}

fn json(text: &str) -> SceneError {
    match from_json(text) {
        Ok(document) => panic!("accepted: {document:?}"),
        Err(error) => error,
    }
}

/// `scene: 0` and `atmosphere:` with `physical:` holding `body`.
fn physical(body: &str) -> String {
    format!("scene: 0\natmosphere:\n  physical:\n    schema: tuile-air-defaults/1\n{body}")
}

#[test]
fn text_that_is_not_well_formed() {
    let e = json("{\"scene\": 0,");
    assert!(
        matches!(
            e.kind,
            ErrorKind::Syntax {
                notation: Notation::Json,
                line: 1,
                ..
            }
        ),
        "{e}"
    );
    let e = yaml("scene: [0\n");
    assert!(
        matches!(
            e.kind,
            ErrorKind::Syntax {
                notation: Notation::Yaml,
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn a_key_written_twice_in_either_notation() {
    let e = json(r#"{"scene": 0, "look": {"contrast": 1, "contrast": 2}}"#);
    assert_eq!(e.path.pointer(), "/look");
    assert_eq!(
        e.kind,
        ErrorKind::DuplicateKey {
            key: "contrast".into()
        }
    );
    let e = yaml("scene: 0\nlook:\n  contrast: 1\n  contrast: 2\n");
    assert_eq!(e.path.pointer(), "/look");
    assert_eq!(
        e.kind,
        ErrorKind::DuplicateKey {
            key: "contrast".into()
        }
    );
    let e = json(r#"{"scene": 0, "scene": 0}"#);
    assert!(e.path.is_root());
}

#[test]
fn yaml_beyond_the_profile() {
    let e = yaml("scene: 0\nlook: &a { contrast: 1 }\n");
    assert_eq!(
        (e.path.pointer().as_str(), e.kind),
        ("/look", ErrorKind::YamlAnchor)
    );
    let e = yaml("scene: 0\nlook:\n  <<: { contrast: 1 }\n");
    assert_eq!(
        (e.path.pointer().as_str(), e.kind),
        ("/look", ErrorKind::YamlAnchor)
    );
    let e = yaml("scene: !!int 0\n");
    assert_eq!(
        (e.path.pointer().as_str(), e.kind),
        ("/scene", ErrorKind::YamlTag)
    );
    let e = yaml("scene: 0\n---\nscene: 0\n");
    assert_eq!(e.kind, ErrorKind::YamlMultipleDocuments);
    let e = yaml("scene: 0\n? [a, b]\n: 1\n");
    assert_eq!(e.kind, ErrorKind::YamlComplexKey);
    let e = yaml("scene: 0\nlook:\n  contrast: .inf\n");
    assert_eq!(e.path.pointer(), "/look/contrast");
    assert_eq!(
        e.kind,
        ErrorKind::NotFinite {
            text: ".inf".into()
        }
    );
    let deep = format!("scene: 0\nlook: {}{}\n", "[".repeat(200), "]".repeat(200));
    assert!(matches!(yaml(&deep).kind, ErrorKind::TooDeep { .. }));
}

/// The profile reads `yes`, `on` and `off` as strings: a boolean where a word
/// is expected is refused, and `yes` is not a word of the Moon's.
#[test]
fn the_core_schema_keeps_words_words() {
    let e = yaml("scene: 0\nsky:\n  moon: yes\n");
    assert_eq!(e.path.pointer(), "/sky/moon");
    assert!(matches!(e.kind, ErrorKind::UnknownWord { ref found, .. } if found == "yes"));
    let e = json(r#"{"scene": 0, "sky": {"stars": true}}"#);
    assert_eq!(e.path.pointer(), "/sky/stars");
    assert!(matches!(e.kind, ErrorKind::WrongType { .. }), "{e}");
    let e = yaml("scene: 0\natmosphere: on\n");
    assert_eq!(e.path.pointer(), "/atmosphere");
    assert!(matches!(e.kind, ErrorKind::UnknownWord { .. }), "{e}");
}

#[test]
fn unknown_fields_and_parts_not_in_this_version() {
    let e = yaml("scene: 0\nlook:\n  contrst: 1\n");
    assert_eq!(e.path.pointer(), "/look/contrst");
    assert!(matches!(e.kind, ErrorKind::UnknownField { ref field, .. } if field == "contrst"));
    for part in ["camera", "layers", "ground", "define", "import", "needs"] {
        let e = yaml(&format!("scene: 0\n{part}: {{}}\n"));
        assert_eq!(e.path.pointer(), format!("/{part}"));
        assert!(matches!(e.kind, ErrorKind::NotInThisVersion { .. }), "{e}");
    }
    for what in ["clouds", "rain", "fog"] {
        let e = yaml(&format!("scene: 0\natmosphere:\n  {what}: {{}}\n"));
        assert_eq!(e.path.pointer(), format!("/atmosphere/{what}"));
        assert!(matches!(e.kind, ErrorKind::NotInThisVersion { .. }), "{e}");
    }
}

#[test]
fn the_version_first() {
    let e = yaml("look: {}\n");
    assert_eq!(e.kind, ErrorKind::Missing { field: "scene" });
    let e = yaml("scene: 1\ncamera: {}\n");
    assert_eq!(e.path.pointer(), "/scene");
    assert!(
        matches!(e.kind, ErrorKind::UnsupportedVersion { supported: 0, .. }),
        "{e}"
    );
    let e = yaml("scene: \"0\"\n");
    assert!(matches!(e.kind, ErrorKind::WrongType { .. }), "{e}");
    let e = yaml("");
    assert!(matches!(e.kind, ErrorKind::WrongType { .. }), "{e}");
}

#[test]
fn nothing_is_null() {
    let e = yaml("scene: 0\nlook:\n");
    assert_eq!(e.path.pointer(), "/look");
    assert!(matches!(e.kind, ErrorKind::WrongType { .. }), "{e}");
    let e = json(r#"{"scene": 0, "look": {"contrast": null}}"#);
    assert_eq!(e.path.pointer(), "/look/contrast");
}

#[test]
fn a_number_where_a_string_is_written_is_told_to_be_quoted() {
    let e = yaml("scene: 0\natmosphere:\n  physical:\n    schema: 1.0\n");
    assert_eq!(e.path.pointer(), "/atmosphere/physical/schema");
    assert!(matches!(e.kind, ErrorKind::NumberForString { .. }), "{e}");
    let e = yaml(&physical("").replace("tuile-air-defaults/1", "tuile-air-defaults/2"));
    assert!(matches!(e.kind, ErrorKind::UnknownSchema { .. }), "{e}");
}

#[test]
fn numbers_outside_the_engines_ranges() {
    let e = yaml(&physical(
        "    medium:\n      aerosol:\n        turbidity: 12\n",
    ));
    assert_eq!(
        e.path.pointer(),
        "/atmosphere/physical/medium/aerosol/turbidity"
    );
    assert_eq!(
        e.kind,
        ErrorKind::OutOfRange {
            value: 12.0,
            min: 1.0,
            max: 10.0,
            bound: "TUILE_AIR_TURBIDITY"
        }
    );
    // A key's value, named by its place in the keys.
    let e = yaml("scene: 0\nlook:\n  contrast: { keys: [[0, 1], [10, 9]] }\n");
    assert_eq!(e.path.pointer(), "/look/contrast/keys/1/1");
    // A channel, named by its index.
    let e = yaml(&physical(
        "    medium:\n      rayleigh:\n        scattering_per_m: [5.8e-6, 13.5e-6, 1.0]\n",
    ));
    assert_eq!(
        e.path.pointer(),
        "/atmosphere/physical/medium/rayleigh/scattering_per_m/2"
    );
    let e = yaml("scene: 0\natmosphere:\n  clarity: 1.5\n");
    assert_eq!(e.path.pointer(), "/atmosphere/clarity");
    let e = yaml("scene: 0\nsky:\n  sun: { azimuth_deg: 10, elevation_deg: 91 }\n");
    assert_eq!(e.path.pointer(), "/sky/sun/elevation_deg");
    let e = yaml(&physical("    planet:\n      thickness_m: 0\n"));
    assert_eq!(e.path.pointer(), "/atmosphere/physical/planet/thickness_m");
}

#[test]
fn expressions_beyond_keys() {
    let e = yaml("scene: 0\nlook:\n  contrast: { keys: [[0, 1]], ease: linear }\n");
    assert_eq!(e.path.pointer(), "/look/contrast");
    assert_eq!(e.kind, ErrorKind::NotAnExpression { count: 2 });
    let e = yaml("scene: 0\nlook:\n  contrast: { lerp: [1, 2, 0.5] }\n");
    assert_eq!(e.path.pointer(), "/look/contrast/lerp");
    assert_eq!(
        e.kind,
        ErrorKind::OperatorNotInThisVersion {
            name: "lerp".into()
        }
    );
    let e = yaml("scene: 0\nlook:\n  contrast: { wobble: 1 }\n");
    assert_eq!(e.path.pointer(), "/look/contrast/wobble");
    assert_eq!(
        e.kind,
        ErrorKind::UnknownOperator {
            name: "wobble".into()
        }
    );
    let e = yaml("scene: 0\nlook:\n  contrast: { keys: [] }\n");
    assert_eq!(e.path.pointer(), "/look/contrast/keys");
    assert_eq!(e.kind, ErrorKind::EmptyKeys);
    let e = yaml("scene: 0\nlook:\n  contrast: { keys: [[0, 1, 2]] }\n");
    assert_eq!(e.path.pointer(), "/look/contrast/keys/0");
    assert_eq!(e.kind, ErrorKind::NotAPair);
    let e = yaml("scene: 0\nlook:\n  contrast: { keys: [[1, 1], [1, 2]] }\n");
    assert_eq!(e.path.pointer(), "/look/contrast/keys/1/0");
    assert_eq!(
        e.kind,
        ErrorKind::KeysOutOfOrder {
            previous: 1.0,
            time: 1.0
        }
    );
}

#[test]
fn two_keys_that_say_the_same_thing() {
    let e = yaml(&format!(
        "{}  clarity: 0.5\n",
        physical("    medium:\n      aerosol:\n        turbidity: 2\n")
    ));
    assert_eq!(e.path.pointer(), "/atmosphere/clarity");
    assert_eq!(
        e.kind,
        ErrorKind::Conflict {
            other: "/atmosphere/physical/medium/aerosol/turbidity".into()
        }
    );
    let e = yaml(&physical(
        "    medium:\n      aerosol:\n        turbidity: 2\n        aod_550: 0.1\n",
    ));
    assert_eq!(
        e.path.pointer(),
        "/atmosphere/physical/medium/aerosol/aod_550"
    );
    let module = |interface: &str| {
        format!(
            "{{ module: {{ from: {{ url: \"https://m.example/a.wasm\" }}, digest: \"sha256:{}\", implements: {interface} }} }}",
            "0".repeat(64)
        )
    };
    let e = yaml(&format!(
        "scene: 0\natmosphere:\n  use: clear\n  air: {}\n",
        module("air")
    ));
    assert_eq!(e.path.pointer(), "/atmosphere/use");
    assert_eq!(
        e.kind,
        ErrorKind::Conflict {
            other: "/atmosphere/air".into()
        }
    );
    let e = yaml(&format!(
        "scene: 0\natmosphere:\n  clarity: 0.5\n  medium: {}\n",
        module("medium")
    ));
    assert_eq!(e.path.pointer(), "/atmosphere/clarity");
    assert_eq!(
        e.kind,
        ErrorKind::Conflict {
            other: "/atmosphere/medium".into()
        }
    );
    let e = yaml(&format!(
        "scene: 0\nsky:\n  stars: on\n  backdrop: {}\n",
        module("backdrop")
    ));
    assert_eq!(e.path.pointer(), "/sky/stars");
    assert_eq!(
        e.kind,
        ErrorKind::Conflict {
            other: "/sky/backdrop".into()
        }
    );
}

#[test]
fn an_instant_that_is_not_one() {
    let e = yaml("scene: 0\ntime:\n  at: tomorrow\n");
    assert_eq!(e.path.pointer(), "/time/at");
    assert!(matches!(e.kind, ErrorKind::BadInstant { .. }), "{e}");
}

/// A body, its name and its module.
fn bodies(items: &str) -> String {
    format!("scene: 0\nsky:\n  bodies:\n{items}")
}

const KEY_LIGHT: &str = "    - { name: key, direction: { azimuth_deg: 220, elevation_deg: 35 }, radiance: 4, colour: \"#fff1dc\", size_deg: 3 }\n";

#[test]
fn bodies_and_modules_badly_declared() {
    let e = yaml(&bodies(&KEY_LIGHT.replace("#fff1dc", "#fff")));
    assert_eq!(e.path.pointer(), "/sky/bodies/0/colour");
    assert_eq!(
        e.kind,
        ErrorKind::BadColour {
            text: "#fff".into()
        }
    );

    let e = yaml(&bodies(&format!("{KEY_LIGHT}{KEY_LIGHT}")));
    assert_eq!(e.path.pointer(), "/sky/bodies/1/name");
    assert_eq!(e.kind, ErrorKind::DuplicateName { name: "key".into() });

    let brought = |digest: &str, implements: &str, with: &str| {
        bodies(&format!(
            "    - name: moon-2\n      module:\n        from: {{ url: \"https://m.example/b.wasm\" }}\n        digest: \"{digest}\"\n        implements: {implements}\n        params: {{ period_days: number }}\n      with: {with}\n"
        ))
    };
    let good = format!("sha256:{}", "a".repeat(64));
    from_yaml(&brought(&good, "body", "{ period_days: 9.2 }")).unwrap();

    let e = yaml(&brought("sha256:abc", "body", "{}"));
    assert_eq!(e.path.pointer(), "/sky/bodies/0/module/digest");
    assert!(matches!(e.kind, ErrorKind::BadDigest { .. }), "{e}");

    let e = yaml(&brought(&good, "medium", "{}"));
    assert_eq!(e.path.pointer(), "/sky/bodies/0/module/implements");
    assert_eq!(
        e.kind,
        ErrorKind::WrongInterface {
            expected: "body",
            found: "medium".into()
        }
    );

    let e = yaml(&brought(&good, "body", "{ period: 9.2 }"));
    assert_eq!(e.path.pointer(), "/sky/bodies/0/with/period");
    assert_eq!(
        e.kind,
        ErrorKind::UnknownParameter {
            name: "period".into()
        }
    );

    let e = yaml(&brought(&good, "body", "{ period_days: nine }"));
    assert_eq!(e.path.pointer(), "/sky/bodies/0/with/period_days");
    assert_eq!(
        e.kind,
        ErrorKind::ParameterType {
            name: "period_days".into(),
            expected: "a number"
        }
    );

    let e = yaml(&bodies("    - { name: m, use: my-moon }\n"));
    assert_eq!(e.path.pointer(), "/sky/bodies/0/use");
    assert!(matches!(e.kind, ErrorKind::NotInThisVersion { .. }), "{e}");
}

#[test]
fn aerosols_over_the_molecules() {
    let e = yaml(&physical(
        "    medium:\n      rayleigh:\n        scale_height_m: 6000\n      aerosol:\n        scale_height_m: 7000\n",
    ));
    assert_eq!(
        e.path.pointer(),
        "/atmosphere/physical/medium/aerosol/scale_height_m"
    );
    assert_eq!(
        e.kind,
        ErrorKind::AerosolAboveMolecules {
            aerosol_m: 7000.0,
            rayleigh_m: 6000.0,
            at_s: 0.0
        }
    );
    // The molecules thinning over a minute: refused at the instant they pass
    // under the aerosols.
    let e = yaml(&physical(
        "    medium:\n      rayleigh:\n        scale_height_m: { keys: [[0, 8000], [60, 5000]] }\n      aerosol:\n        scale_height_m: 6000\n",
    ));
    assert_eq!(
        e.path.pointer(),
        "/atmosphere/physical/medium/aerosol/scale_height_m"
    );
    assert_eq!(
        e.kind,
        ErrorKind::AerosolAboveMolecules {
            aerosol_m: 6000.0,
            rayleigh_m: 5000.0,
            at_s: 60.0
        }
    );
}

#[test]
fn atmospheres_this_model_cannot_name() {
    let e = yaml("scene: 0\natmosphere:\n  use: \"a b\"\n");
    assert_eq!(e.path.pointer(), "/atmosphere/use");
    assert!(matches!(e.kind, ErrorKind::UnknownPreset { .. }), "{e}");
    let e = yaml("scene: 0\natmosphere:\n  preset: clear\n");
    assert_eq!(e.path.pointer(), "/atmosphere/preset");
    assert!(matches!(e.kind, ErrorKind::NotInThisVersion { .. }), "{e}");
}

/// A refusal reads as its path and its reason.
#[test]
fn a_refusal_names_its_node_in_its_message() {
    let e = yaml("scene: 0\nlook:\n  contrast: 9\n");
    assert_eq!(
        e.to_string(),
        "/look/contrast: 9 is outside [0.25, 4] (TUILE_LOOK_CONTRAST)"
    );
}
