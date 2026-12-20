// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The functions the package imports.

use js_sys::{Object, Reflect};
use wasm_bindgen::prelude::*;

/// Reads, validates and digests one document. Returns an outcome object:
/// `{ ok: true, canonical, digest, yaml }`, or `{ ok: false, message, path,
/// code }` for a refusal; the package turns the second into a
/// `SceneRefusal`, as it does the native addon's.
#[wasm_bindgen]
pub fn check(text: &str, notation: &str) -> Result<Object, JsValue> {
    let out = Object::new();
    match tuile_scene::surface::check(text, notation) {
        Ok(checked) => {
            set(&out, "ok", &true.into())?;
            set(&out, "canonical", &checked.canonical.into())?;
            set(&out, "digest", &checked.digest.into())?;
            set(&out, "yaml", &checked.yaml.into())?;
        }
        Err(refusal) => {
            set(&out, "ok", &false.into())?;
            set(&out, "message", &refusal.message.into())?;
            set(&out, "path", &refusal.path.into())?;
            set(&out, "code", &refusal.code.into())?;
        }
    }
    Ok(out)
}

/// The JSON Schema the model emits.
#[wasm_bindgen]
pub fn schema() -> String {
    tuile_scene::schema::json_schema_text()
}

/// The `scene` number this model reads.
#[wasm_bindgen(js_name = languageVersion)]
pub fn language_version() -> u32 {
    tuile_scene::LANGUAGE_VERSION
}

fn set(object: &Object, key: &str, value: &JsValue) -> Result<(), JsValue> {
    Reflect::set(object, &key.into(), value).map(|_| ())
}
