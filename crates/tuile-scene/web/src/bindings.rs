// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The package's whole surface. `wasm-bindgen` writes its JavaScript and its
//! declarations from these items; nothing of the package is written by hand
//! in JavaScript or TypeScript.

use wasm_bindgen::prelude::*;

// The document's types, generated from the model (`tuile_scene::types`),
// written into the declarations `wasm-bindgen` emits for this module.
#[wasm_bindgen(typescript_custom_section)]
const DOCUMENT_TYPES: &str = include_str!("../types/scene.d.ts");

/// One document the model read: its canonical JSON (RFC 8785), its digest
/// (`sha256:` and the hexadecimal SHA-256 of the canonical JSON) and the
/// same document written in the YAML profile.
#[wasm_bindgen(getter_with_clone)]
pub struct Checked {
    /// The canonical JSON.
    #[wasm_bindgen(readonly)]
    pub canonical: String,
    /// `sha256:` and 64 lowercase hexadecimal digits.
    #[wasm_bindgen(readonly)]
    pub digest: String,
    /// The document in the YAML profile.
    #[wasm_bindgen(readonly)]
    pub yaml: String,
}

/// A document the model refuses, thrown by every reading function.
#[wasm_bindgen(getter_with_clone)]
pub struct SceneRefusal {
    /// The model's sentence, starting with the node's path.
    #[wasm_bindgen(readonly)]
    pub message: String,
    /// The node refused, as a JSON Pointer (`/look/contrast`).
    #[wasm_bindgen(readonly)]
    pub path: String,
    /// The refusal's name, stable across versions (`out-of-range`).
    #[wasm_bindgen(readonly)]
    pub code: String,
}

fn read(text: &str, notation: &str) -> Result<Checked, JsValue> {
    tuile_scene::surface::check(text, notation)
        .map(|checked| Checked {
            canonical: checked.canonical,
            digest: checked.digest,
            yaml: checked.yaml,
        })
        .map_err(|refusal| {
            SceneRefusal {
                message: refusal.message,
                path: refusal.path,
                code: refusal.code.to_owned(),
            }
            .into()
        })
}

/// Reads, validates and digests a document given as data. Throws a
/// `SceneRefusal`.
#[wasm_bindgen]
pub fn check(
    #[wasm_bindgen(unchecked_param_type = "Document")] document: JsValue,
) -> Result<Checked, JsValue> {
    let text = js_sys::JSON::stringify(&document)?
        .as_string()
        .unwrap_or_default();
    read(&text, "json")
}

/// Reads, validates and digests a document written in JSON. Throws a
/// `SceneRefusal`.
#[wasm_bindgen(js_name = fromJson)]
pub fn from_json(text: &str) -> Result<Checked, JsValue> {
    read(text, "json")
}

/// Reads, validates and digests a document written in the YAML profile.
/// Throws a `SceneRefusal`.
#[wasm_bindgen(js_name = fromYaml)]
pub fn from_yaml(text: &str) -> Result<Checked, JsValue> {
    read(text, "yaml")
}

/// The JSON Schema the model emits, as text.
#[wasm_bindgen]
pub fn schema() -> String {
    tuile_scene::schema::json_schema_text()
}

/// The `scene` number this model reads.
#[wasm_bindgen(js_name = languageVersion)]
pub fn language_version() -> u32 {
    tuile_scene::LANGUAGE_VERSION
}
