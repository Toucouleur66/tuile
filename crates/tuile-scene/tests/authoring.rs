// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `authoring`: the authoring tool's own value, carried and never read.

#![allow(clippy::unwrap_used, clippy::panic)]

use serde_json::{json, Value};
use tuile_scene::{from_json, from_yaml, write, Authoring, ErrorKind};

const EVENING: &str = include_str!("shared/evening.json");

/// The evening, with an authoring value beside it.
fn with_authoring(authoring: Value) -> String {
    let mut document: Value = serde_json::from_str(EVENING).unwrap();
    document["authoring"] = authoring;
    document.to_string()
}

/// What an editor might keep: placed points, how a stretch was made, and
/// every kind of value JSON has, the awkward ones included — a null, an
/// empty map and list, strings the YAML profile would read as something
/// else unquoted, a key that is a later key of the language's root.
fn an_editors_value() -> Value {
    json!({
        "example.editor": {
            "control": [[6.208, 45.837], [6.265, 45.845]],
            "routed": "foot",
            "stretches": [{ "from": 0, "to": 1, "made": "by hand" }],
        },
        "awkward": ["on", "off", "1", "null", "true", "", "a: b", "é", null, {}, [], false, -0.5, 3],
        "define": { "needs": ["tilesets"] },
        "": 1e-7
    })
}

#[test]
fn two_documents_that_differ_only_there_have_one_digest() {
    let plain = from_json(EVENING).unwrap();
    let kept = from_json(&with_authoring(an_editors_value())).unwrap();
    let other = from_json(&with_authoring(json!("another tool's note"))).unwrap();
    assert_ne!(kept, plain, "the value is kept");
    assert_ne!(kept.to_canonical_json(), plain.to_canonical_json());
    assert_eq!(kept.digest(), plain.digest());
    assert_eq!(other.digest(), plain.digest());
    // The digest of the scene is the one the shared documents state.
    let digests: Value = serde_json::from_str(include_str!("shared/digests.json")).unwrap();
    assert_eq!(
        kept.digest().to_string(),
        digests["evening"].as_str().unwrap()
    );
    // A change anywhere else still changes the digest.
    let mut changed: Value = serde_json::from_str(&with_authoring(an_editors_value())).unwrap();
    changed["look"]["contrast"] = json!(1.06);
    let changed = from_json(&changed.to_string()).unwrap();
    assert_ne!(changed.digest(), kept.digest());
}

#[test]
fn no_player_reads_it() {
    let plain = from_json(EVENING).unwrap();
    let kept = from_json(&with_authoring(an_editors_value())).unwrap();
    assert_eq!(kept.compile(), plain.compile());
}

#[test]
fn it_survives_both_notations_unchanged() {
    let written = an_editors_value();
    let document = from_json(&with_authoring(written.clone())).unwrap();
    let carried = |d: &tuile_scene::Document| -> String {
        write::canonical(&d.authoring.as_ref().expect("kept").0)
    };
    // Through the canonical form, and through the YAML profile.
    let from_canonical = from_json(&document.to_canonical_json()).unwrap();
    let from_yaml_text = from_yaml(&document.to_yaml()).unwrap();
    for read in [&from_canonical, &from_yaml_text] {
        assert_eq!(read, &document);
        assert_eq!(carried(read), write::canonical(&written));
    }
    // Every number is a double, however the notation wrote it.
    let a = from_json(&with_authoring(json!({ "n": 3 }))).unwrap();
    let b = from_json(&with_authoring(json!({ "n": 3.0 }))).unwrap();
    assert_eq!(a.authoring, b.authoring);
    assert_eq!(a.authoring, Some(Authoring(json!({ "n": 3.0 }))));
}

#[test]
fn it_is_written_in_yaml_too() {
    let yaml = "\
scene: 0
authoring:
  example.editor: { control: [[6.208, 45.837], [6.265, 45.845]], routed: foot }
  notes: ~
";
    let document = from_yaml(yaml).unwrap();
    assert_eq!(
        document.authoring,
        Some(Authoring(json!({
            "example.editor": { "control": [[6.208, 45.837], [6.265, 45.845]], "routed": "foot" },
            "notes": null
        })))
    );
    assert_eq!(document.digest(), from_yaml("scene: 0\n").unwrap().digest());
    assert_eq!(from_json(&document.to_canonical_json()).unwrap(), document);
}

/// Only the root's `authoring` is free: anywhere else, an unknown key is
/// still refused, by its path.
#[test]
fn elsewhere_unknown_keys_are_still_refused() {
    let e = from_json(r#"{ "scene": 0, "authoring_notes": 1 }"#).unwrap_err();
    assert_eq!(e.path.to_string(), "/authoring_notes");
    assert!(matches!(e.kind, ErrorKind::UnknownField { .. }), "{e}");
    let e = from_json(r#"{ "scene": 0, "look": { "authoring": {} } }"#).unwrap_err();
    assert_eq!(e.path.to_string(), "/look/authoring");
    assert!(matches!(e.kind, ErrorKind::UnknownField { .. }), "{e}");
}
