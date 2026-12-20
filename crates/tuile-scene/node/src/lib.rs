// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

#![doc = include_str!("../README.md")]
// `#[napi]` expands to the Node-API registration, which is `unsafe` code of
// the macro's; this crate writes none.
#![allow(unsafe_code)]

use napi_derive::napi;

/// One document checked: the fields of `ok: true` or of `ok: false`.
#[napi(object)]
pub struct Outcome {
    pub ok: bool,
    pub canonical: Option<String>,
    pub digest: Option<String>,
    pub yaml: Option<String>,
    pub message: Option<String>,
    pub path: Option<String>,
    pub code: Option<String>,
}

/// Reads, validates and digests one document.
#[napi]
pub fn check(text: String, notation: String) -> Outcome {
    match tuile_scene::surface::check(&text, &notation) {
        Ok(checked) => Outcome {
            ok: true,
            canonical: Some(checked.canonical),
            digest: Some(checked.digest),
            yaml: Some(checked.yaml),
            message: None,
            path: None,
            code: None,
        },
        Err(refusal) => Outcome {
            ok: false,
            canonical: None,
            digest: None,
            yaml: None,
            message: Some(refusal.message),
            path: Some(refusal.path),
            code: Some(refusal.code.to_owned()),
        },
    }
}

/// The JSON Schema the model emits.
#[napi]
pub fn schema() -> String {
    tuile_scene::schema::json_schema_text()
}

/// The `scene` number this model reads.
#[napi(js_name = "languageVersion")]
pub fn language_version() -> u32 {
    tuile_scene::LANGUAGE_VERSION
}
