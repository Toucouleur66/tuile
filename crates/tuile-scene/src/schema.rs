// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The document's JSON Schema, emitted from the types — never written by
//! hand (rule 4 of the scene document's plan). The committed copy,
//! `schema/scene.schema.json`, is held equal to it by a test. It is for the
//! tools that read schemas — editors, a tool server's inputs; the language
//! surfaces' types are not generated from it but from the Rust types
//! themselves (`tuile_scene::types`, feature `types`).
//!
//! The schema states the document's shape: its keys, its words, its kinds
//! of values. It does not state the ranges, the order of key times, the
//! conflicts between keys or the digest's form: those are the model's
//! refusals ([`crate::ErrorKind`]), which a document must pass whatever the
//! schema says.

use schemars::generate::SchemaSettings;
use schemars::transform::{RecursiveTransform, Transform};
use schemars::Schema;
use serde_json::Value;

use crate::document::Document;

/// The JSON Schema (draft-07) of a document.
///
/// Draft-07, not 2020-12: the draft editors and schema tools read most
/// widely, whose array form of `items` states a pair (`[time, value]`) as a
/// typed tuple.
pub fn json_schema() -> Value {
    let generator = SchemaSettings::draft07().into_generator();
    let mut schema = generator.into_root_schema_for::<Document>();
    RecursiveTransform(forbid_null).transform(&mut schema);
    let mut value = schema.to_value();
    name_by_value(&mut value);
    value
}

/// `schemars` names the instances of a generic type by number (`Expr`,
/// `Expr2`…) in the order it meets them, which says nothing and moves when a
/// field moves. The generated types of the language surfaces carry these
/// names, so each `Expr…`, `Keys…` and `Key…` is named here by the value it
/// holds: `ExprNumber`, `ExprAngle`, `ExprPlace`, `KeysWhen`, `KeyNumber`.
fn name_by_value(root: &mut Value) {
    let Some(definitions) = root.get("definitions").and_then(Value::as_object) else {
        return;
    };
    let target = |reference: Option<&Value>| -> Option<&Value> {
        reference
            .and_then(Value::as_str)
            .and_then(|r| r.strip_prefix("#/definitions/"))
            .and_then(|k| definitions.get(k))
    };
    let kind_of_value = |value: &Value| -> Option<&'static str> {
        match value.get("$ref").and_then(Value::as_str) {
            Some("#/definitions/Degrees") => Some("Angle"),
            Some("#/definitions/Place") => Some("Place"),
            Some("#/definitions/When") => Some("When"),
            Some(_) => None,
            None => match value.get("type").and_then(Value::as_str) {
                Some("number") => Some("Number"),
                Some("array") => Some("Triple"),
                _ => None,
            },
        }
    };
    // A key: `[time, value]` first among its forms.
    let kind_of_key = |key: &Value| key.pointer("/anyOf/0/items/1").and_then(kind_of_value);
    let kind_of_keys =
        |keys: &Value| target(keys.pointer("/properties/keys/items/$ref")).and_then(kind_of_key);
    let mut renames: Vec<(String, String)> = Vec::new();
    for (name, definition) in definitions {
        let renamed = if name.starts_with("Keys") {
            kind_of_keys(definition).map(|kind| format!("Keys{kind}"))
        } else if name.starts_with("Key") {
            kind_of_key(definition).map(|kind| format!("Key{kind}"))
        } else if name.starts_with("Expr") {
            target(definition.pointer("/anyOf/1/allOf/0/$ref"))
                .and_then(kind_of_keys)
                .map(|kind| format!("Expr{kind}"))
        } else {
            None
        };
        if let Some(renamed) = renamed {
            renames.push((name.clone(), renamed));
        }
    }
    if let Some(Value::Object(definitions)) = root.get_mut("definitions") {
        let taken: Vec<(String, Value)> = renames
            .iter()
            .filter_map(|(old, new)| definitions.remove(old).map(|d| (new.clone(), d)))
            .collect();
        definitions.extend(taken);
    }
    let renames: Vec<(String, String)> = renames
        .into_iter()
        .map(|(old, new)| {
            (
                format!("#/definitions/{old}"),
                format!("#/definitions/{new}"),
            )
        })
        .collect();
    rename_refs(root, &renames);
}

fn rename_refs(value: &mut Value, renames: &[(String, String)]) {
    match value {
        Value::Object(entries) => {
            for (key, item) in entries.iter_mut() {
                if key == "$ref" {
                    if let Value::String(target) = item {
                        if let Some((_, new)) = renames.iter().find(|(old, _)| old == target) {
                            *target = new.clone();
                        }
                    }
                } else {
                    rename_refs(item, renames);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| rename_refs(item, renames)),
        _ => {}
    }
}

/// The schema as committed: pretty-printed, two spaces, a final newline.
pub fn json_schema_text() -> String {
    let mut text = serde_json::to_string_pretty(&json_schema()).unwrap_or_default();
    text.push('\n');
    text
}

/// An absent key is written by leaving it out, never as `null`, which the
/// model refuses: the schema says so too. `schemars` lets every `Option`
/// field be null; this takes the null back out of each.
fn forbid_null(schema: &mut Schema) {
    let lone = {
        let Some(object) = schema.as_object_mut() else {
            return;
        };
        if let Some(Value::Array(types)) = object.get_mut("type") {
            types.retain(|t| t.as_str() != Some("null"));
            if types.len() == 1 {
                let only = types.remove(0);
                object.insert("type".to_owned(), only);
            }
        }
        if let Some(Value::Array(values)) = object.get_mut("enum") {
            values.retain(|v| !v.is_null());
        }
        let mut lone = None;
        if let Some(Value::Array(any)) = object.get_mut("anyOf") {
            any.retain(|s| s.get("type").and_then(Value::as_str) != Some("null"));
            if any.len() == 1 {
                lone = Some(any.remove(0));
            }
        }
        match lone {
            // `anyOf` was the whole schema: it is its one branch.
            Some(only) if object.len() == 1 => Some(only),
            Some(only) => {
                object.insert("anyOf".to_owned(), Value::Array(vec![only]));
                None
            }
            None => None,
        }
    };
    if let Some(only) = lone {
        if let Ok(only) = Schema::try_from(only) {
            *schema = only;
        }
    }
}
