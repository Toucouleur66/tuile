// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! An author's camera module, found for a page's film by its digest: in
//! the host's stores first, then in the page's private files; other bytes
//! under its digest are passed over, and a module found nowhere is refused
//! naming every place asked. Run in the sandbox, in the page.
//!
//! What it does not say: a module fetched at its address (CI's browser
//! reaches no address but the test's own page).

#![cfg(target_arch = "wasm32")]

use std::sync::Arc;

use tuile_film::Hosted;
use tuile_film_web::kept::OpfsKept;
use tuile_film_web::modules::{hosted_with_modules, MODULES};
use tuile_module::store::{Content, InMemory};
use tuile_module::{digest, ModuleStore};
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

/// A camera at `x`, as `tuile-module`'s own tests write one.
fn module(x: f64) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
  (memory (export "memory") 1)
  (func (export "tuile_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "tuile_init") (param i32 i32) (result i64) (i64.const 0))
  (func (export "tuile_at") (param f64) (result i32)
    (f64.store (i32.const 0) (f64.const {x}))
    (f64.store (i32.const 24) (f64.const -1))
    (f64.store (i32.const 64) (f64.const 1))
    (f64.store (i32.const 72) (f64.const 40))
    (f64.store (i32.const 80) (f64.const nan))
    (i32.const 0)))"#
    ))
    .expect("a module")
}

fn document(digest: &str) -> tuile_scene::Document {
    tuile_scene::from_yaml(&format!(
        "scene: 0\n\
         time: {{ at: \"2026-06-21T06:00:00Z\", chapters: {{ end: 4 }} }}\n\
         define:\n  \
           rig: {{ module: {{ from: {{ url: \"https://example.invalid/rig.wasm\" }}, digest: \"{digest}\", implements: pose-signal }} }}\n\
         camera: {{ use: rig, until: end }}\n"
    ))
    .expect("a scene")
}

#[wasm_bindgen_test]
async fn a_module_is_found_by_its_digest_in_the_host_s_store_first() {
    // Its own x, so that no other run's copy in the private files is it.
    let bytes = module(js_sys::Date::now());
    let named = digest(&bytes);
    let host = Arc::new(InMemory::default());
    host.put(&named, bytes.clone().into()).await.expect("kept");
    let hosted = hosted_with_modules(
        &document(&named),
        Hosted::default(),
        &[host as Arc<dyn ModuleStore>],
    )
    .await
    .expect("found");
    assert!(hosted.signals.get(&named).is_some(), "no camera made of it");
}

#[wasm_bindgen_test]
async fn a_module_kept_in_the_page_is_found_there_and_other_bytes_are_passed_over() {
    let bytes = module(js_sys::Date::now() + 0.5);
    let named = digest(&bytes);
    // Other bytes under its digest, in the host's store.
    let liar = Arc::new(InMemory::default());
    liar.put(&named, module(-1.0).into()).await.expect("kept");
    // The right ones, in the page's private files.
    let page = Content(Arc::new(OpfsKept::open(MODULES).await.expect("opened")));
    page.put(&named, bytes.into()).await.expect("kept");
    let hosted = hosted_with_modules(
        &document(&named),
        Hosted::default(),
        &[liar as Arc<dyn ModuleStore>],
    )
    .await
    .expect("found in the page");
    assert!(hosted.signals.get(&named).is_some());
}

#[wasm_bindgen_test]
async fn a_module_found_nowhere_is_refused_naming_where_it_was_looked_for() {
    let named = digest(&module(js_sys::Date::now() + 0.25));
    let refused = hosted_with_modules(&document(&named), Hosted::default(), &[])
        .await
        .err()
        .expect("refused");
    assert!(refused.contains(&named), "{refused}");
    assert!(refused.contains("example.invalid"), "{refused}");
}
