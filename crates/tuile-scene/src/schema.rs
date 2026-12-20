// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The document's JSON Schema, emitted from the types — never written by
//! hand (rule 4 of the scene document's plan). The committed copy,
//! `schema/scene.schema.json`, is held equal to it by a test; the TypeScript
//! types and a tool server's inputs are to be generated from it.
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
/// Draft-07, not 2020-12: the generators of the language surfaces read a
/// pair (`[time, value]`) as a typed tuple only from draft-07's array form
/// of `items`; 2020-12's `prefixItems` comes out as `unknown`.
pub fn json_schema() -> Value {
    let generator = SchemaSettings::draft07().into_generator();
    let mut schema = generator.into_root_schema_for::<Document>();
    RecursiveTransform(forbid_null).transform(&mut schema);
    schema.to_value()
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
