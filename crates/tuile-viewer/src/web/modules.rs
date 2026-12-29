// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A page's scene whose camera is an author's module: made ready before the
//! viewer starts, as a desktop viewer makes it ready before its window
//! opens. The module is found by its digest at the address the scene
//! gives, its bytes fetched by the browser and checked against the digest,
//! and run in the sandbox the window and the farm run it in
//! (`tuile_module`). `createViewer` awaits [`prepare_scene`]; the options'
//! scene then opens on what it made ready (`options::prepared`).

use std::sync::Arc;

use wasm_bindgen::prelude::*;

use super::options::{keep_prepared, notation_of, prepared};

/// Makes ready the camera module the scene document `text` (YAML or JSON)
/// names, if its camera is one; fails with the sentence that says why not,
/// naming the node.
#[wasm_bindgen(js_name = prepareScene)]
pub async fn prepare_scene(text: String) -> Result<(), JsError> {
    let document = crate::scene::read(&text, notation_of(&text))
        .map_err(|r| JsError::new(&format!("scene: {r}")))?;
    let scene = document.compile();
    if scene.signal_wanted().is_none() {
        return Ok(());
    }
    let signals = tuile_module::Modules::default()
        .fetching_by(Arc::new(tuile_web::WebFetcher))
        .signals(&scene, prepared())
        .await
        .map_err(|e| JsError::new(&format!("scene: /camera/use: {e}")))?;
    keep_prepared(signals);
    Ok(())
}
